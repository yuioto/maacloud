use super::service::{Node, Process, exe, until};
use anyhow::Result;
use maacloud::{
    http::Link,
    identity::{field, grant, now, read},
};
use serde_json::json;
use std::{process::Command, time::Duration};

#[test]
#[ignore = "uses a loopback relay and isolated worker processes"]
fn worker_registers_a_wake_after_work_and_never_shares_packet_access() -> Result<()> {
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let node = Node::new(root, "test")?;
    grant(root, "test", "fleet")?;
    let reader = read(&root.join("fleet/test.secret.json"))?;
    let http: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(3)))
        .build()
        .into();
    let post = |op: &str| -> Result<_> {
        Ok(http
            .post(format!("{}/v1/test/{op}", node.url()))
            .header(
                "Authorization",
                format!("Bearer {}", field(&reader, "token")?),
            )
            .send(&[] as &[u8])?)
    };
    assert_eq!(post("fleet/demand")?.status(), 200);
    for route in [
        "demand",
        "poll",
        "submit",
        "fleet/submit",
        "reply",
        "result",
        "seen",
        "sleep",
    ] {
        assert_eq!(post(route)?.status(), 400);
    }
    let path = root.join("agent/test.secret.json");
    let mut agent = Process::start(
        Command::new(exe())
            .arg("agent")
            .arg(node.url())
            .arg(&path)
            .args(["--idle-seconds", "2"]),
    )?;
    agent.line("Agent test ready")?;
    let client = Link::new(&node.url(), &root.join("client/test.secret.json"), "client")?;
    let due = now()? + 500;
    node.call(json!({"action":"schedule","first":due,"job":{"action":"start","engine":"mock"}}))?;
    let run = node.call(json!({"action":"start","engine":"mock","seconds":3.2}))?;
    std::thread::sleep(Duration::from_millis(2200));
    assert!(agent.0.try_wait()?.is_none());
    let state = node.status()?;
    assert_eq!(state["elastic"], true);
    assert_eq!(state["runs"][0]["id"], run["id"]);
    assert!(agent.wait(8)?.success());
    assert_eq!(client.post("seen", &[])?, b"0");
    let db = rusqlite::Connection::open(root.join("relay/relay.sqlite"))?;
    let wake: i64 = db.query_one("SELECT wake FROM nodes WHERE node='test'", [], |r| r.get(0))?;
    assert_eq!(wake as u64, due - 30);
    assert_eq!(post("fleet/demand")?.body_mut().read_to_string()?, "0");
    let _fixed = node.start()?;
    until(4, || Ok((client.post("seen", &[])? != b"0").then_some(())))?;
    assert_eq!(node.status()?["runs"][0]["state"], "succeeded");
    Ok(())
}
