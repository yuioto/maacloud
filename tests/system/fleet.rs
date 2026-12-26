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

fn host(root: &std::path::Path, url: &str, config: serde_json::Value) -> Result<Process> {
    let file = root.join("fleet.json");
    std::fs::write(&file, config.to_string())?;
    Process::start(
        Command::new(exe())
            .arg("fleet")
            .arg(url)
            .arg(root.join("agent"))
            .arg(file),
    )
}

fn active(dir: &std::path::Path) -> Result<bool> {
    let lock = dir.join("agent.lock");
    if !lock.try_exists()? {
        return Ok(false);
    }
    let file = std::fs::File::open(lock)?;
    Ok(matches!(
        file.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ))
}

#[test]
#[ignore = "starts several temporary workers on localhost"]
fn fixed_plus_elastic_respects_capacity_and_reuses_state() -> Result<()> {
    use super::service::provision;
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let owner = Node::new(root, "fixed")?;
    let a = provision(root, "a")?;
    let b = provision(root, "b")?;
    let config = json!({"fixed":["fixed"],"elastic":["a","b"],"max_running":2,"idle_seconds":1,"poll_seconds":1});
    let mut supervisor = host(root, &owner.url(), config.clone())?;
    supervisor.line("Fleet ready")?;
    supervisor.line("Agent fixed ready")?;
    assert!(!host(root, &owner.url(), config)?.wait(4)?.success());
    assert!(!active(&a)? && !active(&b)? && active(&owner.local)?);
    let link = |name: &str| {
        Link::new(
            &owner.url(),
            &root.join("client").join(format!("{name}.secret.json")),
            "client",
        )
    };
    let first = link("a")?;
    let second = link("b")?;
    let started = first.call(&json!({"action":"start","engine":"mock","seconds":3.5}))?;
    assert_eq!(started["ok"], true);
    let other = std::thread::spawn(move || second.call(&json!({"action":"status"})));
    until(12, || {
        assert!(active(&owner.local)?);
        assert!(!(active(&a)? && active(&b)?), "exceeded capacity");
        Ok(other.is_finished().then_some(()))
    })?;
    let other = other.join().unwrap()?;
    assert_eq!(other["data"]["elastic"], true);
    assert_eq!(other["data"]["runs"], json!([]));
    assert_eq!(first.post("seen", &[])?, b"0");
    until(5, || Ok((!active(&b)?).then_some(())))?;
    assert_eq!(owner.status()?["elastic"], false);
    let state = first.call(&json!({"action":"status"}))?;
    assert_eq!(state["data"]["runs"][0]["id"], started["data"]["id"]);
    assert_eq!(state["data"]["runs"][0]["state"], "succeeded");
    assert_eq!(state["data"]["runs"].as_array().unwrap().len(), 1);
    supervisor.stop()?;
    until(4, || {
        Ok((!active(&owner.local)? && !active(&a)? && !active(&b)?).then_some(()))
    })?;
    Ok(())
}

