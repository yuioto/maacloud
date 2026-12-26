//! End-to-end protocol checks with fresh credentials, a fake ADB and no real devices.
use super::{
    adb,
    service::{Node, exe, until},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use std::fs;

#[test]
#[ignore = "uses loopback and a temporary ADB fixture"]
fn network() -> Result<()> {
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let mut node = Node::new(root, "test")?;
    let local = &node.local;
    let mut cfg = adb::setup(local)?;
    cfg["controller"] = json!("My phone");
    let file = local.join("interface.json");
    let mut pi: Value = serde_json::from_slice(&fs::read(&file)?)?;
    pi["controller"][0]["name"] = cfg["controller"].clone();
    pi["option"]["Private"] = json!({"type":"input","inputs":[
        {"name":"pwd","password":true,"default":"HIDDEN-DEFAULT"}]});
    pi["task"]
        .as_array_mut()
        .context("missing tasks")?
        .push(json!({"name":"Login","entry":"Inspect","option":["Private"]}));
    fs::write(file, serde_json::to_vec(&pi)?)?;
    fs::write(local.join("local.json"), serde_json::to_vec(&cfg)?)?;
    let _agent = node.start()?;
    let mut duplicate = node.launch(&exe())?;
    ensure!(!duplicate.wait(5)?.success(), "second agent started");
    ensure!(
        duplicate.line("Error:")?.contains("already running"),
        "wrong duplicate agent error"
    );

    ensure!(node.status()?["busy"] == false);
    let catalog = node.call(json!({"action":"catalog"}))?;
    ensure!(catalog["adb"] == true && catalog["options"]["Private"]["locked"] == true);
    ensure!(
        !catalog.to_string().contains("HIDDEN-DEFAULT"),
        "password default leaked"
    );
    let rejected = node.request(json!({
        "action":"template_save","name":"login",
        "job":{"action":"start","engine":"maafw","tasks":[
            {"name":"Login","option":{"Private":{"pwd":"PRIVATE-MARKER"}}}
        ]}
    }))?;
    ensure!(
        rejected["ok"] == false
            && rejected["error"]
                .as_str()
                .is_some_and(|s| s.contains("password")),
        "password-bearing recipe not rejected"
    );
    ensure!(node.call(json!({"action":"templates"}))? == json!([]));
    let commands = local.join("commands");
    ensure!(!commands.exists());

    let done =
        node.call(json!({"action":"start","engine":"mock","seconds":0.1,"note":"PRIVATE-MARKER"}))?;
    ensure!(node.finished(&done)?["state"] == "succeeded");
    let log_contains = |run: &Value, marker: &str| -> Result<bool> {
        Ok(node.call(json!({"action":"log","id":run["id"]}))?["log"]
            .as_str()
            .is_some_and(|log| log.contains(marker)))
    };
    ensure!(log_contains(&done, "finished")?);
    let second = node.call(json!({"action":"start","engine":"mock","seconds":20}))?;
    ensure!(node.call(json!({"action":"stop","id":second["id"]}))?["idle"] == true);
    ensure!(node.finished(&second)?["state"] == "cancelled");

    let booting = local.join("booting");
    fs::write(&booting, [])?;
    let probe =
        node.call(json!({"action":"start","engine":"inspect","target":"adb","timeout":1}))?;
    ensure!(node.finished(&probe)?["state"] == "timed_out");
    ensure!(log_contains(&probe, "waiting for adb")?);
    fs::remove_file(booting)?;
    let ready = node.call(json!({"action":"start","engine":"inspect","target":"adb"}))?;
    ensure!(node.finished(&ready)?["state"] == "succeeded");
    let calls = fs::read_to_string(commands)?;
    ensure!(
        calls.lines().count() >= 2
            && calls
                .lines()
                .all(|x| x == "-s fixture shell getprop sys.boot_completed")
    );
    {
        let relay = Connection::open(root.join("relay/relay.sqlite"))?;
        let mode: String = relay.query_one("PRAGMA journal_mode", [], |r| r.get(0))?;
        ensure!(mode == "wal");
        let (total, leaks): (i64, i64) = relay.query_one(
            "SELECT count(reply), count(*) FILTER (WHERE instr(command, ?1)>0
             OR instr(reply, ?2)>0 OR instr(reply, ?3)>0) FROM packets",
            [b"PRIVATE-MARKER".as_slice(), b"finished", b"HIDDEN-DEFAULT"],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        ensure!(
            total > 0 && leaks == 0,
            "relay contained readable test markers"
        );
    }

    let first = maacloud::identity::now()? + 3;
    let plan = node.call(json!({"action":"schedule","first":first,
        "job":{"action":"start","engine":"mock","seconds":0.1}}))?;
    node.relay.stop()?;
    ensure!(
        maacloud::identity::now()? < first,
        "relay was still running at dispatch"
    );
    // Check the node's database before allowing the relay to restart.
    let jobs = Connection::open(local.join("jobs.sqlite"))?;
    let id: String = until(18, || {
        Ok(jobs
            .query_row(
                "SELECT runs.id FROM schedules JOIN runs ON runs.id=schedules.last
                 WHERE schedules.id=? AND remaining=0 AND runs.state='succeeded'",
                [plan["id"].as_str().context("missing plan ID")?],
                |r| r.get(0),
            )
            .optional()?)
    })?;
    node.restart_relay(root)?;
    let status = node.status()?;
    ensure!(status["plans"][0]["last"] == id && status["runs"][0]["id"] == id);
    ensure!(
        status["runs"]
            .as_array()
            .is_some_and(|runs| runs.len() == 5)
    );
    Ok(())
}
