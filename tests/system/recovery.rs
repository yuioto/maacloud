//! Real MaaFramework failure against a synthetic screen and fake ADB only.
use super::{adb, service::Node};
use anyhow::{Result, ensure};
use image::{Rgba, RgbaImage};
use maacloud::{http::Link, identity::grant};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn configure(dir: &Path, roles: &[&str]) -> Result<Value> {
    let mut cfg = adb::setup(dir)?;
    let file = dir.join("interface.json");
    let mut pi: Value = serde_json::from_slice(&fs::read(&file)?)?;
    // PI accepts this task, but the real framework cannot execute the
    // nonexistent entry. No gesture occurs before failure.
    pi["task"] = json!([{"name":"Blocked","entry":"MissingNode"}]);
    fs::write(file, pi.to_string())?;
    cfg["backend"] = "adb".into();
    cfg["recovery"] = json!({
        "roles":roles,"backend":"adb","size":[1280,720],
        "crop":[500,200,280,200],"buttons":{"dismiss":[70,40]},"expected":"expected.png"
    });
    RgbaImage::from_pixel(280, 200, Rgba([4, 44, 90, 255])).save(dir.join("expected.png"))?;
    RgbaImage::from_pixel(1280, 720, Rgba([4, 44, 90, 255])).save(dir.join("after.png"))?;
    Ok(cfg)
}

pub(super) fn fail(node: &Node) -> Result<Value> {
    let run = node.call(json!({"action":"start","engine":"maafw","tasks":[{"name":"Blocked"}]}))?;
    ensure!(
        node.finished(&run)?["state"] == "failed",
        "expected framework failure"
    );
    let event = node.status()?["incidents"][0].take();
    assert_eq!(event["phase"], "pipeline");
    Ok(event["id"].clone())
}

#[test]
#[ignore = "uses local relay, fake ADB and installed MaaFramework"]
fn visual_handoff_is_bound_to_fresh_pixels_and_one_approved_target() -> Result<()> {
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let node = Node::new(root, "test")?;
    grant(root, "test", "assistant")?;
    grant(root, "test", "responder")?;
    let ai = Link::new(
        &node.url(),
        &root.join("assistant/test.secret.json"),
        "assistant",
    )?;
    let ctl = Link::new(
        &node.url(),
        &root.join("responder/test.secret.json"),
        "responder",
    )?;
    let cfg = configure(&node.local, &["assistant"])?;
    fs::write(node.local.join("local.json"), cfg.to_string())?;
    let _agent = node.start()?;
    let id = fail(&node)?;
    let get = json!({"action":"incident"});
    assert_eq!(ai.call(&get)?["data"]["visual"], true);
    assert!(ctl.call(&get)?["data"]["visual"].is_null());
    let look = json!({"action":"observe","id":id});
    assert_eq!(ctl.call(&look)?["ok"], false);
    let frame = ai.call(&look)?["data"].take();
    assert_eq!(frame["size"], json!([280, 200]));
    assert_eq!(frame["buttons"], json!({"dismiss":[70,40]}));
    assert!(frame["image"].as_str().unwrap().starts_with("iVBOR"));
    let tap = |image: &Value, button: &str| json!({"action":"recover","id":id,"frame":image["frame"],"button":button});
    assert_eq!(ai.call(&tap(&frame, "spend"))?["ok"], false);
    let mut override_target = tap(&frame, "dismiss");
    override_target["x"] = 1.into();
    assert_eq!(ai.call(&override_target)?["ok"], false);
    let live = node.local.join("frame.png");
    let original = fs::read(&live)?;
    RgbaImage::from_pixel(1280, 720, Rgba([240, 130, 40, 255])).save(&live)?;
    assert_eq!(ai.call(&tap(&frame, "dismiss"))?["ok"], false);
    fs::write(&live, original)?;
    assert_eq!(ai.call(&tap(&frame, "dismiss"))?["ok"], false);
    let frame = ai.call(&look)?["data"].take();
    let request = tap(&frame, "dismiss");
    let result = ai.call(&request)?;
    assert_eq!(result["data"]["outcome"], "verified");
    assert_ne!(result["data"]["image"], frame["image"]);
    assert_eq!(ai.call(&request)?["ok"], false);
    assert_eq!(ai.call(&look)?["ok"], false);
    let status = node.status()?;
    assert_eq!(status["incidents"][0]["actor"], "assistant");
    assert_eq!(status["incidents"][0]["outcome"], "verified");
    assert_eq!(status["incidents"][0]["observations"], 2);
    assert_eq!(status["runs"][0]["state"], "failed");
    assert!(!status.to_string().contains("iVBOR"));
    let commands = fs::read_to_string(node.local.join("commands"))?;
    let inputs = commands
        .lines()
        .filter(|s| s.contains("shell input"))
        .collect::<Vec<_>>();
    assert_eq!(inputs, vec!["-s fixture shell input tap 570 240"]);
    Ok(())
}

