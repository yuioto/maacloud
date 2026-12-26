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
fn full_relay_only_recycles_retrieved_replies_for_the_same_node() -> anyhow::Result<()> {
    let d = tempdir()?;
    let dir = d.path();
    let path = dir.join("q.db");
    provision(dir, "A")?;
    let client = Identity::load(&dir.join("client/A.secret.json"), "client")?;
    let agent = Identity::load(&dir.join("agent/A.secret.json"), "agent")?;
    let ticket = |n| Ticket {
        id: [n; 16],
        issued: 10,
        expires: 70,
    };
    let command = |n| seal(&client.sign, &client.encrypt, ticket(n), b"status");
    let id = |n| encode(ticket(n).id);
    let first = command(0)?;
    // An existing database has no record of whether old replies were read.
    rusqlite::Connection::open(&path)?.execute_batch(
        "CREATE TABLE packets(node TEXT,id TEXT,expires INTEGER,lease INTEGER DEFAULT 0,
         command BLOB,reply BLOB,PRIMARY KEY(node,id));",
    )?;
    let mut q = Queue::load(&path)?;
    q.exchange("A", "submit", &first, 10)?;
    for n in 1..64 {
        q.exchange("A", "submit", &command(n)?, 10)?;
    }
    let stop = seal(&client.sign, &client.encrypt, ticket(64), b"stop")?;
    let reply = seal_result(&agent.sign, &agent.encrypt, ticket(1), b"ok")?;
    assert_eq!(q.exchange("A", "poll", &[], 11)?, first);
    q.exchange("A", "poll", &[], 11)?;
    assert!(q.exchange("A", "result", id(1).as_bytes(), 11)?.is_empty());
    q.exchange("A", "reply", &reply, 12)?;
    assert!(q.exchange("B", "result", id(1).as_bytes(), 12)?.is_empty());
    assert!(q.exchange("A", "submit", &stop, 12).is_err());
    assert_eq!(q.exchange("A", "result", id(1).as_bytes(), 12)?, reply);
    drop(q);
    let mut q = Queue::load(&path)?;
    // A duplicate submit must not evict any data, including itself.
    assert!(q.exchange("A", "submit", &command(1)?, 13).is_err());
    assert!(q.exchange("A", "submit", &first, 13).is_err());
    assert_eq!(q.exchange("A", "result", id(1).as_bytes(), 13)?, reply);
    q.exchange("A", "submit", &stop, 14)?;
    assert!(q.exchange("A", "result", id(1).as_bytes(), 14)?.is_empty());
    assert!(q.exchange("A", "submit", &command(65)?, 14).is_err());
    assert_eq!(q.exchange("A", "poll", &[], 21)?, first);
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

#[test]
fn old_runs_survive_label_migration_and_pending_plans_come_first() -> anyhow::Result<()> {
    let d = tempdir()?;
    let old = rusqlite::Connection::open(d.path().join("jobs.sqlite"))?;
    old.execute_batch("CREATE TABLE runs(id TEXT PRIMARY KEY,engine TEXT,state TEXT,started INTEGER,ended INTEGER);
        INSERT INTO runs VALUES('old','maa','running',1,NULL);
        CREATE TABLE schedules(id TEXT PRIMARY KEY,next INTEGER,every INTEGER,remaining INTEGER,job TEXT,last TEXT);
        INSERT INTO schedules VALUES('old',1,0,0,'{}',NULL);")?;
    drop(old);
    let mut r = Runner::load(d.path(), json!({"maa":"test","serial":"fixture"}))?;
    r.execute(&json!({"action":"schedule","first":now()?+120,
        "job":{"action":"start","engine":"maa","tasks":[{"type":"Fight","params":{"stage":"private"}},{"type":"Award"}]}}))?;
    let info = r.execute(&json!({"action":"status"}))?;
    assert_eq!(info["runs"][0]["state"], "unknown");
    assert_eq!(info["plans"][0]["label"], "maa · Fight +1");
    assert_eq!(info["plans"][1]["id"], "old");
    assert!(!info.to_string().contains("private"));
    Ok(())
}

#[test]
fn relay_backend_only_reads_the_requested_role_digest() -> anyhow::Result<()> {
    use maacloud::{
        identity::digest,
        queue::{LocalRelay, RelayBackend},
    };
    let dir = tempdir()?;
    provision(dir.path(), "home")?;
    let profiles = dir.path().join("relay");
    let relay = LocalRelay::load(&profiles)?;
    let client = Identity::load(&dir.path().join("client/home.secret.json"), "client")?;
    assert_eq!(relay.token_digest("home", "client")?, digest(&client.token));
    assert_ne!(relay.token_digest("home", "agent")?, digest(&client.token));
    assert!(relay.token_digest("../client/home", "client").is_err());
    assert!(relay.token_digest("home", "node").is_err());
    std::fs::rename(profiles.join("home.secret.json"), profiles.join("disabled"))?;
    assert!(relay.token_digest("home", "client").is_err());
    Ok(())
}

#[test]
fn node_timeout_cannot_be_extended_by_a_job() -> anyhow::Result<()> {
    let d = tempdir()?;
    let mut r = Runner::load(d.path(), json!({"max_run_seconds":1}))?;
    for invalid in [json!(0), json!(-2), json!(0.5), json!("never")] {
        assert!(
            r.execute(&json!({"action":"start","engine":"mock","timeout":invalid}))
                .is_err()
        );
    }
    let run = r.execute(&json!({"action":"start","engine":"mock","seconds":60,"timeout":120}))?;
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let status = r.execute(&json!({"action":"status"}))?;
    assert_eq!(status["runs"][0]["id"], run["id"]);
    assert_eq!(status["runs"][0]["state"], "timed_out");
    assert_eq!(status["busy"], false);
    r.execute(&json!({"action":"start","engine":"mock","seconds":0}))?;
    Ok(())
}

#[test]
fn late_poll_preserves_the_actual_mock_deadline_order() -> anyhow::Result<()> {
    let a = tempdir()?;
    let b = tempdir()?;
    let mut short = Runner::load(a.path(), json!({}))?;
    let mut long = Runner::load(b.path(), json!({}))?;
    short.execute(&json!({"action":"start","engine":"mock","seconds":0.1,"timeout":1}))?;
    long.execute(&json!({"action":"start","engine":"mock","seconds":1.05,"timeout":1}))?;
    std::thread::sleep(std::time::Duration::from_millis(1150));
    let status = json!({"action":"status"});
    assert_eq!(short.execute(&status)?["runs"][0]["state"], "succeeded");
    assert_eq!(long.execute(&status)?["runs"][0]["state"], "timed_out");
    Ok(())
}

#[test]
fn stale_or_unauthorized_handover_never_cancels_a_run() -> anyhow::Result<()> {
    let d = tempdir()?;
    let mut r = Runner::load(d.path(), json!({"video":"rrwl","allow_control":true}))?;
    let run = r.execute(&json!({"action":"start","engine":"mock","seconds":60}))?;
    let mut offer = json!({"action":"offer","control":true,"sdp":"v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96","stop_run_id":"old"});
    assert!(r.execute(&offer).is_err());
    offer["stop_run_id"] = run["id"].clone();
    r.cfg["allow_control"] = false.into();
    assert!(r.execute(&offer).is_err());
    r.cfg["allow_control"] = true.into();
    offer["sdp"] = "".into();
    assert!(r.execute(&offer).is_err());
    assert!(r.busy());
    Ok(())
}
