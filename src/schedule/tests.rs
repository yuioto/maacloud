use super::*;
use tempfile::tempdir;

fn recurring(first: i64) -> Value {
    json!({"action":"schedule","first":first,"every":60,"count":5,"grace":10,
        "job":{"action":"start","engine":"mock","seconds":0}})
}

#[test]
fn failed_preflight_leaves_a_private_log_without_replaying_the_slot() -> Result<()> {
    let tmp = tempdir()?;
    let first = now()? as i64 + 120;
    let mut runner = Runner::load(tmp.path(), json!({"maa":"private-path","serial":"local"}))?;
    let mut req = recurring(first);
    req["job"] = json!({"action":"start","engine":"maa","tasks":[
        {"type":"StartUp","params":{"client_type":"private-value"}}]});
    runner.execute(&req)?;
    drop(runner);
    // The operator withdrew permission after authorizing the schedule.
    let mut runner = Runner::load(tmp.path(), json!({"maa":"private-path","maa_tasks":[]}))?;
    runner.due_at(first)?;
    runner.due_at(first + 1)?;
    let status = runner.execute(&json!({"action":"status"}))?;
    let run = &status["runs"][0];
    assert_eq!(status["runs"].as_array().unwrap().len(), 1);
    assert_eq!(run["state"], "failed");
    assert_eq!(status["incidents"][0]["kind"], "start_failed");
    assert_eq!(status["incidents"][0]["id"], run["id"]);
    assert_eq!(status["plans"][0]["last"], run["id"]);
    assert_eq!(status["plans"][0]["remaining"], 4);
    assert_eq!(status["plans"][0]["next"], first + 60);
    let log = runner.execute(&json!({"action":"log","id":run["id"]}))?;
    assert!(
        log["log"]
            .as_str()
            .unwrap()
            .contains("Node has not authorized")
    );
    assert!(!log.to_string().contains("private-"));
    assert!(!status.to_string().contains("private-"));
    let ack = json!({"action":"acknowledge","id":run["id"]});
    runner.execute(&ack)?;
    drop(runner);
    let mut runner = Runner::load(tmp.path(), json!({}))?;
    assert!(runner.execute(&ack).is_err());
    assert!(runner.execute(&json!({"action":"status"}))?["incidents"][0]["reviewed"].is_number());
    Ok(())
}

#[test]
fn final_slot_stays_eligible_until_its_grace_expires() -> Result<()> {
    let d = tempdir()?;
    let mut r = Runner::load(d.path(), json!({}))?;
    let first = now()? as i64 + 20;
    let mut request = recurring(first);
    request["grace"] = 120.into();
    r.execute(&request)?;
    // There is no sixth slot. The fifth is still within its own grace.
    r.due_at(first + 5 * 60 + 30)?;
    r.due_at(first + 5 * 60 + 35)?;
    let status = r.execute(&json!({"action":"status"}))?;
    assert_eq!(status["plans"][0]["remaining"], 0);
    assert_eq!(status["runs"].as_array().unwrap().len(), 1);
    assert_eq!(status["plans"][0]["last"], status["runs"][0]["id"]);
    Ok(())
}

#[test]
fn all_live_schedules_remain_manageable() -> Result<()> {
    let d = tempdir()?;
    let mut r = Runner::load(d.path(), json!({}))?;
    let request = recurring(now()? as i64 + 60);
    for _ in 0..100 {
        r.execute(&request)?;
    }
    assert!(r.execute(&request).is_err());
    let plans = r.execute(&json!({"action":"plans"}))?;
    assert_eq!(plans.as_array().unwrap().len(), 100);
    r.execute(&json!({"action":"unschedule","id":plans[0]["id"]}))?;
    r.execute(&request)?;
    Ok(())
}

