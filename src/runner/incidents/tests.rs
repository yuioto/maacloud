use super::*;

fn failed(r: &Runner) -> Result<()> {
    r.db.execute_batch("
        INSERT INTO runs(id,engine,state,started,label) VALUES ('task','maa','running',unixepoch(),'SECRET');
        INSERT INTO schedules(id,next,every,remaining,job,last) VALUES ('plan',unixepoch()+300,600,3,'SECRET','task');
        UPDATE runs SET state='failed' WHERE id='task';")?;
    Ok(())
}

#[test]
fn assistant_sees_only_permitted_actions_and_can_reconcile_a_lost_reply() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut r = Runner::load(dir.path(), json!({}))?;
    failed(&r)?;
    let view = json!({"action":"overview"});
    assert_eq!(r.delegated("assistant", &view)?["allow_response"], false);
    assert_eq!(r.incident("assistant")?["choices"], json!([]));
    assert!(r.respond("assistant", "task", "review").is_err());
    drop(r);
    let mut r = Runner::load(dir.path(), json!({"assistant":{"allow_response":true}}))?;
    assert_eq!(
        r.incident("assistant")?["choices"],
        json!(["review", "pause"])
    );
    r.respond("assistant", "task", "pause")?;
    assert!(r.incident("assistant")?.is_null());
    let status = r.delegated("assistant", &view)?;
    assert_eq!(status["allow_response"], true);
    assert_eq!(status["runs"][0]["incident"]["decision"], "pause");
    assert!(!status.to_string().contains("SECRET"));
    Ok(())
}

#[test]
fn responder_can_only_consume_one_unmodified_incident() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut r = Runner::load(dir.path(), json!({}))?;
    failed(&r)?;
    assert!(r.needs_response()?);
    let event = r.delegated("responder", &json!({"action":"incident"}))?;
    assert_eq!(
        event,
        json!({"id":"task","engine":"maa","kind":"failed","phase":"worker","choices":["review","pause"]})
    );
    let req = json!({"action":"respond","id":"task","decision":"pause"});
    assert!(r.delegated("assistant", &req).is_err());
    assert!(r.respond("responder", "plan", "pause").is_err());
    for action in ["retry", "start", "stop", "resume", "acknowledge", "probe"] {
        assert!(r.respond("responder", "task", action).is_err());
    }
    r.delegated("responder", &req)?;
    assert!(!r.needs_response()?);
    drop(r);
    let mut r = Runner::load(dir.path(), json!({}))?;
    assert!(r.delegated("responder", &req).is_err());
    let status = r.execute(&json!({"action":"status"}))?;
    assert_eq!(status["plans"][0]["paused"], true);
    assert_eq!(status["plans"][0]["remaining"], 3);
    assert_eq!(status["incidents"][0]["actor"], "responder");
    assert_eq!(status["incidents"][0]["decision"], "pause");
    Ok(())
}

#[test]
fn override_or_expiry_prevents_a_stale_pause() -> Result<()> {
    for action in [
        "pause",
        "resume",
        "skip",
        "unschedule",
        "acknowledge",
        "age",
    ] {
        let dir = tempfile::tempdir()?;
        let mut r = Runner::load(dir.path(), json!({}))?;
        failed(&r)?;
        let next = r.execute(&json!({"action":"plans"}))?[0]["next"].take();
        if action == "age" {
            r.db.execute("UPDATE incidents SET raised=unixepoch()-301", [])?;
            assert_eq!(r.incident("responder")?["choices"], json!(["review"]));
        } else if action == "acknowledge" {
            r.acknowledge("task")?;
        } else {
            r.execute(&json!({"action":action,"id":"plan","next":next}))?;
        }
        assert!(r.respond("responder", "task", "pause").is_err(), "{action}");
    }
    Ok(())
}

#[test]
fn probes_are_local_and_probe_failures_do_not_recurse() -> Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(Runner::load(dir.path(), json!({"incident_probe":"maa"})).is_err());
    assert!(Runner::load(dir.path(), json!({"incident_probe":"adb"})).is_err());
    let r = Runner::load(
        dir.path(),
        json!({"incident_probe":"adb","serial":"SECRET"}),
    )?;
    failed(&r)?;
    let event = r.incident("responder")?;
    assert_eq!(event["choices"], json!(["review", "pause", "probe"]));
    assert!(!event.to_string().contains("SECRET"));
    r.db.execute_batch(
        "
        UPDATE incidents SET decision='probe',probe='check';
        INSERT INTO runs(id,engine,state,started) VALUES ('check','inspect','running',unixepoch());
        UPDATE runs SET state='timed_out' WHERE id='check';",
    )?;
    assert!(!r.needs_response()?);
    assert_eq!(r.incident_history()?[0]["probe_state"], "timed_out");
    Ok(())
}
