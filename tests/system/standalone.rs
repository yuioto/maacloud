//! Loopback signer checks without a Python, Node or sqlite3 binary on PATH.
use super::service::{Process, exe, until};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{net::TcpListener, path::Path, process::Command, time::Duration};

pub(super) struct Ui {
    _child: Process,
    http: ureq::Agent,
    origin: String,
    auth: String,
}

impl Ui {
    pub fn open(root: &Path, empty_path: bool) -> Result<Self> {
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let mut cmd = Command::new(exe());
        cmd.arg("standalone").arg(root).arg(port.to_string());
        if empty_path {
            cmd.env("PATH", "");
        }
        let child = Process::start(&mut cmd)?;
        let origin = format!("http://127.0.0.1:{port}");
        let line = child.line("Open ")?;
        let token = line
            .strip_prefix(&format!("Open {origin}/#"))
            .filter(|t| !t.is_empty())
            .context("missing UI token")?;
        let http = ureq::Agent::config_builder()
            .max_redirects(0)
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        Ok(Self {
            _child: child,
            http,
            origin,
            auth: format!("Bearer {token}"),
        })
    }

    pub fn call(&self, request: Value) -> Result<Value> {
        let mut response = self
            .http
            .post(format!("{}/node/local", self.origin))
            .header("Origin", &self.origin)
            .header("Authorization", &self.auth)
            .send(serde_json::to_vec(&request)?)?;
        ensure!(response.status() == 200, "loopback request failed");
        let mut reply: Value = serde_json::from_slice(&response.body_mut().read_to_vec()?)?;
        ensure!(reply["ok"] == true, "node rejected request");
        Ok(reply["data"].take())
    }

    pub fn verify_run(&self, request: Value) -> Result<Value> {
        let run = self.call(request)?;
        until(15, || {
            let status = self.call(json!({"action":"status"}))?;
            let latest = &status["runs"][0];
            ensure!(latest["id"] == run["id"], "unexpected run ID");
            if latest["state"] == "running" {
                return Ok(None);
            }
            ensure!(latest["state"] == "succeeded", "task failed");
            Ok(Some(()))
        })?;
        Ok(run["id"].clone())
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn standalone() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let ui = Ui::open(tmp.path(), true)?;
    let mut home = ui.http.get(&ui.origin).call()?;
    ensure!(home.status() == 200 && home.body_mut().read_to_string()?.contains("MaaCloud"));

    // A relay page or an unauthenticated local caller must not be able to sign.
    let origin = ui.origin.as_str();
    let auth = Some(ui.auth.as_str());
    for (source, bearer, host) in [
        (origin, None, None),
        (origin, Some("Bearer wrong"), None),
        ("https://relay.invalid", auth, None),
        (origin, auth, Some("other.invalid")),
    ] {
        let mut request = ui
            .http
            .post(format!("{origin}/node/local"))
            .header("Origin", source);
        if let Some(key) = bearer {
            request = request.header("Authorization", key);
        }
        if let Some(host) = host {
            request = request.header("Host", host);
        }
        let response = request.send(r#"{"action":"start","engine":"mock"}"#)?;
        ensure!(
            response.status() == 400,
            "unexpected local authorization result"
        );
    }
    ensure!(ui.call(json!({"action":"status"}))?["runs"] == json!([]));
    ui.verify_run(json!({"action":"start","engine":"mock","seconds":0.1}))?;
    Ok(())
}