#[test]
fn skip_is_bound_to_one_visible_occurrence_and_survives_restart() -> Result<()> {
    let d = tempdir()?;
    let mut r = Runner::load(d.path(), json!({}))?;
    let first = now()? as i64 + 120;
    let id = r.execute(&recurring(first))?["id"].clone();
    let skip = json!({"action":"skip","id":id,"next":first});
    r.execute(&skip)?;
    assert!(r.execute(&skip).is_err());
    drop(r);
    let mut r = Runner::load(d.path(), json!({}))?;
    r.due_at(first)?;
    let status = r.execute(&json!({"action":"status"}))?;
    assert_eq!(status["plans"][0]["next"], first + 60);
    assert_eq!(status["plans"][0]["remaining"], 4);
    assert!(status["runs"].as_array().unwrap().is_empty());
    r.due_at(first + 60)?;
    let status = r.execute(&json!({"action":"status"}))?;
    assert_eq!(status["runs"].as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
fn catch_up_once_and_skip_expired_windows() -> Result<()> {
    let d = tempdir()?;
    let mut r = Runner::load(d.path(), json!({}))?;
    let first = now()? as i64 + 20;
    let mut request = recurring(first);
    for bad in [json!(-1), json!("forever"), json!(86401)] {
        request["grace"] = bad;
        assert!(r.execute(&request).is_err());
    }
    r.execute(&recurring(first))?;
    r.due_at(first + 130)?;
    r.due_at(first + 130)?;
    let status = r.execute(&json!({"action":"status"}))?;
    assert_eq!(status["plans"][0]["remaining"], 2);
    assert_eq!(status["runs"].as_array().unwrap().len(), 1);
    r.due_at(first + 191)?;
    r.due_at(first + 300)?;
    let status = r.execute(&json!({"action":"status"}))?;
    assert_eq!(status["plans"][0]["remaining"], 0);
    assert_eq!(status["plans"][0]["last"], "missed");
    assert_eq!(status["incidents"][0]["kind"], "missed");
    assert_eq!(status["runs"].as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
fn pause_survives_restart_and_resume_skips_paused_slots() -> Result<()> {
    let d = tempdir()?;
    let mut r = Runner::load(d.path(), json!({}))?;
    let id = r.execute(&recurring(now()? as i64 + 60))?["id"].clone();
    r.execute(&json!({"action":"pause","id":id}))?;
    r.db.execute("UPDATE schedules SET next=unixepoch()-70", [])?;
    drop(r);
    let mut r = Runner::load(d.path(), json!({}))?;
    r.due()?;
    assert!(!r.busy());
    let resumed = r.execute(&json!({"action":"resume","id":id}))?;
    assert_eq!(resumed["skipped"], 2);
    r.due()?;
    let status = r.execute(&json!({"action":"status"}))?;
    assert_eq!(status["plans"][0]["remaining"], 3);
    assert_eq!(status["plans"][0]["paused"], false);
    assert!(status["runs"].as_array().unwrap().is_empty());
    Ok(())
}

#[test]
fn uncertain_or_timed_out_jobs_pause_later_runs() -> Result<()> {
    for interrupted in [false, true] {
        let d = tempdir()?;
        let mut r = Runner::load(d.path(), json!({}))?;
        let first = now()? as i64 + 20;
        let mut req = recurring(first);
        req["job"]["seconds"] = 60.into();
        req["job"]["timeout"] = 1.into();
        r.execute(&req)?;
        r.due_at(first)?;
        if interrupted {
            drop(r);
            r = Runner::load(d.path(), json!({}))?;
        } else {
            std::thread::sleep(std::time::Duration::from_millis(1100));
        }
        r.due_at(first + 60)?;
        let status = r.execute(&json!({"action":"status"}))?;
        assert_eq!(status["plans"][0]["paused"], true);
        assert_eq!(status["plans"][0]["remaining"], 4);
        assert_eq!(status["incidents"][0]["kind"], status["runs"][0]["state"]);
        assert_eq!(status["incidents"].as_array().unwrap().len(), 1);
        assert_eq!(
            status["runs"][0]["state"],
            if interrupted { "unknown" } else { "timed_out" }
        );
    }
    Ok(())
}
