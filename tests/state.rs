use maacloud::{
    Ticket,
    identity::{Identity, encode, now, provision},
    queue::Queue,
    runner::Runner,
    seal, seal_result,
};
use serde_json::json;
use tempfile::tempdir;

#[test]
fn routing_is_scoped_leased_and_expires() -> anyhow::Result<()> {
    let d = tempdir()?;
    let dir = d.path();
    provision(dir, "A")?;
    assert!(provision(dir, "A").is_err());
    assert!(provision(dir, "../bad").is_err());
    let client = Identity::load(&dir.join("client/A.secret.json"), "client")?;
    let agent = Identity::load(&dir.join("agent/A.secret.json"), "agent")?;
    let mut q = Queue::load(&dir.join("q.db"))?;
    let t = Ticket {
        id: [7; 16],
        issued: 10,
        expires: 70,
    };
    let packet = seal(&client.sign, &client.encrypt, t, b"status")?;
    let reply = seal_result(&agent.sign, &agent.encrypt, t, b"ok")?;
    let id = encode(t.id);
    q.exchange("A", "submit", &packet, 10)?;
    assert!(q.exchange("A", "submit", &packet, 10).is_err());
    assert!(q.exchange("B", "poll", &[], 10)?.is_empty());
    assert_eq!(q.exchange("A", "poll", &[], 10)?, packet);
    assert!(q.exchange("A", "poll", &[], 19)?.is_empty());
    drop(q);
    let mut q = Queue::load(&dir.join("q.db"))?;
    assert_eq!(q.exchange("A", "poll", &[], 20)?, packet);
    assert!(q.exchange("B", "reply", &reply, 20).is_err());
    q.exchange("A", "reply", &reply, 21)?;
    assert!(q.exchange("A", "poll", &[], 35)?.is_empty());
    assert!(q.exchange("B", "result", id.as_bytes(), 35)?.is_empty());
    assert_eq!(q.exchange("A", "result", id.as_bytes(), 35)?, reply);
    assert!(q.exchange("A", "result", id.as_bytes(), 70)?.is_empty());
    assert!(q.exchange("A", "submit", &packet, 70).is_err());
    Ok(())
}

#[test]
fn offline_plan_claim_survives_restart() -> anyhow::Result<()> {
    let d = tempdir()?;
    let dir = d.path();
    let mut r = Runner::load(dir, json!({}))?;
    let first = now()? + 1;
    let mut req = json!({"action":"schedule","first":first,"job":{"action":"start","engine":"mock","seconds":0}});
    r.execute(&req)?;
    req["job"]["action"] = "schedule".into();
    assert!(r.execute(&req).is_err());
    drop(r);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let mut r = Runner::load(dir, json!({}))?;
    r.due()?;
    assert_eq!(r.execute(&json!({"action":"plans"}))?[0]["remaining"], 0);
    std::thread::sleep(std::time::Duration::from_millis(150));
    r.tick()?;
    drop(r);
    let mut r = Runner::load(dir, json!({}))?;
    r.due()?;
    assert_eq!(
        r.execute(&json!({"action":"status"}))?["runs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Ok(())
}

#[test]
fn local_task_policy_is_checked_before_queueing() -> anyhow::Result<()> {
    let d = tempdir()?;
    let cfg = json!({"maa":"test","serial":"fixture","maa_tasks":["Award"]});
    let mut r = Runner::load(d.path(), cfg)?;
    let status = r.execute(&json!({"action":"status"}))?;
    assert_eq!(status["maa_tasks"], json!(["Award"]));
    let mut req = json!({"action":"schedule","first":now()?+15,
        "job":{"action":"start","engine":"maa","tasks":[{"type":"Fight"}]}});
    assert!(r.execute(&req).is_err());
    req["job"]["tasks"] = json!([{"type":"Award","params":[]}]);
    assert!(r.execute(&req).is_err());
    req["job"]["tasks"] = json!([{"type":"Award","params":{}}]);
    r.execute(&req)?;
    assert_eq!(
        r.execute(&json!({"action":"plans"}))?
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Ok(())
}
