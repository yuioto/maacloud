use maacloud::runner::Runner;
use serde_json::json;
use tempfile::tempdir;

#[test]
fn templates_are_local_inert_and_rechecked_at_dispatch() -> anyhow::Result<()> {
    let d = tempdir()?;
    let node = d.path().join("home");
    let cfg = json!({"maa":"test","maa_tasks":["Fight","Award"]});
    let mut r = Runner::load(&node, cfg.clone())?;
    let job = json!({"action":"start","engine":"maa","timeout":120,
        "tasks":[{"type":"Fight","params":{"stage":"private-stage"}},{"type":"Award"}]});
    let mut save = json!({"action":"template_save","name":"每日日常","job":job});
    r.execute(&save)?;
    assert!(r.execute(&save).is_err());
    save["replace"] = true.into();
    save["job"]["timeout"] = 180.into();
    r.execute(&save)?;
    drop(r);
    let mut r = Runner::load(&node, cfg)?;
    let summary = r.execute(&json!({"action":"status"}))?;
    assert_eq!(summary["templates"][0]["label"], "maa · Fight +1");
    assert!(!summary.to_string().contains("private-stage"));
    assert_eq!(summary["runs"], json!([]));
    let loaded = r.execute(&json!({"action":"template_get","name":"每日日常"}))?;
    assert_eq!(loaded, save["job"]);
    assert!(
        r.execute(&loaded).is_err(),
        "missing device must block dispatch"
    );
    let mut other = Runner::load(&d.path().join("other"), json!({}))?;
    assert_eq!(other.execute(&json!({"action":"templates"}))?, json!([]));
    assert_eq!(
        r.execute(&json!({"action":"template_delete","name":"每日日常"}))?["removed"],
        true
    );
    assert_eq!(r.execute(&json!({"action":"templates"}))?, json!([]));
    Ok(())
}
