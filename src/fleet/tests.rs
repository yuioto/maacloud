use super::*;
use serde_json::json;
use std::fs;

#[test]
fn named_capacity_is_explicit_and_bounded() -> Result<()> {
    let capacity = |v| serde_json::from_value::<Config>(v)?.capacity();
    assert_eq!(capacity(json!({"fixed":["one"]}))?, 0);
    assert_eq!(capacity(json!({"elastic":["a","b"]}))?, 1);
    assert_eq!(
        capacity(json!({"fixed":["x"],"elastic":["a","b"],"max_running":3}))?,
        2
    );
    for invalid in [
        json!({}),
        json!({"fixed":["../other"]}),
        json!({"elastic":["a","a"]}),
        json!({"fixed":["x"],"elastic":["x"]}),
        json!({"fixed":["x"],"elastic":["a"],"max_running":1}),
        json!({"elastic":["x"],"max_running":2}),
        json!({"fixed":["x"],"max_running":0}),
        json!({"elastic":["x"],"idle_seconds":0}),
        json!({"elastic":["x"],"poll_seconds":11}),
        json!({"elastic":["x"],"max_runing":2}),
    ] {
        assert!(capacity(invalid).is_err());
    }
    Ok(())
}

struct Fake {
    unknown: bool,
    failed: bool,
    started: Vec<String>,
}

impl Runtime for Fake {
    fn state(&mut self, node: &str) -> Result<State> {
        ensure!(!self.unknown || node != "b", "unknown state");
        if self.failed && node == "b" {
            return Ok(State::Failed);
        }
        Ok(State::Stopped)
    }
    fn due(&self, _: &str) -> Result<bool> {
        Ok(true)
    }
    fn start(&mut self, node: &str, idle: Option<u64>) -> Result<()> {
        assert_eq!(idle, Some(60));
        self.started.push(node.to_owned());
        Ok(())
    }
}

#[test]
fn uncertain_slots_reserve_capacity_and_contenders_take_turns() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cfg: Config = serde_json::from_value(json!({"elastic":["a","b","c"]}))?;
    for name in &cfg.elastic {
        fs::write(
            dir.path().join(format!("{name}.secret.json")),
            json!({"node":name,"role":"fleet","token":"fixture"}).to_string(),
        )?;
    }
    let mut f = Fleet::load("http://127.0.0.1:1", dir.path(), &cfg, "fleet")?;
    let mut runtime = Fake {
        unknown: true,
        failed: false,
        started: vec![],
    };
    f.reconcile(&mut runtime);
    assert!(runtime.started.is_empty());
    runtime.unknown = false;
    for _ in 0..4 {
        f.reconcile(&mut runtime)
    }
    assert_eq!(runtime.started, ["a", "b", "c", "a"]);
    runtime.failed = true;
    f.reconcile(&mut runtime);
    assert_eq!(runtime.started.len(), 4);
    runtime.failed = false;
    f.reconcile(&mut runtime);
    assert_eq!(runtime.started[4], "c");
    Ok(())
}

#[test]
fn deployment_examples_match_runtime_and_keep_separate_credentials() -> Result<()> {
    let host: Config = serde_json::from_str(include_str!("../../deploy/host.json"))?;
    let cluster: Config = serde_json::from_str(include_str!("../../deploy/cluster.json"))?;
    assert_eq!(host.capacity()?, 1);
    assert_eq!(cluster.capacity()?, 1);
    assert_eq!(host.fixed, cluster.fixed);
    assert_eq!(host.elastic, cluster.elastic);
    let settings = serde_json::from_str::<serde_json::Value>(include_str!(
        "../../deploy/cluster.json"
    ))?["kubernetes"]
        .take();
    let controller: serde_json::Value =
        serde_json::from_str(include_str!("../../deploy/controller.json"))?;
    let access: serde_json::Value =
        serde_json::from_str(include_str!("../../deploy/permissions.json"))?;
    let spec = &controller["spec"]["template"]["spec"];
    assert_eq!(controller["spec"]["replicas"], 1);
    assert_eq!(controller["spec"]["strategy"]["type"], "Recreate");
    assert_eq!(spec["containers"][0]["args"][0], "fleet");
    assert_eq!(spec["containers"][0]["image"], settings["image"]);
    assert_ne!(settings["namespace"], controller["metadata"]["namespace"]);
    assert_eq!(
        access["items"][1]["metadata"]["namespace"],
        settings["namespace"]
    );
    assert_eq!(
        access["items"][1]["rules"][0]["verbs"],
        json!(["get", "create", "delete"])
    );
    assert_eq!(
        access["items"][2]["subjects"][0]["name"],
        spec["serviceAccountName"]
    );
    assert_eq!(
        access["items"][2]["subjects"][0]["namespace"],
        controller["metadata"]["namespace"]
    );
    Ok(())
}

#[test]
fn cluster_rejects_unsafe_targets_before_network_io() -> Result<()> {
    for (api, key, value) in [
        ("http://192.0.2.1", "image", "valid"),
        ("http://127.0.0.1", "token_file", "/tmp/no-token"),
        ("https://identity@invalid.test", "namespace", "workers"),
        ("https://api.invalid", "namespace", "../other"),
    ] {
        let cfg = serde_json::from_value(
            json!({"api":api,"namespace":"test","image":"worker",key:value}),
        )?;
        assert!(
            kubernetes::Cluster::new(cfg, "https://relay.invalid", ["home"].into_iter()).is_err()
        );
    }
    Ok(())
}