fn model_handoff(local: bool, observe_only: bool) -> Result<()> {
    use super::service::{Process, exe, until};
    use anyhow::Context;
    use std::{process::Command, time::Duration};
    use tiny_http::{Response, Server};

    let temp = crate::dir::private()?;
    let root = temp.path();
    let mut node = Node::new(root, "private-seat")?;
    let role = if local { "local" } else { "responder" };
    let server = Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?;
    let model = root.join("model.json");
    fs::write(
        &model,
        json!({"endpoint":format!("http://{}/v1/chat/completions",server.server_addr()),
        "model":"fixture","vision":true,"structured":local})
        .to_string(),
    )?;
    let mut cfg = configure(&node.local, &[role])?;
    if observe_only {
        cfg["recovery"]["buttons"] = json!({});
    }
    if local {
        cfg["local_model"] = json!(model);
    } else {
        grant(root, "private-seat", "responder")?;
    }
    fs::write(node.local.join("local.json"), cfg.to_string())?;
    let _agent = node.start()?;
    let mut service = if local {
        node.call(
            json!({"action":"schedule","first":maacloud::identity::now()?+3,"job":{
            "action":"start","engine":"maafw","tasks":[{"name":"Blocked"}]}}),
        )?;
        node.relay.stop()?;
        None
    } else {
        fail(&node)?;
        let profile = root.join("responder/private-seat.secret.json");
        let link = Link::new(&node.url(), &profile, "responder")?;
        until(5, || {
            Ok((link.post("attention", &[])? == b"1").then_some(()))
        })?;
        Some(Process::start(
            Command::new(exe())
                .arg("respond")
                .arg(node.url())
                .arg(profile)
                .arg(&model)
                .arg("--once"),
        )?)
    };
    let mut req = server
        .recv_timeout(Duration::from_secs(16))?
        .context("missing visual model call")?;
    let body: Value = serde_json::from_reader(req.as_reader())?;
    let content = &body["messages"][1]["content"];
    let description: Value = serde_json::from_str(content[0]["text"].as_str().unwrap())?;
    let mut choices = vec![
        "review",
        "review_network",
        "review_login",
        "review_update",
        "review_maintenance",
        "review_dialog",
    ];
    let decision = if observe_only {
        "review_network"
    } else {
        choices.push("tap_dismiss");
        "tap_dismiss"
    };
    assert_eq!(
        description,
        json!({"engine":"maafw","phase":"pipeline","kind":"failed",
        "buttons":cfg["recovery"]["buttons"],"size":[280,200],"choices":choices})
    );
    assert!(
        content[1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,iVBOR")
    );
    assert!(!body.to_string().contains("private-seat"));
    let reply = if local {
        let format = &body["response_format"];
        assert_eq!(format["type"], "json_schema");
        let spec = &format["json_schema"];
        assert_eq!(spec["strict"], true);
        assert_eq!(spec["schema"]["additionalProperties"], false);
        assert_eq!(
            spec["schema"]["properties"]["decision"]["enum"],
            description["choices"]
        );
        json!({"decision":decision}).to_string()
    } else {
        assert!(body.get("response_format").is_none());
        decision.to_owned()
    };
    req.respond(Response::from_string(
        json!({"choices":[{"finish_reason":"stop","message":{"content":reply}}]}).to_string(),
    ))?;
    if let Some(process) = &mut service {
        assert!(process.wait(10)?.success());
    } else {
        // The relay stays down through the failure, model call and gesture.
        until(8, || {
            Ok((!node.local.join("after.png").exists()).then_some(()))
        })?;
        node.restart_relay(root)?;
    }
    let incident = node.status()?["incidents"][0].take();
    assert_eq!(incident["actor"], role);
    if observe_only {
        assert_eq!(incident["decision"], "review_network");
        assert!(incident["outcome"].is_null());
        assert!(node.local.join("after.png").exists());
        assert!(!fs::read_to_string(node.local.join("commands"))?.contains("shell input"));
    } else {
        assert_eq!(incident["decision"], "recover");
        assert_eq!(incident["outcome"], "verified");
    }
    assert_eq!(incident["observations"], 1);
    assert!(server.try_recv()?.is_none());
    Ok(())
}

#[test]
#[ignore = "requires a loopback model fixture, fake ADB and installed MaaFramework"]
fn control_plane_can_recover_an_opted_in_crop() -> Result<()> {
    model_handoff(false, false)
}

#[test]
#[ignore = "requires a loopback model fixture, fake ADB and installed MaaFramework"]
fn model_can_flag_a_suspected_cause_with_no_input_permission() -> Result<()> {
    model_handoff(false, true)
}

#[test]
#[ignore = "requires a loopback model fixture, fake ADB and installed MaaFramework"]
fn local_recovery_works_during_a_relay_outage() -> Result<()> {
    model_handoff(true, false)
}

#[test]
#[ignore = "uses local relay, fake ADB and the installed MaaCore library"]
fn classic_failure_is_actionable_without_restarting_the_chain() -> Result<()> {
    use super::service::until;
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let node = Node::new(root, "classic")?;
    grant(root, "classic", "assistant")?;
    let ai = Link::new(
        &node.url(),
        &root.join("assistant/classic.secret.json"),
        "assistant",
    )?;
    let mut cfg = configure(&node.local, &["assistant"])?;
    cfg["maa"] =
        json!(Path::new(&std::env::var_os("MAA_ROOT").expect("set MAA_ROOT")).canonicalize()?);
    cfg["maa_tasks"] = json!(["Custom"]);
    cfg["stall_seconds"] = 12.into();
    fs::write(node.local.join("local.json"), cfg.to_string())?;
    let _agent = node.start()?;
    let run = node.call(json!({"action":"start","engine":"maa","timeout":35,
        "tasks":[{"type":"Custom","params":{"task_names":["NoSuchMaaCloudFixture"]}},
                 {"type":"Custom","params":{"task_names":["AwardCheckSkip"]}}]}))?;
    let event = until(40, || {
        let event = ai.call(&json!({"action":"incident"}))?["data"].take();
        Ok(event.is_object().then_some(event))
    })?;
    assert_eq!(event["id"], run["id"]);
    assert_eq!(event["engine"], "maa");
    assert_eq!(event["phase"], "task");
    assert_eq!(event["visual"], true);
    let look = ai.call(&json!({"action":"observe","id":run["id"]}))?;
    let action =
        json!({"action":"recover","id":run["id"],"frame":look["data"]["frame"],"button":"dismiss"});
    assert_eq!(ai.call(&action)?["data"]["outcome"], "verified");
    let status = node.status()?;
    assert_eq!(status["runs"].as_array().unwrap().len(), 1);
    assert_ne!(status["runs"][0]["state"], "succeeded");
    let log = node.call(json!({"action":"log","id":run["id"]}))?;
    assert!(
        log["log"]
            .as_str()
            .unwrap()
            .matches("MaaCore Custom started")
            .count()
            <= 1
    );
    Ok(())
}

#[test]
#[ignore = "uses MCP stdio, a loopback relay, fake ADB and installed MaaFramework"]
fn mcp_delivers_cropped_images_and_a_reconcilable_one_shot_result() -> Result<()> {
    use super::mcp;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::Write;
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let node = Node::new(root, "test")?;
    grant(root, "test", "assistant")?;
    let cfg = configure(&node.local, &["assistant"])?;
    fs::write(node.local.join("local.json"), cfg.to_string())?;
    let _agent = node.start()?;
    let id = fail(&node)?;
    let profile = root.join("assistant/test.secret.json");
    let (_client, mut input, receive) = mcp::connect(&node, &profile)?;
    mcp::initialize(&mut input, &receive)?;
    let mut counter = 1;
    let mut call = |name: &str, args: Value| -> Result<Value> {
        counter += 1;
        writeln!(input, "{}", mcp::call(counter, name, args))?;
        let mut reply = receive()?;
        assert_eq!(reply["id"], counter);
        assert!(reply["result"].is_object());
        Ok(reply["result"].take())
    };
    let event = call("incident", json!({}))?["structuredContent"].take();
    assert_eq!(event["id"], id);
    assert_eq!(event["visual"], true);
    assert_eq!(event["choices"], json!([]));
    assert_eq!(
        call("respond", json!({"id":id,"decision":"review"}))?["isError"],
        true
    );
    let image = |packet: &Value| -> Result<RgbaImage> {
        assert_eq!(packet["isError"], false);
        assert_eq!(packet["content"].as_array().unwrap().len(), 2);
        assert!(!packet["content"][0].to_string().contains("iVBOR"));
        assert!(packet["structuredContent"].get("image").is_none());
        let media = &packet["content"][1];
        assert_eq!(media["type"], "image");
        assert_eq!(media["mimeType"], "image/png");
        let bytes = STANDARD.decode(media["data"].as_str().unwrap())?;
        let png = image::load_from_memory(&bytes)?.into_rgba8();
        assert_eq!(png.dimensions(), (280, 200));
        Ok(png)
    };
    let before = call("observe", json!({"id":id}))?;
    assert!(before["structuredContent"].get("reviews").is_none());
    let tap = json!({"id":id,"frame":before["structuredContent"]["frame"],"button":"dismiss"});
    let result = call("recover", tap.clone())?;
    assert_ne!(image(&before)?, image(&result)?);
    assert_eq!(result["structuredContent"]["outcome"], "verified");
    assert_eq!(call("recover", tap)?["isError"], true);
    assert_eq!(
        call("incident", json!({}))?["structuredContent"]["pending"],
        false
    );
    let recent = call("node_overview", json!({}))?["structuredContent"]["runs"][0].take();
    assert_eq!(recent["id"], id);
    assert_eq!(recent["state"], "failed");
    assert_eq!(recent["incident"]["outcome"], "verified");
    Ok(())
}

#[test]
#[ignore = "restarts isolated agents against a synthetic ADB screen and real MaaFramework"]
fn old_failure_cannot_grant_access_to_a_new_device_or_policy() -> Result<()> {
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let node = Node::new(root, "test")?;
    grant(root, "test", "assistant")?;
    let ai = Link::new(
        &node.url(),
        &root.join("assistant/test.secret.json"),
        "assistant",
    )?;
    let cfg = configure(&node.local, &["assistant"])?;
    let start = |settings: &Value| -> Result<_> {
        fs::write(node.local.join("local.json"), settings.to_string())?;
        node.start()
    };
    let mut worker = start(&cfg)?;
    let id = fail(&node)?;
    let incident = json!({"action":"incident"});
    let look = json!({"action":"observe","id":id});
    let frame = ai.call(&look)?["data"]["frame"].take();
    assert!(frame.is_string());
    worker.stop()?;
    let commands = fs::read(node.local.join("commands"))?;
    let mut different = cfg.clone();
    different["serial"] = "different".into();
    let mut targets = cfg.clone();
    targets["recovery"]["buttons"]["dismiss"] = json!([40, 35]);
    for changed in [different, targets] {
        let mut replacement = start(&changed)?;
        assert!(ai.call(&incident)?["data"]["visual"].is_null());
        assert_eq!(ai.call(&look)?["ok"], false);
        replacement.stop()?;
    }
    assert_eq!(fs::read(node.local.join("commands"))?, commands);
    let _agent = start(&cfg)?;
    assert_eq!(ai.call(&incident)?["data"]["visual"], true);
    assert_eq!(
        ai.call(&json!({"action":"recover","id":id,"frame":frame,"button":"dismiss"}))?["ok"],
        false
    );
    for _ in 0..2 {
        assert_eq!(ai.call(&look)?["ok"], true);
    }
    assert_eq!(ai.call(&look)?["ok"], false);
    assert_eq!(node.status()?["incidents"][0]["observations"], 3);
    assert!(node.local.join("after.png").exists());
    Ok(())
}
