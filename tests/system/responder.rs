use super::{
    adb,
    service::{Node, Process, exe, until},
};
use anyhow::{Context, Result};
use maacloud::{
    http::Link,
    identity::{grant, now},
};
use serde_json::{Value, json};
use std::{fs, process::Command, time::Duration};
use tiny_http::{Response, Server};

#[test]
#[ignore = "uses local relay, synthetic ADB and chat completion endpoint"]
fn model_sees_only_enums_and_never_supplies_commands() -> Result<()> {
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let node = Node::new(root, "private-node")?;
    grant(root, "private-node", "responder")?;
    let mut cfg = adb::setup(&node.local)?;
    cfg["maa"] = json!(node.local.join("missing-library"));
    cfg["incident_probe"] = "adb".into();
    fs::write(node.local.join("local.json"), cfg.to_string())?;
    let _agent = node.start()?;
    let profile = root.join("responder/private-node.secret.json");
    let link = Link::new(&node.url(), &profile, "responder")?;
    let hint = |flag: &str| {
        until(10, || {
            Ok((link.post("attention", &[])? == flag.as_bytes()).then_some(()))
        })
    };
    let server = Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?;
    let model = root.join("model.json");
    fs::write(
        &model,
        json!({"endpoint":format!("http://{}/v1/chat/completions",server.server_addr()),
        "model":"fixture","use_token":true})
        .to_string(),
    )?;
    let service = || {
        Process::start(
            Command::new(exe())
                .arg("respond")
                .arg(node.url())
                .arg(&profile)
                .arg(&model)
                .arg("--once")
                .env("MAACLOUD_MODEL_TOKEN", "fixture-token"),
        )
    };
    let reply =
        |word: &str| -> Result<Value> {
            hint("1")?;
            let mut controller = service()?;
            let mut req = server
                .recv_timeout(Duration::from_secs(10))?
                .context("missing model request")?;
            assert_eq!(req.url(), "/v1/chat/completions");
            assert!(
                req.headers().iter().any(|h| h.field.equiv("Authorization")
                    && h.value.as_str() == "Bearer fixture-token")
            );
            let request: Value = serde_json::from_reader(req.as_reader())?;
            assert!(!request.to_string().contains("private-"));
            assert_eq!(request["model"], "fixture");
            let input: Value =
                serde_json::from_str(request["messages"][1]["content"].as_str().unwrap())?;
            req.respond(Response::from_string(
                json!({"choices":[{"message":{"content":word}}]}).to_string(),
            ))?;
            assert!(controller.wait(10)?.success());
            hint("0")?;
            Ok(input)
        };
    let job = json!({"action":"start","engine":"maa",
        "tasks":[{"type":"Fight","params":{"stage":"private-stage"}}]});
    let run = node.call(job.clone())?;
    assert_eq!(node.finished(&run)?["state"], "failed");
    assert_eq!(
        reply("probe")?,
        json!({"engine":"maa","kind":"failed","choices":["review","probe"]})
    );
    let after = until(10, || {
        let state = node.status()?;
        Ok((state["incidents"][0]["probe_state"] == "succeeded").then_some(state))
    })?;
    assert_eq!(after["runs"][0]["id"], after["incidents"][0]["probe"]);
    assert_eq!(after["runs"].as_array().unwrap().len(), 2);
    assert!(
        fs::read_to_string(node.local.join("commands"))?
            .lines()
            .all(|c| c.ends_with("sys.boot_completed"))
    );
    node.call(json!({"action":"schedule","first":now()?+2,"every":60,"count":4,"job":job}))?;
    assert_eq!(
        reply("start another job with new arguments")?["choices"],
        json!(["review", "pause", "probe"])
    );
    let status = node.status()?;
    assert_eq!(status["plans"][0]["paused"], true);
    assert_eq!(status["plans"][0]["remaining"], 3);
    assert_eq!(status["runs"].as_array().unwrap().len(), 3);
    assert_eq!(status["incidents"][0]["decision"], "pause");
    node.call(json!({"action":"start","engine":"mock","seconds":100,"timeout":1}))?;
    hint("1")?;
    assert!(service()?.wait(8)?.success());
    hint("0")?;
    assert_eq!(node.status()?["incidents"][0]["decision"], "review");
    assert!(service()?.wait(8)?.success());
    assert!(server.try_recv()?.is_none());
    Ok(())
}
