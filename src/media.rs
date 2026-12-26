use crate::{
    identity::{field, read},
    runner::{Runner, Worker},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

impl Runner {
    pub(crate) fn control_enabled(&self) -> bool {
        self.cfg["allow_control"] == true
            && (self.cfg["video"] != "x11" || self.cfg["x11"]["input"] == true)
    }

    pub(crate) fn session(&mut self, req: &Value) -> Result<Value> {
        if req["action"] == "disconnect" {
            if let Some((worker, _)) = &mut self.session {
                ensure!(req["id"] == worker.id, "session ID mismatch");
                worker.stop()?;
                self.session = None;
            }
            return Ok(json!({"closed":true}));
        }
        ensure!(self.session.is_none(), "session already active");
        ensure!(
            matches!(self.cfg["video"].as_str(), Some("adb" | "rrwl" | "x11")),
            "Enable video in the node configuration"
        );
        let sdp = field(req, "sdp")?;
        ensure!(
            sdp.len() < 65536 && sdp.starts_with("v=0") && sdp.contains("m=video "),
            "invalid SDP"
        );
        let control = req["control"] == true;
        if control {
            ensure!(self.control_enabled(), "Node has not authorized manual takeover");
            // Process the confirmed stop and seat handover in one agent turn.
            // A stale confirmation cannot cancel a different run.
            if let Some(id) = req.get("stop_run_id") {
                self.execute(&json!({"action":"stop","id":id}))?;
            }
            ensure!(!self.busy(), "Stop the automation task first");
        }
        let mut worker = Worker::launch(
            &self.dir,
            concat!(
                include_str!("../workers/x11.py"),
                "\n",
                include_str!("../workers/display.py"),
                "\n",
                include_str!("../workers/media.py")
            ),
            &self.cfg,
            req,
        )?;
        let answer = self.dir.join(format!("{}.answer", worker.id));
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) {
            if answer.exists() {
                let mut result = read(&answer)?;
                std::fs::remove_file(answer)?;
                result["id"] = worker.id.clone().into();
                self.session = Some((worker, control));
                return Ok(result);
            }
            if worker.done()?.is_some() {
                bail!("Video process failed to start. Check node log {}", worker.id);
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        bail!("Video handshake timed out")
    }
}
