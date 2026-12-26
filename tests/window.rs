use maacloud::{identity::now, runner::Runner};
use serde_json::json;
use tempfile::tempdir;

#[test]
fn require_explicit_local_window_and_permission() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    for cfg in [
        json!({"maa_backend":"x1"}),
        json!({"maa_backend":"x11"}),
        json!({"video":"x11","x11":{"title":""}}),
        json!({"video":"x11","x11":{"title":"fixture","input":"true"}}),
        json!({"video":"x11","x11":{"title":"fixture","id":-8}}),
    ] {
        assert!(Runner::load(root, cfg).is_err());
    }
    let mut node = Runner::load(root, json!({"maa":"test"}))?;
    let probe = json!({"action":"schedule","first":now()?+300,
        "job":{"action":"start","engine":"inspect","target":"maa_window"}});
    assert!(node.execute(&probe).is_err());
    let mut cfg = json!({"maa":"test","maa_backend":"x11","x11":{"title":"private-title"}});
    let mut node = Runner::load(root, cfg.clone())?;
    let status = node.execute(&json!({"action":"status"}))?;
    assert!(!status.to_string().contains("private-title"));
    assert_eq!(status["maa_input"], false);
    node.execute(&probe)?;
    let mut job = json!({"action":"schedule","first":now()?+300,
        "job":{"action":"start","engine":"maa","x11":{"input":true},
            "tasks":[{"type":"StartUp","params":{"start_game_enabled":false}}]}});
    assert!(node.execute(&job).is_err());
    cfg["x11"]["input"] = true.into();
    let mut node = Runner::load(root, cfg)?;
    node.execute(&job)?;
    job["job"]["tasks"][0]["params"]["start_game_enabled"] = true.into();
    assert!(node.execute(&job).is_err());
    Ok(())
}
