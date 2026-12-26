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
    started: Vec<String>,
}

impl Runtime for Fake {
    fn state(&mut self, node: &str) -> Result<State> {
        ensure!(!self.unknown || node != "b", "unknown state");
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
        started: vec![],
    };
    f.reconcile(&mut runtime);
    assert!(runtime.started.is_empty());
    runtime.unknown = false;
    for _ in 0..4 {
        f.reconcile(&mut runtime)
    }
    assert_eq!(runtime.started, ["a", "b", "c", "a"]);
    Ok(())
}
