//! Delegates have a separate, closed command vocabulary.
use super::Runner;
use crate::identity::{field, valid};
use anyhow::{Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Assistant {
    jobs: BTreeMap<String, Value>,
    allow_stop: bool,
    pub(super) allow_response: bool,
    cooldown_seconds: i64,
    daily_limit: i64,
}

impl Default for Assistant {
    fn default() -> Self {
        Self {
            jobs: BTreeMap::new(),
            allow_stop: false,
            allow_response: false,
            cooldown_seconds: 300,
            daily_limit: 10,
        }
    }
}

impl Assistant {
    pub(super) fn take(cfg: &mut Value) -> Result<Self> {
        let Some(value) = cfg.as_object_mut().and_then(|c| c.remove("assistant")) else {
            return Ok(Self::default());
        };
        let p: Self = serde_json::from_value(value)?;
        ensure!(
            p.jobs.len() <= 32 && p.jobs.keys().all(|k| valid(k)),
            "invalid assistant job aliases"
        );
        ensure!(
            (1..=86400).contains(&p.cooldown_seconds) && (1..=1000).contains(&p.daily_limit),
            "invalid assistant limits"
        );
        Ok(p)
    }
}

impl Runner {
    pub(super) fn prepare_assistant(&self) -> Result<()> {
        for job in self.assistant.jobs.values() {
            self.validate_job(job, false)?;
        }
        self.db.execute_batch("CREATE TABLE IF NOT EXISTS assistant_starts(
            request TEXT PRIMARY KEY, name TEXT NOT NULL, started INTEGER NOT NULL, run TEXT UNIQUE);
            CREATE INDEX IF NOT EXISTS assistant_recent ON assistant_starts(started);")?;
        Ok(())
    }

    pub(crate) fn delegated(&mut self, role: &str, req: &Value) -> Result<Value> {
        self.tick()?;
        let fields = req.as_object().map_or(0, |o| o.len());
        match (role, field(req, "action")?, fields) {
            ("assistant" | "responder" | "local", "incident", 1) => self.incident(role),
            ("assistant" | "responder" | "local", "respond", 3)
                if role != "assistant" || self.assistant.allow_response =>
            {
                self.respond(role, field(req, "id")?, field(req, "decision")?)
            }
            ("assistant" | "responder" | "local", "observe", 2) => self.handoff(role, req, false),
            ("assistant" | "responder" | "local", "recover", 4) => self.handoff(role, req, true),
            ("assistant", "overview", 1) => self.overview(),
            ("assistant", "run_job", 3) => {
                self.run_job(field(req, "name")?, field(req, "request_id")?)
            }
            ("assistant", "stop_job", 2) if self.assistant.allow_stop => {
                let id = field(req, "id")?;
                ensure!(
                    self.running.as_ref().is_some_and(|w| w.id == id),
                    "no active run"
                );
                let own: bool = self.db.query_one(
                    "SELECT EXISTS(SELECT 1 FROM assistant_starts WHERE run=?)",
                    [id],
                    |r| r.get(0),
                )?;
                ensure!(own, "not an assistant run");
                self.execute(&json!({"action":"stop","id":id}))
            }
            _ => bail!("unsupported delegate action"),
        }
    }

    fn run_job(&mut self, name: &str, request: &str) -> Result<Value> {
        ensure!(valid(request), "invalid request ID");
        let prior = self.db.query_row(
            "SELECT a.name,a.run,r.state FROM assistant_starts a LEFT JOIN runs r ON a.run=r.id WHERE a.request=?",
            [request],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?))
        ).optional()?;
        if let Some((old, id, state)) = prior {
            ensure!(old == name, "request ID reused for a different job");
            return Ok(
                json!({"id":id,"state":state.as_deref().unwrap_or("unknown"),"duplicate":true}),
            );
        }
        ensure!(!self.busy(), "instance busy");
        let job = self
            .assistant
            .jobs
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("job not allowed"))?
            .clone();
        // Claim before launching. Even after a crash, an uncertain start
        // consumes its budget and the same request cannot launch again.
        let n=self.db.execute(
            "INSERT INTO assistant_starts(request,name,started)
             SELECT ?1,?2,unixepoch()
             WHERE NOT EXISTS(SELECT 1 FROM assistant_starts WHERE name=?2 AND started>unixepoch()-?3)
             AND (SELECT count(*) FROM assistant_starts WHERE started>unixepoch()-86400) < ?4",
            params![request,name,self.assistant.cooldown_seconds,self.assistant.daily_limit])?;
        ensure!(n == 1, "assistant budget exhausted");
        let result = self.execute(&job)?;
        self.db.execute(
            "UPDATE assistant_starts SET run=? WHERE request=?",
            [field(&result, "id")?, request],
        )?;
        Ok(result)
    }

    // No labels, parameters, template names, controller IDs, logs or media.
    fn overview(&self) -> Result<Value> {
        let mut q = self.db.prepare(
            "SELECT r.id,r.engine,r.state,a.run IS NOT NULL,
                    i.phase,i.decision,h.outcome,p.state
             FROM runs r LEFT JOIN assistant_starts a ON a.run=r.id
             LEFT JOIN incidents i ON i.id=r.id LEFT JOIN handoffs h ON h.id=i.id
             LEFT JOIN runs p ON p.id=i.probe ORDER BY r.rowid DESC LIMIT 10",
        )?;
        let runs = q
            .query_map([], |r| {
                let mut run = json!({
                    "id":r.get::<_,String>(0)?,
                    "engine":r.get::<_,String>(1)?,
                    "state":r.get::<_,String>(2)?,
                    "assistant":r.get::<_,bool>(3)?,
                });
                if let Some(phase) = r.get::<_, Option<String>>(4)? {
                    run["incident"] = json!({
                        "phase":phase,
                        "decision":r.get::<_,Option<String>>(5)?,
                        "outcome":r.get::<_,Option<String>>(6)?,
                        "probe_state":r.get::<_,Option<String>>(7)?
                    });
                }
                Ok(run)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"busy":self.busy(),"runs":runs,
            "jobs":self.assistant.jobs.keys().collect::<Vec<_>>(),"allow_stop":self.assistant.allow_stop,
            "allow_response":self.assistant.allow_response}))
    }
}

#[cfg(test)]
mod tests;
