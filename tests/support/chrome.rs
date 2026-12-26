//! Only drive a fresh headless browser and the test service on loopback.
//! The DevTools pipe is inherited by our child. There is no debugging port.
use super::service::{Process, until};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Command, Stdio},
    time::Duration,
};

pub(crate) struct Chrome {
    _process: Process,
    _profile: tempfile::TempDir,
    socket: BufReader<UnixStream>,
    session: Option<String>,
    seq: u64,
    confirm: bool,
}

impl Chrome {
    pub fn open(url: &str) -> Result<Self> {
        ensure!(
            url.starts_with("http://127.0.0.1:"),
            "expected a local test UI"
        );
        let profile = crate::dir::private()?;
        let (socket, child) = UnixStream::pair()?;
        socket.set_read_timeout(Some(Duration::from_secs(30)))?;
        socket.set_write_timeout(Some(Duration::from_secs(5)))?;
        let fd = rustix::io::fcntl_dupfd_cloexec(child, 5)?;
        let mut command =
            Command::new(env::var_os("CHROME").unwrap_or_else(|| "google-chrome-stable".into()));
        command
            .args([
                "--headless=new",
                "--remote-debugging-pipe",
                "--disable-background-networking",
                "--disable-sync",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-extensions",
                "--disable-dev-shm-usage",
                "--no-proxy-server",
            ])
            .arg(format!("--user-data-dir={}", profile.path().display()))
            .arg("about:blank")
            .env("HOME", profile.path())
            .env("XDG_CONFIG_HOME", profile.path())
            .env("XDG_CACHE_HOME", profile.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        // SAFETY: pre_exec only calls async-signal-safe dup2. Its owned source
        // fd is above both destinations and is closed on exec.
        unsafe {
            command.pre_exec(move || {
                for target in [3, 4] {
                    if libc::dup2(fd.as_raw_fd(), target) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let process = Process::start(&mut command).context("launch headless Chrome")?;
        drop(command);
        let mut page = Self {
            _process: process,
            _profile: profile,
            socket: BufReader::new(socket),
            session: None,
            seq: 0,
            confirm: false,
        };
        let tab = page.rpc("Target.createTarget", json!({"url":"about:blank"}))?;
        let attach = page.rpc(
            "Target.attachToTarget",
            json!({"targetId":tab["targetId"],"flatten":true}),
        )?;
        page.session = Some(
            attach["sessionId"]
                .as_str()
                .context("missing page session")?
                .to_owned(),
        );
        page.rpc("Page.enable", json!({}))?;
        page.viewport(1280, 900)?;
        let nav = page.rpc("Page.navigate", json!({"url":url}))?;
        ensure!(nav["errorText"].is_null(), "failed to load test UI");
        // Only evaluate scripts once the new document owns the execution context.
        page.receive(|msg| msg["method"] == "Page.loadEventFired")?;
        page.wait("document.readyState === 'complete' && typeof call === 'function'")?;
        Ok(page)
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        self.seq += 1;
        let mut req = json!({"id": self.seq, "method":method, "params":params});
        if let Some(session) = &self.session {
            req["sessionId"] = json!(session);
        }
        let mut data = serde_json::to_vec(&req)?;
        data.push(0);
        self.socket.get_mut().write_all(&data)?;
        Ok(self.seq)
    }

    fn receive(&mut self, matches: impl Fn(&Value) -> bool) -> Result<Value> {
        let mut buf = Vec::new();
        loop {
            buf.clear();
            self.socket.read_until(0, &mut buf)?;
            ensure!(buf.pop() == Some(0), "headless browser closed its pipe");
            let msg: Value = serde_json::from_slice(&buf)?;
            if msg["method"] == "Page.javascriptDialogOpening" {
                let accept =
                    std::mem::take(&mut self.confirm) && msg["params"]["type"] == "confirm";
                self.send("Page.handleJavaScriptDialog", json!({"accept":accept}))?;
                ensure!(accept, "unexpected dialog in test UI");
            }
            if matches(&msg) {
                return Ok(msg);
            }
        }
    }

    fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.send(method, params)?;
        let mut reply = self
            .receive(|m| m["id"] == id)
            .with_context(|| format!("Chrome {method}"))?;
        ensure!(
            reply["error"].is_null(),
            "Chrome rejected {method}: {}",
            reply["error"]["message"]
        );
        Ok(reply["result"].take())
    }

    pub fn eval(&mut self, js: &str) -> Result<Value> {
        let mut result = self.rpc(
            "Runtime.evaluate",
            json!({
                "expression":js, "returnByValue":true, "awaitPromise":true, "userGesture":true
            }),
        )?;
        ensure!(
            result["exceptionDetails"].is_null(),
            "page exception in {js}: {}",
            result["exceptionDetails"]["exception"]["description"]
        );
        Ok(result["result"]["value"].take())
    }

    pub fn wait_for(&mut self, seconds: u64, js: &str) -> Result<()> {
        until(seconds, || Ok((self.eval(js)? == true).then_some(())))
            .with_context(|| format!("waiting for {js}"))
    }

    pub fn wait(&mut self, js: &str) -> Result<()> {
        self.wait_for(20, js)
    }

    pub fn viewport(&mut self, width: u32, height: u32) -> Result<()> {
        self.rpc(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width":width, "height":height, "deviceScaleFactor":1, "mobile":false
            }),
        )?;
        Ok(())
    }

    pub fn confirm_next(&mut self) {
        self.confirm = true;
    }

    pub fn select(&mut self, selector: &str, value: &str) -> Result<()> {
        let query = format!("document.querySelector({})", json!(selector));
        let value = json!(value);
        self.wait(&format!("!!{query} && !{query}.disabled"))?;
        let changed = self.eval(&format!(
            "(()=>{{
            const e={query};
            e.value={value};
            if(e.value!=={value}) return false;
            for(const name of ['input','change']) e.dispatchEvent(new Event(name,{{bubbles:true}}));
            return true;
        }})()"
        ))?;
        ensure!(changed == true, "invalid field value for {selector}");
        Ok(())
    }

    pub fn click(&mut self, selector: &str) -> Result<()> {
        self.click_element(
            &format!("document.querySelector({})", json!(selector)),
            false,
        )
    }

    pub fn click_element(&mut self, expression: &str, corner: bool) -> Result<()> {
        let point = until(20, || {
            let coords = self.eval(&format!(
                "(()=>{{
                const e={expression};
                if (!e || e.disabled || !e.getClientRects().length) return null;
                e.scrollIntoView({{block:'center',behavior:'instant'}});
                const b=e.getBoundingClientRect();
                const x=b.left+({corner}?12:b.width/2), y=b.top+({corner}?12:b.height/2);
                return e.contains(document.elementFromPoint(x,y)) ? [x,y] : null;
            }})()"
            ))?;
            Ok(coords.is_array().then_some(coords))
        })
        .with_context(|| format!("element not clickable: {expression}"))?;
        for (kind, buttons) in [("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 0)] {
            self.rpc("Input.dispatchMouseEvent",json!({
                "type":kind,"x":point[0],"y":point[1],"button":"left","buttons":buttons,"clickCount":1
            }))?;
        }
        Ok(())
    }

    pub fn key(&mut self, code: &str, down: bool) -> Result<()> {
        let letter = code.strip_prefix("Key").context("expected letter key")?;
        ensure!(letter.len() == 1 && letter.is_ascii());
        self.rpc("Input.dispatchKeyEvent",json!({
            "type":if down {"keyDown"} else {"keyUp"},
            "code":code, "key":letter.to_ascii_lowercase(), "windowsVirtualKeyCode":letter.as_bytes()[0]
        }))?;
        Ok(())
    }
}
