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

fn fail(node: &Node) -> Result<Value> {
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