#[test]
#[ignore = "starts an isolated host fleet and interrupts its relay"]
fn sleeping_schedule_wakes_while_relay_is_down() -> Result<()> {
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let mut node = Node::new(root, "sleepy")?;
    let supervisor = host(
        root,
        &node.url(),
        json!({
            "elastic":["sleepy"],"idle_seconds":1,"poll_seconds":1
        }),
    )?;
    supervisor.line("Fleet ready")?;
    let due = now()? + 11;
    node.call(json!({"action":"schedule","first":due,"job":{"action":"start","engine":"mock","seconds":0}}))?;
    until(5, || Ok((!active(&node.local)?).then_some(())))?;
    let relay = rusqlite::Connection::open(root.join("relay/relay.sqlite"))?;
    let wake: i64 = relay.query_one("SELECT wake FROM nodes WHERE node='sleepy'", [], |r| {
        r.get(0)
    })?;
    assert_eq!(wake, 0, "host leaked the private schedule");
    drop(relay);
    node.relay.stop()?;
    until(12, || Ok(active(&node.local)?.then_some(())))?;
    let db = rusqlite::Connection::open(node.local.join("jobs.sqlite"))?;
    until(12, || {
        let n: i64 = db.query_one(
            "SELECT count(*) FROM runs WHERE state='succeeded'",
            [],
            |r| r.get(0),
        )?;
        Ok((n == 1).then_some(()))
    })?;
    node.restart_relay(root)?;
    let status = node.status()?;
    assert_eq!(status["plans"][0]["remaining"], 0);
    assert_eq!(status["runs"].as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
#[ignore = "uses a local fleet and a private Chrome profile"]
fn browser_refresh_neither_keeps_a_worker_alive_nor_wakes_it() -> Result<()> {
    use super::chrome::Chrome;
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let node = Node::new(root, "worker")?;
    let _fleet = host(
        root,
        &node.url(),
        json!({"elastic":["worker"],"poll_seconds":1,"idle_seconds":3}),
    )?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let ui = Process::start(
        Command::new(exe())
            .arg("ui")
            .arg(node.url())
            .arg(root.join("client"))
            .arg(port.to_string()),
    )?;
    let address = ui.line("Open http://127.0.0.1:")?;
    let mut page = Chrome::open(address.trim_start_matches("Open ").trim())?;
    page.viewport(390, 844)?;
    page.wait("!$('wake').hidden && $('online').innerText.includes('Offline')")?;
    assert!(!active(&node.local)?);
    page.click("#wake")?;
    page.wait("$('online').innerText.includes('Elastic') && $('wake').hidden")?;
    assert!(active(&node.local)?);
    page.eval("refresh()")?;
    until(8, || Ok((!active(&node.local)?).then_some(())))?;
    page.eval("refresh()")?;
    page.wait("!$('wake').hidden && $('online').innerText.includes('Sleeping')")?;
    assert_eq!(page.eval("document.body.scrollWidth <= innerWidth")?, true);
    for _ in 0..3 {
        page.eval("refresh()")?;
    }
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!active(&node.local)?);
    page.click("#wake")?;
    page.wait("$('online').innerText.includes('Elastic') && $('wake').hidden")?;
    assert_eq!(node.status()?["runs"], json!([]));
    Ok(())
}

#[test]
#[ignore = "kills an isolated elastic worker and restarts its loopback relay"]
fn worker_disappearance_preserves_demand_without_replaying_an_interrupted_job() -> Result<()> {
    let temp = crate::dir::private()?;
    let root = temp.path();
    let mut node = Node::new(root, "worker")?;
    let url = node.url();
    let path = root.join("agent/worker.secret.json");
    let link = Link::new(&url, &path, "agent")?;
    let start = || {
        Process::start(
            Command::new(exe())
                .arg("agent")
                .arg(&url)
                .arg(&path)
                .args(["--idle-seconds", "2"]),
        )
    };
    let mut worker = start()?;
    worker.line("Agent worker ready")?;
    let due = now()? + 180;
    node.call(json!({"action":"schedule","first":due,
        "job":{"action":"start","engine":"mock","seconds":0}}))?;
    let job = node.call(json!({"action":"start","engine":"mock","seconds":90}))?;
    assert_eq!(link.post("demand", &[])?, b"0");
    worker.0.kill()?;
    assert!(!worker.wait(3)?.success());
    node.relay.stop()?;
    node.restart_relay(root)?;
    // No status request or task ticket can be the reason to wake.
    until(19, || Ok((link.post("demand", &[])? == b"1").then_some(())))?;
    let mut replacement = start()?;
    replacement.line("Agent worker ready")?;
    let status = node.status()?;
    assert_eq!(status["runs"].as_array().unwrap().len(), 1);
    assert_eq!(status["runs"][0]["id"], job["id"]);
    assert_eq!(status["runs"][0]["state"], "unknown");
    assert_eq!(status["incidents"][0]["kind"], "unknown");
    assert_eq!(status["plans"][0]["next"], due);
    assert!(replacement.wait(6)?.success());
    assert_eq!(link.post("demand", &[])?, b"0");
    let db = rusqlite::Connection::open(root.join("relay/relay.sqlite"))?;
    let wake: i64 = db.query_one("SELECT wake FROM nodes WHERE node='worker'", [], |r| {
        r.get(0)
    })?;
    assert_eq!(wake as u64, due - 30);
    Ok(())
}

#[test]
#[ignore = "starts and drains two isolated elastic workers in parallel"]
fn parallel_demands_scale_out_and_shutdown_drains_both_seats() -> Result<()> {
    use rustix::process::{Pid, Signal, kill_process};
    let temp = crate::dir::private()?;
    let root = temp.path();
    let first = Node::new(root, "a")?;
    let b = super::service::provision(root, "b")?;
    let mut supervisor = host(
        root,
        &first.url(),
        json!({
            "elastic":["a","b"],"max_running":2,"idle_seconds":2,"poll_seconds":1
        }),
    )?;
    supervisor.line("Fleet ready")?;
    assert!(!active(&first.local)? && !active(&b)?);
    let launch = |name: &str| -> Result<_> {
        let link = Link::new(
            &first.url(),
            &root.join(format!("client/{name}.secret.json")),
            "client",
        )?;
        Ok(std::thread::spawn(move || {
            link.call(&json!({"action":"start","engine":"mock","seconds":4.5}))
        }))
    };
    let a_job = launch("a")?;
    let b_job = launch("b")?;
    let a_run = a_job.join().unwrap()?;
    let b_run = b_job.join().unwrap()?;
    assert_eq!(a_run["ok"], true);
    assert_eq!(b_run["ok"], true);
    assert!(active(&first.local)? && active(&b)?);
    kill_process(Pid::from_child(&supervisor.0), Signal::TERM)?;
    assert!(supervisor.wait(10)?.success());
    for (dir, run) in [(&first.local, a_run), (&b, b_run)] {
        assert!(!active(dir)?);
        let db = rusqlite::Connection::open(dir.join("jobs.sqlite"))?;
        let state: String = db.query_one(
            "SELECT state FROM runs WHERE id=?",
            [run["data"]["id"].as_str().unwrap()],
            |r| r.get(0),
        )?;
        assert_eq!(state, "succeeded");
    }
    Ok(())
}
