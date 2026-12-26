//! Durable incident records contain no job arguments, logs or free text.
use super::Runner;
use anyhow::{Result, ensure};
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use serde_json::{Value, json};

#[cfg(test)]
mod tests;

pub(super) fn install(db: &Connection) -> Result<()> {
    // Record the transition in the transaction that changes the run. No
    // backfill of completed runs when an existing installation upgrades.
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS incidents(
            id TEXT PRIMARY KEY, engine TEXT NOT NULL, kind TEXT NOT NULL, raised INTEGER NOT NULL,
            actor TEXT, decision TEXT, decided INTEGER, probe TEXT UNIQUE, reviewed INTEGER);
        CREATE TABLE IF NOT EXISTS handoffs(
            id TEXT PRIMARY KEY, looks INTEGER NOT NULL, button TEXT, outcome TEXT);
        CREATE INDEX IF NOT EXISTS incident_queue ON incidents(reviewed,decision);
        CREATE TEMP TRIGGER run_failure AFTER UPDATE OF state ON runs
        WHEN NEW.state IN ('failed','timed_out','unknown','stalled') AND OLD.state='running'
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
        END;
        CREATE TEMP TRIGGER owner_changed_plan AFTER UPDATE OF paused,next ON schedules
        WHEN OLD.last=NEW.last
        BEGIN
            UPDATE incidents SET actor='owner',decision='managed',decided=unixepoch()
            WHERE id=OLD.last AND decision IS NULL AND reviewed IS NULL
               AND kind IN ('failed','start_failed');
        END;")?;
    if !db.column_exists(None, "incidents", "phase")? {
        db.execute_batch("ALTER TABLE incidents ADD COLUMN phase TEXT NOT NULL DEFAULT 'worker'")?;
    }
    if !db.column_exists(None, "handoffs", "binding")? {
        db.execute_batch("ALTER TABLE handoffs ADD COLUMN binding BLOB")?;
    }
    Ok(())
}

impl Runner {
    pub(crate) fn needs_response(&self) -> Result<bool> {
        Ok(self.db.query_one(
            "SELECT EXISTS(SELECT 1 FROM incidents WHERE reviewed IS NULL AND decision IS NULL)",
            [],
            |r| r.get(0),
        )?)
    }

    fn probe_job(&self) -> Value {
        json!({"action":"start","engine":"inspect","target":self.cfg["incident_probe"],"timeout":15})
    }

    pub(super) fn check_probe(&self) -> Result<()> {
        if let Some(target) = self.cfg.get("incident_probe") {
            ensure!(
                matches!(target.as_str(), Some("adb" | "rrwl")),
                "incident_probe must be adb or rrwl"
            );
            self.validate_job(&self.probe_job(), true)?;
        }
        Ok(())
    }

    pub(crate) fn incident(&self, role: &str) -> Result<Value> {
        let row=self.db.query_row(
            "SELECT i.id,i.engine,i.kind,unixepoch()-i.raised BETWEEN 0 AND 300,
                    EXISTS(SELECT 1 FROM schedules WHERE last=i.id AND remaining>0 AND paused=0),
                    i.id=(SELECT id FROM runs ORDER BY rowid DESC LIMIT 1),i.phase
             FROM incidents i WHERE reviewed IS NULL AND decision IS NULL ORDER BY i.rowid DESC LIMIT 1",
            [],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,
                      r.get::<_,bool>(3)?,r.get::<_,bool>(4)?,r.get::<_,Option<bool>>(5)?,r.get::<_,String>(6)?))).optional()?;
        let Some((id, engine, kind, fresh, scheduled, latest, phase)) = row else {
            return Ok(Value::Null);
        };
        let mut choices = vec!["review"];
        if fresh && matches!(kind.as_str(), "failed" | "start_failed") {
            if scheduled {
                choices.push("pause");
            }
            if latest == Some(true)
                && engine != "inspect"
                && self.cfg["incident_probe"].is_string()
                && !self.busy()
                && self.session.is_none()
            {
                choices.push("probe");
            }
        }
        if role == "assistant" && !self.assistant.allow_response {
            choices.clear();
        }
        let mut event =
            json!({"id":id,"engine":engine,"kind":kind,"phase":phase,"choices":choices});
        if fresh
            && latest == Some(true)
            && !self.busy()
            && self.session.is_none()
            && let Some(p) = &self.recovery
            && p.permits(role, &event, &self.cfg)
            && self.db.query_one::<bool, _, _>(
                "SELECT EXISTS(SELECT 1 FROM handoffs WHERE id=? AND binding=?)",
                rusqlite::params![id, p.binding(&self.cfg)?],
                |r| r.get(0),
            )?
        {
            event["visual"] = true.into();
        }
        Ok(event)
    }

    pub(crate) fn respond(&mut self, role: &str, id: &str, decision: &str) -> Result<Value> {
        let event = self.incident(role)?;
        let required = if super::VISUAL_REVIEWS.contains(&decision) {
            ensure!(
                event["visual"] == true
                    && self.recovery.as_ref().is_some_and(|r| r.observed(role, id)),
                "visual diagnosis requires a recent observation"
            );
            "review"
        } else {
            decision
        };
        ensure!(
            event["id"] == id
                && event["choices"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|c| c == required)),
            "expired or unauthorized response"
        );
        // Only the running agent writes this database. Commit before running
        // even a read-only check so a crash cannot dispatch the check twice.
        let tx = self.db.transaction()?;
        let n = tx.execute(
            "UPDATE incidents SET decision=?,actor=?,decided=unixepoch()
             WHERE id=? AND reviewed IS NULL AND decision IS NULL",
            [decision, role, id],
        )?;
        ensure!(n == 1, "incident already handled");
        if decision == "pause" {
            let n = tx.execute(
                "UPDATE schedules SET paused=1 WHERE last=? AND remaining>0 AND paused=0",
                [id],
            )?;
            ensure!(n == 1, "schedule changed");
        }
        tx.commit()?;
        self.invalidate_observation();
        if decision == "probe" {
            let run = self.execute(&self.probe_job())?;
            self.db.execute(
                "UPDATE incidents SET probe=? WHERE id=?",
                [crate::identity::field(&run, "id")?, id],
            )?;
        }
        Ok(json!({"decision":decision}))
    }

    pub(super) fn incident_history(&self) -> Result<Value> {
        let mut q=self.db.prepare(
            "SELECT i.id,i.engine,i.kind,i.raised,i.actor,i.decision,i.decided,i.probe,r.state,i.reviewed,i.phase,h.button,h.outcome,h.looks
             FROM incidents i LEFT JOIN handoffs h ON h.id=i.id LEFT JOIN runs r ON r.id=i.probe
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
                    "phase":r.get::<_,String>(10)?,
                    "button":r.get::<_,Option<String>>(11)?,
                    "outcome":r.get::<_,Option<String>>(12)?,
                    "observations":r.get::<_,Option<i64>>(13)?.unwrap_or(0),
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
