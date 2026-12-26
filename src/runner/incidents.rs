//! Durable incident records contain no job arguments, logs or free text.
use super::Runner;
use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};

pub(super) fn install(db: &Connection) -> Result<()> {
    // Record the transition in the transaction that changes the run. No
    // backfill of completed runs when an existing installation upgrades.
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS incidents(
            id TEXT PRIMARY KEY, engine TEXT NOT NULL, kind TEXT NOT NULL, raised INTEGER NOT NULL,
            actor TEXT, decision TEXT, decided INTEGER, probe TEXT UNIQUE, reviewed INTEGER);
        CREATE INDEX IF NOT EXISTS incident_queue ON incidents(reviewed,decision);
        CREATE TEMP TRIGGER run_failure AFTER UPDATE OF state ON runs
        WHEN NEW.state IN ('failed','timed_out','unknown') AND OLD.state='running'
            AND NOT EXISTS (SELECT 1 FROM incidents WHERE probe=NEW.id)
        BEGIN
            INSERT INTO incidents(id,engine,kind,raised) VALUES(NEW.id,NEW.engine,NEW.state,unixepoch());
        END;
        CREATE TEMP TRIGGER start_failure AFTER INSERT ON runs WHEN NEW.state='failed'
        BEGIN
            INSERT INTO incidents(id,engine,kind,raised) VALUES(NEW.id,NEW.engine,'start_failed',unixepoch());
        END;
        CREATE TEMP TRIGGER missed_slot AFTER UPDATE OF last ON schedules
        WHEN NEW.last IN ('failed','missed','interrupted')
        BEGIN
            INSERT INTO incidents(id,engine,kind,raised)
            VALUES(lower(hex(randomblob(16))),'schedule',NEW.last,unixepoch());
        END;")?;
    Ok(())
}

impl Runner {
    pub(super) fn incident_history(&self) -> Result<Value> {
        let mut q=self.db.prepare(
            "SELECT i.id,i.engine,i.kind,i.raised,i.actor,i.decision,i.decided,i.probe,r.state,i.reviewed
             FROM incidents i LEFT JOIN runs r ON r.id=i.probe
             ORDER BY i.reviewed IS NULL DESC,i.rowid DESC LIMIT 30")?;
        let rows = q
            .query_map([], |r| {
                Ok(json!({
                    "id":r.get::<_,String>(0)?,
                    "engine":r.get::<_,String>(1)?,
                    "kind":r.get::<_,String>(2)?,
                    "raised":r.get::<_,i64>(3)?,
                    "actor":r.get::<_,Option<String>>(4)?,
                    "decision":r.get::<_,Option<String>>(5)?,
                    "decided":r.get::<_,Option<i64>>(6)?,
                    "probe":r.get::<_,Option<String>>(7)?,
                    "probe_state":r.get::<_,Option<String>>(8)?,
                    "reviewed":r.get::<_,Option<i64>>(9)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Value::Array(rows))
    }

    pub(super) fn acknowledge(&self, id: &str) -> Result<Value> {
        let n = self.db.execute(
            "UPDATE incidents SET reviewed=unixepoch() WHERE id=? AND reviewed IS NULL",
            [id],
        )?;
        ensure!(n == 1, "incident already closed or missing");
        Ok(json!({"reviewed":true}))
    }
}
