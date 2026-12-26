//! Signed jobs and browser control of an existing, isolated X11 window.
#[path = "../support/xwayland.rs"]
mod xwayland;

use super::{
    chrome::Chrome,
    service::{Process, exe, provision, until},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, fs, net::TcpListener, path::Path, process::Command};
use x11rb::{protocol::xproto::*, rust_connection::RustConnection};
use xwayland::{drain, window};

fn job(page: &mut Chrome, mut request: Value) -> Result<String> {
    request["action"] = "start".into();
    request["timeout"] = 25.into();
    let run = page.eval(&format!("call({request})"))?;
    let id = run["id"].as_str().context("missing run ID")?;
    let result = until(30, || {
        let status = page.eval("call({action:'status'})")?;
        let last = &status["runs"][0];
        ensure!(last["id"] == id, "unexpected run");
        Ok((last["state"] != "running").then(|| last["state"].clone()))
    })?;
    let log = page.eval(&format!("call({{action:'log',id:{}}})", run["id"]))?;
    let log = log["log"].as_str().context("missing task log")?;
    ensure!(result == "succeeded", "window job failed: {log}");
    Ok(log.to_owned())
}

fn takeover(page: &mut Chrome, conn: &RustConnection, target: Window) -> Result<()> {
    page.click("#control")?;
    page.wait("screenVideo.videoWidth===960 && screenVideo.videoHeight===600 && channel?.readyState==='open'")?;
    page.click("#video")?;
    page.key("KeyA", true)?;
    // Observe the held key before disconnecting so an early release cannot
    // be mistaken for cleanup of the controller.
    let mut events = Vec::new();
    until(5, || {
        events.extend(drain(conn, target)?);
        Ok(events
            .iter()
            .any(|e| e.kind == KEY_PRESS_EVENT)
            .then_some(()))
    })?;
    ensure!(!events.iter().any(|e| e.kind == KEY_RELEASE_EVENT));
    page.click("#disconnect")?;
    page.wait("!$('view').disabled && !current && !manual && !peer")?;
    until(5, || {
        events.extend(drain(conn, target)?);
        Ok(events
            .iter()
            .any(|e| e.kind == KEY_RELEASE_EVENT)
            .then_some(()))
    })?;
    let clicks: Vec<_> = events
        .iter()
        .filter(|e| e.kind == BUTTON_PRESS_EVENT)
        .collect();
    ensure!(
        clicks.len() == 1 && clicks[0].x.abs_diff(480) <= 3 && clicks[0].y.abs_diff(300) <= 3,
        "browser click missed the center of the video"
    );
    let inputs: Vec<_> = events
        .iter()
        .filter(|e| e.kind != MOTION_NOTIFY_EVENT)
        .map(|e| (e.kind, e.detail))
        .collect();
    assert_eq!(
        inputs,
        [
            (BUTTON_PRESS_EVENT, 1),
            (BUTTON_RELEASE_EVENT, 1),
            (KEY_PRESS_EVENT, 38),
            (KEY_RELEASE_EVENT, 38)
        ]
    );
    Ok(())
}

#[test]
#[ignore = "requires rrwl, Xwayland, Chrome and MAAFW_BINARY_PATH; optional MAA_ROOT"]
fn signed_window_jobs_and_browser_takeover() -> Result<()> {
    xwayland::isolated(|conn, root| {
        let title = "Window fixture";
        let target = window(conn, root, 30, title, 0x148492)?;
        conn.configure_window(target, &ConfigureWindowAux::new().width(960).height(600))?
            .check()?;
        let (observer, _) = x11rb::connect(None)?;
        let other = window(&observer, root, 1010, "Unaffected", 0xFF1122)?;

        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let node = provision(dir, "local")?;
        let marker = dir.join("should-not-start");
        let profile = json!({"program":"/usr/bin/touch","args":[marker]});
        fs::write(node.join("game.json"), profile.to_string())?;
        let mut cfg = json!({
            "x11":{"title":title,"input":true}, "video":"x11","allow_control":true,
            "backend":"x11","controller":"Desktop","wait_ready_seconds":4,
            "game_profile":"game.json","project":Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture"),
            "framework_dir":fs::canonicalize(env::var("MAAFW_BINARY_PATH")?)?
        });
        if let Some(maa) = env::var_os("MAA_ROOT") {
            cfg["maa"] = json!(fs::canonicalize(maa)?);
            cfg["maa_backend"] = "x11".into();
            cfg["maa_tasks"] = json!(["StartUp", "Custom"]);
        }
        fs::write(node.join("local.json"), cfg.to_string())?;
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let mut service = Process::start(
            Command::new(exe())
                .arg("standalone")
                .arg(dir)
                .arg(port.to_string()),
        )?;
        let greeting = service.line("Open http://127.0.0.1:")?;
        let mut page = Chrome::open(greeting.trim_start_matches("Open ").trim())?;
        page.wait(
            "capabilities?.control && capabilities.video==='x11' && capabilities.game_launch",
        )?;
        if cfg["maa"].is_string() {
            page.select("#engine", "inspect")?;
            page.select("#choices select", "maa_window")?;
            ensure!(
                job(&mut page, json!({"engine":"inspect","target":"maa_window"}))?
                    .contains("MaaCore window ready")
            );
            page.select("#engine", "maa")?;
            let choices = page.eval("$('choices').innerText")?;
            let text = choices.as_str().context("missing classic form")?;
            ensure!(
                text.contains("UI scale to 100%") && text.contains("reuse an existing game window")
            );
            ensure!(
                page.eval("JSON.parse($('params').value).tasks[0].params.start_game_enabled")?
                    == false
            );
            job(
                &mut page,
                json!({"engine":"maa","tasks":[{"type":"Custom","params":{"task_names":["AwardCheckSkip"]}}]}),
            )?;
            ensure!(
                drain(conn, target)?.is_empty(),
                "classic check generated input"
            );
        }
        job(
            &mut page,
            json!({"engine":"maafw","tasks":[{"name":"Click"}]}),
        )?;
        let buttons: Vec<_> = drain(conn, target)?
            .iter()
            .filter(|e| e.kind != MOTION_NOTIFY_EVENT)
            .map(|e| (e.kind, e.detail))
            .collect();
        assert_eq!(
            buttons,
            [(BUTTON_PRESS_EVENT, 1), (BUTTON_RELEASE_EVENT, 1)]
        );
        takeover(&mut page, conn, target)?;
        drop(page);
        service.stop()?;
        ensure!(
            !marker.exists(),
            "node launched a program despite a matching window"
        );
        ensure!(
            conn.get_geometry(target)?.reply()?.width == 960,
            "node changed the external window"
        );
        ensure!(
            drain(&observer, other)?.is_empty(),
            "input reached unrelated window"
        );
        Ok(())
    })
}
