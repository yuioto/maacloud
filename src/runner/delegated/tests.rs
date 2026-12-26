use super::*;

#[test]
fn only_local_jobs_and_own_stops() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cfg = json!({"assistant":{"allow_stop":true,"jobs":{
        "daily":{"action":"start","engine":"mock","seconds":100,"private":"SECRET"}
    }}});
    let start = json!({"action":"run_job","name":"daily","request_id":"a"});
    let mut r = Runner::load(dir.path(), cfg.clone())?;
    assert!(!r.cfg.to_string().contains("SECRET"));
    let view = r.delegated("assistant", &json!({"action":"overview"}))?;
    assert!(!view.to_string().contains("SECRET"));
    assert_eq!(view["jobs"], json!(["daily"]));
    assert!(r.delegated("responder", &start).is_err());
    let mut override_job = start.clone();
    override_job["seconds"] = 0.into();
    assert!(r.delegated("assistant", &override_job).is_err());
    let run = r.delegated("assistant", &start)?;
    assert_eq!(r.delegated("assistant", &start)?["id"], run["id"]);
    let stop = |id: &Value| json!({"action":"stop_job","id":id});
    r.delegated("assistant", &stop(&run["id"]))?;
    assert!(!r.busy());
    let other = r.execute(&json!({"action":"start","engine":"mock","seconds":100}))?;
    assert!(r.delegated("assistant", &stop(&other["id"])).is_err());
    assert!(r.busy());
    drop(r);
    let mut r = Runner::load(dir.path(), cfg)?;
    assert_eq!(r.delegated("assistant", &start)?["state"], "cancelled");
    let mut more = start.clone();
    more["request_id"] = "b".into();
    assert!(r.delegated("assistant", &more).is_err());
    more["name"] = "other".into();
    assert!(r.delegated("assistant", &more).is_err());
    assert_eq!(r.overview()?["runs"].as_array().unwrap().len(), 2);
    Ok(())
}

#[test]
fn uncertain_launch_is_never_retried_and_counts_toward_the_limit() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = json!({"assistant":{"daily_limit":1,"jobs":{
        "first":{"action":"start","engine":"mock"},
        "second":{"action":"start","engine":"mock"}
    }}});
    let mut r = Runner::load(temp.path(), cfg)?;
    r.db.execute(
        "INSERT INTO assistant_starts VALUES('pending','first',unixepoch(),NULL)",
        [],
    )?;
    assert_eq!(r.run_job("first", "pending")?["state"], "unknown");
    assert!(r.run_job("second", "pending").is_err());
    assert!(r.run_job("second", "different").is_err());
    assert!(!r.busy());
    Ok(())
}

#[test]
fn absent_policy_is_read_only_and_invalid_policy_fails_closed() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut r = Runner::load(temp.path(), json!({}))?;
    assert_eq!(r.overview()?["jobs"], json!([]));
    assert!(r.run_job("x", "r").is_err());
    drop(r);
    for invalid in [
        json!({"jobs":{"x":{"action":"offer"}}}),
        json!({"jobs":{"../x":{"action":"start","engine":"mock"}}}),
        json!({"allow_stopp":true}),
        json!({"cooldown_seconds":0}),
        json!({"daily_limit":0}),
    ] {
        assert!(Runner::load(temp.path(), json!({"assistant":invalid})).is_err());
    }
    Ok(())
}
