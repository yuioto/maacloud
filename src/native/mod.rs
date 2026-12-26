//! Workers run in fresh processes. Neither the coordinator nor the long-lived
//! node has to load a native engine, video encoder or project extension.
mod classic;
mod desktop;
pub(crate) mod display;
mod framework;
mod media;
pub(crate) mod pi;
pub(crate) mod progress;
pub(crate) use display::prepare_game;
pub(crate) use framework::preflight_game;

use crate::identity::{field, valid};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{fs::File, time::Duration};

fn supervise(parent: i32) -> Result<File> {
    use rustix::process::{Pid, Signal, getpgrp, getpid, getppid, kill_process_group};
    let pid = getpid();
    ensure!(getpgrp() == pid, "worker needs a private process group");
    let parent = Pid::from_raw(parent).context("missing worker parent")?;
    let lease = File::options()
        .create(true)
        .append(true)
        .open("workers.lock")?;
    lease.try_lock_shared().context("node is restarting")?;
    ensure!(
        getppid() == Some(parent),
        "node exited before worker startup"
    );
    std::thread::Builder::new()
        .name("watch-agent".into())
        .spawn(move || {
            while getppid() == Some(parent) {
                std::thread::sleep(Duration::from_millis(150));
            }
            let _ = kill_process_group(pid, Signal::KILL);
            std::process::exit(1);
        })?;
    Ok(lease)
}

/// Private stdin protocol for another copy of the same executable.
#[doc(hidden)]
pub fn worker(parent: i32) -> Result<()> {
    let _lease = supervise(parent)?;
    let message: Value = serde_json::from_reader(std::io::stdin().lock())?;
    let (cfg, job) = (&message["local"], &message["job"]);
    ensure!(
        cfg.is_object() && job.is_object(),
        "malformed worker request"
    );
    let id = field(&message, "id")?;
    ensure!(valid(id), "invalid worker ID");
    if let Some(path) = message["progress"].as_str() {
        progress::connect(path)?;
    }
    if job["action"] == "offer" {
        return media::run(cfg, job, id);
    }
    ensure!(job["action"] == "start", "invalid worker action");
    let engine = field(job, "engine")?;
    let target = if engine == "inspect" {
        field(job, "target")?
    } else {
        engine
    };
    match target {
        "adb" | "rrwl" if engine == "inspect" => display::wait_ready(cfg, target, true),
        "maa" | "maa_window" => {
            if engine == "maa" || target == "maa_window" {
                progress::phase("device");
                display::wait_ready(cfg, cfg["maa_backend"].as_str().unwrap_or("adb"), false)?;
            }
            classic::run(cfg, job)
        }
        "maafw" => framework::run(cfg, job),
        _ => bail!("unknown worker engine"),
    }
}
