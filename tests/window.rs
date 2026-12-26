use maacloud::{identity::now, runner::Runner};
use serde_json::json;
use tempfile::tempdir;

#[test]
fn require_explicit_local_window_and_permission() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    for cfg in [
        json!({"maa_backend":"x1"}),
        json!({"maa_backend":"rrwl","maa_pc_guard":"true"}),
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

#[test]
fn reject_takeover_of_a_view_only_window_before_stopping_a_job() -> anyhow::Result<()> {
    let root = tempdir()?;
    let cfg = json!({"video":"x11","x11":{"title":"private"},"allow_control":true});
    let mut node = Runner::load(root.path(), cfg)?;
    assert_eq!(node.execute(&json!({"action":"status"}))?["control"], false);
    let run = node.execute(&json!({"action":"start","engine":"mock","seconds":15}))?;
    let offer =
        json!({"action":"offer","sdp":"v=0\r\nm=video 9","control":true,"stop_run_id":run["id"]});
    assert!(node.execute(&offer).is_err());
    assert_eq!(node.execute(&json!({"action":"status"}))?["busy"], true);
    Ok(())
}

#[test]
fn game_profile_requires_a_stable_local_display_and_input() -> anyhow::Result<()> {
    let tmp = tempdir()?;
    let root = tmp.path();
    let marker = root.join("private-argument");
    std::fs::write(
        root.join("game.json"),
        json!({"program":"/usr/bin/touch","args":[marker],"env":{"PRIVATE":"private-value"}})
            .to_string(),
    )?;
    for mut cfg in [
        json!({}),
        json!({"maa":"installed","maa_backend":"adb"}),
        json!({"maa":"installed","maa_backend":"rrwl"}),
        json!({"maa":"installed","maa_backend":"rrwl","socket":"private","window":0}),
        json!({"maa":"installed","maa_backend":"rrwl","socket":"private","wait_ready_seconds":0}),
        json!({"maa":"installed","maa_backend":"x11","x11":{"title":"Game"}}),
        json!({"maa":"installed","maa_backend":"x11","x11":{"title":"Game","input":true,"pid":42}}),
        json!({"maa":"installed","maa_backend":"rrwl","socket":"private","project":"installed","backend":"adb"}),
    ] {
        cfg["game_profile"] = "game.json".into();
        assert!(Runner::load(root, cfg).is_err());
    }
    let mut node = Runner::load(
        root,
        json!({"maa":".","maa_backend":"rrwl","socket":"unavailable",
        "game_profile":"game.json","maa_tasks":["StartUp"]}),
    )?;
    assert_eq!(node.cfg["wait_ready_seconds"], 60);
    let info = node.execute(&json!({"action":"status"}))?;
    assert_eq!(info["game_launch"], true);
    assert!(!info.to_string().contains("private"));
    assert!(!info.to_string().contains("game.json"));
    let job = json!({"action":"start","engine":"maa","tasks":[{"type":"StartUp"}]});
    node.execute(&json!({"action":"template_save","job":job,"name":"Daily"}))?;
    node.execute(&json!({"action":"schedule","first":now()?+120,"job":job}))?;
    assert!(node.execute(&job).is_err());
    std::fs::write(root.join("libMaaCore.so"), "fixture")?;
    assert!(node.execute(&job).is_err());
    assert!(
        node.execute(&json!({"action":"launch","program":"/usr/bin/touch"}))
            .is_err()
    );
    assert!(!marker.exists());
    Ok(())
}
