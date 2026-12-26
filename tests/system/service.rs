//! Bounded test subprocesses. Never echo command payloads or UI login URLs.
use anyhow::{Context, Result, ensure};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Seek},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

pub(crate) fn exe() -> PathBuf {
    let path = env::var_os("MAACLOUD")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_maacloud").into());
    std::path::absolute(path).expect("resolve test executable")
}

pub(crate) fn until<T>(seconds: u64, mut poll: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(value) = poll()? {
            return Ok(value);
        }
        ensure!(Instant::now() < end, "timeout after {seconds}s");
        thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) struct Process(pub Child, Receiver<String>);

impl Process {
    pub(crate) fn start(command: &mut Command) -> Result<Self> {
        let mut child = command.stderr(Stdio::piped()).spawn()?;
        let stderr = child.stderr.take().unwrap();
        // Drain stderr even after startup. A full log pipe must not stall the child.
        let (send, lines) = mpsc::sync_channel(128);
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = send.try_send(line);
            }
        });
        Ok(Self(child, lines))
    }

    pub(crate) fn line(&self, prefix: &str) -> Result<String> {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            let line = self
                .1
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .context("missing process greeting")?;
            if line.starts_with(prefix) {
                return Ok(line);
            }
            ensure!(Instant::now() < end, "process startup timeout");
        }
    }

    pub(crate) fn wait(&mut self, seconds: u64) -> Result<ExitStatus> {
        until(seconds, || Ok(self.0.try_wait()?))
    }

    pub(crate) fn stop(&mut self) -> Result<()> {
        if self.0.try_wait()?.is_none() {
            let _ = kill_process(Pid::from_child(&self.0), Signal::TERM);
            if self.wait(5).is_err() {
                self.0.kill()?;
                self.wait(2)?;
            }
        }
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

pub(crate) fn provision(root: &Path, node: &str) -> Result<PathBuf> {
    let mut setup = Process::start(Command::new(exe()).arg("provision").arg(root).arg(node))?;
    ensure!(setup.wait(8)?.success(), "provisioning failed");
    let local = root.join("agent").join(node);
    fs::create_dir(&local)?;
    Ok(local)
}

/// A temporary relay and the node paired to it. All fixtures use loopback.
pub(crate) struct Node {
    pub relay: Process,
    pub local: PathBuf,
    addr: String,
    client: PathBuf,
    agent: PathBuf,
}

impl Node {
    pub fn new(root: &Path, name: &str) -> Result<Self> {
        let local = provision(root, name)?;
        let relay = Process::start(
            Command::new(exe())
                .arg("serve")
                .arg(root.join("relay"))
                .arg("127.0.0.1:0"),
        )?;
        let addr = relay.line("Listening on 127.0.0.1:")?["Listening on ".len()..].to_owned();
        let profile = format!("{name}.secret.json");
        Ok(Self {
            relay,
            local,
            addr,
            client: root.join("client").join(&profile),
            agent: root.join("agent").join(&profile),
        })
    }

    pub fn restart_relay(&mut self, root: &Path) -> Result<()> {
        self.relay = Process::start(
            Command::new(exe())
                .arg("serve")
                .arg(root.join("relay"))
                .arg(&self.addr),
        )?;
        self.relay.line(&format!("Listening on {}", self.addr))?;
        Ok(())
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn launch(&self, binary: &Path) -> Result<Process> {
        Process::start(
            Command::new(binary)
                .arg("agent")
                .arg(self.url())
                .arg(&self.agent),
        )
    }

    pub fn start(&self) -> Result<Process> {
        let agent = self.launch(&exe())?;
        ensure!(
            agent.line("Agent ")?.ends_with(" ready"),
            "agent failed to start"
        );
        Ok(agent)
    }

    // Use anonymous files to avoid argv disclosure or blocking on full pipes.
    pub fn request(&self, req: Value) -> Result<Value> {
        let mut input = tempfile::tempfile()?;
        serde_json::to_writer(&input, &req)?;
        input.rewind()?;
        let mut output = tempfile::tempfile()?;
        let mut call = Process::start(
            Command::new(exe())
                .arg("call")
                .arg(self.url())
                .arg(&self.client)
                .arg("-")
                .stdin(input)
                .stdout(output.try_clone()?),
        )?;
        let status = call.wait(18)?;
        output.rewind()?;
        let result: Value = serde_json::from_reader(output).context("missing CLI result")?;
        ensure!(
            status.success() == (result["ok"] == true),
            "CLI status mismatch"
        );
        Ok(result)
    }

    pub fn call(&self, req: Value) -> Result<Value> {
        let mut result = self.request(req)?;
        ensure!(result["ok"] == true, "command rejected");
        Ok(result["data"].take())
    }

    pub fn status(&self) -> Result<Value> {
        self.call(json!({"action":"status"}))
    }

    pub fn finished(&self, run: &Value) -> Result<Value> {
        until(6, || {
            let latest = self.status()?["runs"][0].take();
            ensure!(latest["id"] == run["id"], "unexpected run");
            Ok((latest["state"] != "running").then_some(latest))
        })
    }
}
