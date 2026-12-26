//! Two native engines, one private fake phone, no relay at dispatch.
use super::{
    adb,
    service::{Node, until},
};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde_json::json;
use std::{collections::BTreeMap, env, fs, path::Path};

struct Completed {
    plan: String,
    engine: String,
    state: String,
    started: i64,
    ended: i64,
    run: String,
}

#[test]
#[ignore = "requires MAA_ROOT and MAAFW_BINARY_PATH, uses a synthetic phone"]
fn hosted() -> Result<()> {
    let tmp = crate::dir::private()?;
    let mut node = Node::new(tmp.path(), "night")?;
    let local = &node.local;
    let mut cfg = adb::setup(local)?;
    cfg["maa"] =
        json!(Path::new(&env::var_os("MAA_ROOT").context("set MAA_ROOT")?).canonicalize()?);
    cfg["maa_tasks"] = json!(["Custom"]);
    fs::write(local.join("local.json"), serde_json::to_vec(&cfg)?)?;
    let mut agent = node.start()?;
    let first = maacloud::identity::now()? + 7;
    let mut plans = BTreeMap::new();
    for (engine, task) in [
        (
            "maa",
            json!({"type":"Custom","params":{"task_names":["AwardCheckSkip"]}}),
        ),
        ("maafw", json!({"name":"Click"})),
    ] {
        let plan = node.call(json!({"action":"schedule","first":first,"grace":90,
            "job":{"action":"start","engine":engine,"tasks":[task],"timeout":30}}))?;
        plans.insert(
            plan["id"].as_str().context("missing plan ID")?.to_owned(),
            engine,
        );
    }
    node.relay.stop()?;
    agent.stop()?;
    ensure!(maacloud::identity::now()? < first && !local.join("commands").exists());
    agent = node.start()?;
    ensure!(node.relay.0.try_wait()?.is_some());

    let db = Connection::open(local.join("jobs.sqlite"))?;
    let mut query = db.prepare(
        "SELECT schedules.id,runs.engine,runs.state,runs.started,runs.ended,runs.id
         FROM schedules JOIN runs ON runs.id=schedules.last
         WHERE remaining=0 AND runs.ended IS NOT NULL ORDER BY runs.rowid",
    )?;
    let rows = until(80, || {
        ensure!(agent.0.try_wait()?.is_none(), "offline agent exited");
        let rows = query
            .query_map([], |r| {
                Ok(Completed {
                    plan: r.get(0)?,
                    engine: r.get(1)?,
                    state: r.get(2)?,
                    started: r.get(3)?,
                    ended: r.get(4)?,
                    run: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((rows.len() == 2).then_some(rows))
    })?;
    let total: i64 = db.query_one("SELECT count(*) FROM runs", [], |r| r.get(0))?;
    ensure!(total == 2, "unexpected extra run");
    let mut previous = i64::try_from(first)?;
    for r in rows {
        ensure!(plans.remove(&r.plan) == Some(r.engine.as_str()));
        ensure!(
            previous <= r.started && r.started <= r.ended,
            "runs overlap or started early"
        );
        previous = r.ended;
        ensure!(r.state == "succeeded", "{} scheduled run failed", r.engine);
        let marker = if r.engine == "maa" {
            "MaaCore event 3"
        } else {
            "completed Inspect"
        };
        let log = fs::read(local.join(format!("{}.log", r.run)))?;
        ensure!(
            String::from_utf8_lossy(&log).contains(marker),
            "missing engine completion marker"
        );
    }
    ensure!(
        fs::read_to_string(local.join("commands"))?
            .matches("shell input tap")
            .count()
            == 1
    );
    Ok(())
}
