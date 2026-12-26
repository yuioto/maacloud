//! Signed jobs and browser control of an existing, isolated X11 window.
use super::xwayland::{self, drain, window};
use super::{
    chrome::Chrome,
    service::{Process, exe, provision, until},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, fs, net::TcpListener, path::Path, process::Command};
use x11rb::{protocol::xproto::*, rust_connection::RustConnection};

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

        let temp = crate::dir::private()?;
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

#[test]
#[ignore = "uses an isolated rrwl/Xwayland display, real MaaFramework and a loopback relay"]
fn visual_recovery_targets_the_failed_desktop_and_keeps_human_priority() -> Result<()> {
    use super::{recovery, service::Node};
    use base64::{Engine, engine::general_purpose::STANDARD};
    use maacloud::{http::Link, identity::grant};
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use x11rb::{connection::Connection, protocol::Event, wrapper::ConnectionExt as _};
    xwayland::isolated(|conn, root| {
        let title = "Recovery fixture";
        let target = window(conn, root, 0, title, 0x148492)?;
        conn.configure_window(
            target,
            &ConfigureWindowAux::new().width(1280).height(720).y(0),
        )?
        .check()?;
        let temp = crate::dir::private()?;
        let dir = temp.path();
        let node = Node::new(dir, "test")?;
        grant(dir, "test", "assistant")?;
        let link = Link::new(
            &node.url(),
            &dir.join("assistant/test.secret.json"),
            "assistant",
        )?;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture");
        let mut pi: Value = serde_json::from_slice(&fs::read(fixture.join("interface.json"))?)?;
        pi["task"] = json!([{"name":"Blocked","entry":"MissingNode"}]);
        pi["resource"][0]["path"] = json!([fixture.join("resource")]);
        fs::write(node.local.join("interface.json"), pi.to_string())?;
        let socket = Path::new(&env::var("XDG_RUNTIME_DIR")?).join("rrwl-x11/control.sock");
        for backend in ["rrwl", "x11"] {
            let settings = json!({"project":node.local,"controller":"Desktop","backend":backend,
                "socket":socket,"x11":{"title":title,"input":true},"wait_ready_seconds":5,
                "recovery":{"roles":["assistant"],"backend":backend,
                    "size":[1280,720],"crop":[400,200,320,240],"buttons":{"close":[51,64]}}
            });
            fs::write(node.local.join("local.json"), settings.to_string())?;
            let _agent = node.start()?;
            let id = recovery::fail(&node)?;
            let observe = || -> Result<Value> {
                let packet = link.call(&json!({"action":"observe","id":id}))?;
                assert_eq!(packet["ok"], true, "{backend}");
                let image = STANDARD.decode(packet["data"]["image"].as_str().unwrap())?;
                let crop = image::load_from_memory(&image)?.into_rgb8();
                assert_eq!(crop.dimensions(), (320, 240));
                assert_eq!(crop.get_pixel(45, 43).0, [0x14, 0x84, 0x92]);
                Ok(
                    json!({"action":"recover","id":id,"button":"close","frame":packet["data"]["frame"]}),
                )
            };
            if backend == "rrwl" {
                let request = observe()?;
                let mut guard = UnixStream::connect(&socket)?;
                guard.set_read_timeout(Some(std::time::Duration::from_secs(4)))?;
                writeln!(guard, "{}", json!({"op":"guard","window":1}))?;
                let mut header = [1; 5];
                guard.read_exact(&mut header)?;
                assert_eq!(header, [0; 5]);
                assert_eq!(link.call(&request)?["ok"], false);
                drop(guard);
            }
            let request = observe()?;
            let result = link.call(&request)?;
            assert_eq!(result["data"]["outcome"], "unchanged", "{backend}");
            assert_eq!(link.call(&request)?["ok"], false);
            conn.sync()?;
            let mut buttons = vec![];
            while let Some(event) = conn.poll_for_event()? {
                if let Event::ButtonPress(e) | Event::ButtonRelease(e) = &event {
                    assert_eq!(event.sent_event(), backend == "x11");
                    assert_eq!(e.event, target);
                    buttons.push((event.response_type(), e.detail, e.event_x, e.event_y));
                }
            }
            assert_eq!(
                buttons,
                [
                    (BUTTON_PRESS_EVENT, 1, 451, 264),
                    (BUTTON_RELEASE_EVENT, 1, 451, 264)
                ],
                "{backend}"
            );
        }
        Ok(())
    })
}
