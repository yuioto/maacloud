use crate::{
    http::Link,
    identity::{Peer, now, read},
    inbox::Inbox,
    runner::Runner,
    seal_result,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    fs::File,
    path::Path,
    time::{Duration, Instant},
};

pub fn run(url: &str, profile: &Path) -> Result<()> {
    managed(url, profile, None, None)
}

pub fn managed(
    url: &str,
    profile: &Path,
    idle_seconds: Option<u64>,
    parent: Option<i32>,
) -> Result<()> {
    use rustix::process::{Pid, getppid};
    anyhow::ensure!(
        idle_seconds.is_none_or(|n| (1..=86400).contains(&n)),
        "idle timeout must be 1 to 86400 seconds"
    );
    let parent = parent
        .map(|pid| Pid::from_raw(pid).context("invalid fleet parent"))
        .transpose()?;
    let orphaned = || parent.is_some() && getppid() != parent;
    anyhow::ensure!(!orphaned(), "fleet supervisor exited");
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(sig, Arc::clone(&stop))?;
    }
    let link = Link::new(url, profile, "agent")?;
    let root = profile.parent().context("profile path")?;
    let dir = root.join(&link.keys.node);
    let delegates = Peer::delegates(root, &link.keys.node)?;
    let responder = delegates.iter().any(|(role, _)| *role == "responder");
    std::fs::create_dir_all(&dir)?;
    let lock = File::create(dir.join("agent.lock"))?;
    lock.try_lock().context("agent already running")?;
    // Workers take a shared flock before touching the device. An old agent
    // may have been killed, so wait for its workers to release the seat.
    #[cfg(unix)]
    {
        let check = File::options()
            .create(true)
            .append(true)
            .open(dir.join("workers.lock"))?;
        check.try_lock().context("previous worker still active")?;
    }
    let config = dir.join("local.json");
    let mut cfg = if config.exists() {
        read(&config)?
    } else {
        json!({})
    };
    let mut local = crate::responder::local::Local::take(&dir, &mut cfg)?;
    let mut runner = Runner::load(&dir, cfg)?;
    let mut inbox = Inbox::load(&dir.join("inbox.sqlite"))?;
    eprintln!("Agent {} ready", link.keys.node);
    let mut backoff = 1;
    let mut pending: Option<(u64, Vec<u8>)> = None;
    let mut last_active = Instant::now();
    let stopping = || stop.load(Ordering::Relaxed) || orphaned();
    loop {
        let draining = stopping();
        if draining && parent.is_none() {
            return Ok(());
        }
        if draining {
            runner.tick()?;
        } else {
            runner.due()?;
            if let Some(model) = &mut local {
                model.tick(&mut runner)?;
            }
        }
        let occupied = runner.busy() || runner.session.is_some();
        let held =
            occupied || runner.awaiting_recovery() || local.as_ref().is_some_and(|m| m.busy());
        if held {
            last_active = Instant::now();
        }
        if let Some((expires, ref reply)) = pending {
            if now()? >= expires || link.post("reply", reply).is_ok() {
                pending = None;
            } else {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        }
        if draining {
            if !occupied {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        // Remote elastic workers have no local supervisor to discover their
        // schedules after a crash. Renew the wake lease until voluntary sleep.
        let remote = idle_seconds.is_some() && parent.is_none();
        let pending_incident = responder && local.is_none() && runner.needs_response()?;
        let hint: &[u8] = match (remote, pending_incident) {
            (false, false) => &[],
            (false, true) => b"1",
            (true, false) => b"2",
            (true, true) => b"3",
        };
        let wire = match link.post("poll", hint) {
            Ok(v) => {
                backoff = 1;
                v
            }
            Err(e) => {
                eprintln!("relay unavailable ({e}); retry in {backoff}s");
                for _ in 0..backoff * 5 {
                    if stopping() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                    runner.due()?;
                    if let Some(model) = &mut local {
                        model.tick(&mut runner)?;
                    }
                }
                backoff = (backoff * 2).min(8);
                continue;
            }
        };
        if wire.is_empty() {
            if let Some(idle) = idle_seconds
                && !held
                && !stopping()
                && last_active.elapsed() >= Duration::from_secs(idle)
            {
                let next = crate::schedule::next_due(&runner.db)?;
                let margin = if parent.is_some() { 5 } else { 30 };
                let soon = now()?.saturating_add(margin + 1);
                if next.is_none_or(|due| due > soon) {
                    // A host supervisor reads its private schedule locally.
                    // A separate cloud scaler needs one routing deadline.
                    let wake = if parent.is_some() {
                        0
                    } else {
                        next.map_or(0, |v| v - margin)
                    };
                    if link
                        .post("sleep", &wake.to_be_bytes())
                        .is_ok_and(|v| v == b"1")
                    {
                        eprintln!("Agent {} idle", link.keys.node);
                        return Ok(());
                    }
                    last_active = Instant::now();
                }
            }
            std::thread::sleep(Duration::from_millis(400));
            continue;
        }
        // The verified key determines the role, regardless of the relay route
        // or any claims inside the message. Reply only to the matching peer.
        let at = now()?;
        let peers = std::iter::once(("client", &link.keys.verify, &link.keys.encrypt)).chain(
            delegates
                .iter()
                .map(|(role, p)| (*role, &p.verify, &p.encrypt)),
        );
        let Some((role, encrypt, (ticket, input))) =
            peers.into_iter().find_map(|(role, verify, encrypt)| {
                inbox
                    .accept(verify, &link.keys.decrypt, at, &wire)
                    .ok()
                    .map(|v| (role, encrypt, v))
            })
        else {
            eprintln!("discarded invalid or duplicate command");
            continue;
        };
        let action = serde_json::from_slice::<Value>(&input)
            .map_err(Into::into)
            .and_then(|req| {
                // Passive console refreshes must not pin an idle cloud seat.
                if !matches!(
                    req["action"].as_str(),
                    Some("status" | "overview" | "incident")
                ) {
                    last_active = Instant::now();
                }
                match role {
                    "client" if req["action"] == "status" => {
                        let mut status = runner.execute(&req)?;
                        status["elastic"] = json!(idle_seconds.is_some());
                        status["local_model"] = json!(local.as_ref().map(|m| if m.busy() {
                            "thinking"
                        } else {
                            "ready"
                        }));
                        status["delegates"] =
                            json!(delegates.iter().map(|(role, _)| role).collect::<Vec<_>>());
                        Ok(status)
                    }
                    "client" => runner.execute(&req),
                    _ => runner.delegated(role, &req),
                }
            });
        let result = match action {
            Ok(data) => json!({"ok":true,"data":data}),
            Err(e) if role == "client" => json!({"ok":false,"error":e.to_string()}),
            Err(_) => json!({"ok":false,"error":"Delegate request rejected"}),
        };
        let mut bytes = serde_json::to_vec(&result)?;
        if bytes.len() > crate::MAX_BODY {
            bytes = serde_json::to_vec(&json!({"ok":false,"error":"response too large"}))?;
        }
        let reply = seal_result(&link.keys.sign, encrypt, ticket, &bytes)?;
        pending = Some((ticket.expires, reply));
    }
}
