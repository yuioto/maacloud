//! A live binary replacement and a sudden agent crash must not leave an
//! autonomous worker using the device. Only the temporary fake phone is used.
use super::{
    adb,
    service::{Node, exe, until},
};
use anyhow::{Context, Result, ensure};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    process::{Pid, PidfdFlags, pidfd_open},
};
use serde_json::json;
use std::fs;

#[test]
#[ignore = "requires Linux pidfds and loopback sockets"]
fn orphan() -> Result<()> {
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let node = Node::new(root, "test")?;
    let local = &node.local;
    let mut cfg = adb::setup(local)?;
    cfg["wait_ready_seconds"] = json!(90);
    fs::write(local.join("local.json"), serde_json::to_vec(&cfg)?)?;
    let booting = local.join("booting");
    fs::write(&booting, [])?;

    let installed = root.join("maacloud");
    fs::copy(exe(), &installed)?;
    let mut agent = node.launch(&installed)?;
    agent.line("Agent test ready")?;
    let replacement = root.join("replacement");
    fs::write(&replacement, [])?;
    fs::rename(replacement, installed)?;
    let probe = json!({"action":"start","engine":"inspect","target":"adb"});
    let run = node.call(probe.clone())?;
    let pid = until(5, || {
        for entry in fs::read_dir(local)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "pid") {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .context("missing worker PID")?;
                return Ok(Pid::from_raw(stem.parse()?));
            }
        }
        Ok(None)
    })?;
    ensure!(node.status()?["busy"] == true);
    // A pidfd remains attached to this worker even if its PID is reused.
    let fd = pidfd_open(pid, PidfdFlags::empty())?;
    ensure!(
        fs::canonicalize(format!("/proc/{}/cwd", pid.as_raw_nonzero()))? == local.canonicalize()?
    );
    let exited = |secs| -> Result<bool> {
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        Ok(poll(
            &mut fds,
            Some(&Timespec {
                tv_sec: secs,
                tv_nsec: 0,
            }),
        )? > 0)
    };
    ensure!(!exited(0)?);
    agent.0.kill()?;
    agent.wait(5)?;
    let stopped = exited(5)?;
    fs::remove_file(booting)?;
    if !stopped {
        // Allow the readiness-only probe to finish even on a failed assertion.
        let _ = exited(3);
        anyhow::bail!("worker survived agent crash");
    }
    let _restarted = until(5, || {
        let agent = node.launch(&exe())?;
        Ok(agent.line("Agent test ready").is_ok().then_some(agent))
    })?;
    let status = node.status()?;
    let last = &status["runs"][0];
    ensure!(status["busy"] == false && last["id"] == run["id"] && last["state"] == "unknown");
    let recovered = node.call(probe)?;
    ensure!(node.finished(&recovered)?["state"] == "succeeded");
    Ok(())
}
