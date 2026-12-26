use crate::{
    http::Link,
    identity::{Peer, now, read},
    inbox::Inbox,
    runner::Runner,
    seal_result,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{fs::File, path::Path, time::Duration};

pub fn run(url: &str, profile: &Path) -> Result<()> {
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
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        runner.due()?;
        if let Some(model) = &mut local {
            model.tick(&mut runner)?;
        }
        if let Some((expires, ref reply)) = pending {
            if now()? >= expires || link.post("reply", reply).is_ok() {
                pending = None;
            } else {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        }
        // A single routing bit avoids waking sleeping nodes to check for incidents.
        let hint: &[u8] = if responder && local.is_none() && runner.needs_response()? {
            b"1"
        } else {
            &[]
        };
        let wire = match link.post("poll", hint) {
            Ok(v) => {
                backoff = 1;
                v
            }
            Err(e) => {
                eprintln!("relay unavailable ({e}); retry in {backoff}s");
                for _ in 0..backoff * 5 {
                    if stop.load(Ordering::Relaxed) {
                        return Ok(());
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
            .and_then(|req| match role {
                "client" if req["action"] == "status" => {
                    let mut status = runner.execute(&req)?;
                    status["local_model"] =
                        json!(
                            local
                                .as_ref()
                                .map(|m| if m.busy() { "thinking" } else { "ready" })
                        );
                    status["delegates"] =
                        json!(delegates.iter().map(|(role, _)| role).collect::<Vec<_>>());
                    Ok(status)
                }
                "client" => runner.execute(&req),
                _ => runner.delegated(role, &req),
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
