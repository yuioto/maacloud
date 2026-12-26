//! The agent accepts schedules only through the signed command path.
use crate::{
    identity::{encode, field, now, private, random},
    runner::{Runner, job_label},
};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

pub(crate) fn next_due(db: &rusqlite::Connection) -> Result<Option<u64>> {
    let due: Option<i64> = db.query_one(
        "SELECT min(next) FROM schedules WHERE remaining>0 AND paused=0",
        [],
        |r| r.get(0),
    )?;
    Ok(due.map(u64::try_from).transpose()?)
}

impl Runner {
    pub(crate) fn schedule(&self, req: &Value) -> Result<Value> {
        let db = &self.db;
        match field(req, "action")? {
            "schedule" => {
                let job = &req["job"];
                self.validate_job(job, true)?;
                let first = req["first"].as_i64().unwrap_or(0);
                let seconds = |key: &str, default: i64| match req.get(key) {
                    Some(v) => v.as_i64().ok_or_else(|| anyhow::anyhow!("invalid {key}")),
                    None => Ok(default),
                };
                let every = seconds("every", 0)?;
                let count = seconds("count", 1)?;
                let grace = seconds("grace", 60)?;
                let now = now()? as i64;
                ensure!(
                    (1..=365).contains(&count)
                        && (0..=86400).contains(&grace)
                        && (now..=now + 366 * 86400).contains(&first)
                        && (0..=366 * 86400).contains(&every)
                        && (count == 1 || every >= 60)
                        && first + every * (count - 1) <= now + 366 * 86400,
                    "invalid schedule: max one year, minimum interval 60s"
                );
                let active: i64 = db.query_one(
                    "SELECT count(*) FROM schedules WHERE remaining>0",
                    [],
                    |r| r.get(0),
                )?;
                ensure!(
                    active < 100,
                    "The limit of 100 unfinished schedules has been reached. Remove unused schedules first"
                );
                let id = encode(random::<16>()?);
                db.execute(
                    "INSERT INTO schedules(id,next,every,remaining,job,label,grace) VALUES(?,?,?,?,?,?,?)",
                    params![id, first, every, count, job.to_string(), job_label(job),grace],
                )?;
                Ok(json!({"id":id}))
            }
            "skip" => {
                let id = field(req, "id")?;
                let next = req["next"]
                    .as_i64()
                    .ok_or_else(|| anyhow::anyhow!("missing next"))?;
                // Bind the signed request to exactly the occurrence shown to
                // the user. A late or repeated click cannot skip another one.
                let n = db.execute(
                    "UPDATE schedules SET remaining=remaining-1,next=next+every
                     WHERE id=?1 AND next=?2 AND remaining>0 AND paused=0",
                    params![id, next],
                )?;
                ensure!(n == 1, "This schedule has changed. Refresh and try again");
                Ok(json!({"skipped":next}))
            }
            "pause" | "resume" => {
                let id = field(req, "id")?;
                let paused = req["action"] == "pause";
                let (next, every, remaining, was_paused): (i64, i64, i64, bool) = db.query_row(
                    "SELECT next,every,remaining,paused FROM schedules WHERE id=? AND remaining>0",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?;
                let time = now()? as i64;
                // Never replay the slots intentionally suspended by the operator.
                let skip = if was_paused && !paused && next <= time {
                    elapsed_slots(next, every, time).min(remaining)
                } else {
                    0
                };
                db.execute("UPDATE schedules SET paused=?1,remaining=remaining-?2,next=next+every*?2 WHERE id=?3",
                    params![paused,skip,id])?;
                Ok(json!({"paused":paused,"skipped":skip}))
            }
            "unschedule" => {
                db.execute("DELETE FROM schedules WHERE id=?", [field(req, "id")?])?;
                Ok(json!({"removed":true}))
            }
            _ => {
                let mut q = db.prepare(
                    "SELECT id,next,every,remaining,last,label,paused,grace FROM schedules
                     ORDER BY remaining>0 DESC, CASE WHEN remaining>0 THEN next ELSE -next END
                     LIMIT max(100,(SELECT count(*) FROM schedules WHERE remaining>0))",
                )?;
                let rows = q
                    .query_map([], |r| {
                        Ok(json!({
                            "id":r.get::<_,String>(0)?,
                            "next":r.get::<_,i64>(1)?,
                            "every":r.get::<_,i64>(2)?,
                            "remaining":r.get::<_,i64>(3)?,
                            "last":r.get::<_,Option<String>>(4)?,
                            "label":r.get::<_,Option<String>>(5)?,
                            "paused":r.get::<_,bool>(6)?,
                            "grace":r.get::<_,i64>(7)?
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(json!(rows))
            }
        }
    }
    pub fn due(&mut self) -> Result<()> {
        self.due_at(now()? as i64)
    }
    fn due_at(&mut self, time: i64) -> Result<()> {
        self.tick()?;
        if self.busy() {
            return Ok(());
        }
        let row = self
            .db
            .query_row(
                "SELECT id,job,next,every,remaining,grace FROM schedules
                 WHERE remaining>0 AND paused=0 AND next<=? ORDER BY next LIMIT 1",
                [time],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                },
            )
            .optional()?;
        if let Some((id, data, next, every, remaining, grace)) = row {
            let slots = elapsed_slots(next, every, time).min(remaining);
            let latest = next + (slots - 1) * every;
            self.db.execute(
                "UPDATE schedules SET remaining=max(0,remaining-?1),
                 next=next+every*?1,last='claimed' WHERE id=?2",
                params![slots, id],
            )?;
            let outcome = if time - latest > grace {
                "missed".into()
            } else {
                // The slot is already claimed. Never retry if diagnostics fail.
                self.dispatch(&data).unwrap_or_else(|_| "failed".into())
            };
            self.db
                .execute("UPDATE schedules SET last=? WHERE id=?", [outcome, id])?;
        }
        Ok(())
    }

    fn dispatch(&mut self, data: &str) -> Result<String> {
        let job: Value = serde_json::from_str(data)?;
        ensure!(job["action"] == "start", "invalid stored job");
        let engine = field(&job, "engine")?;
        let error = match self.execute(&job) {
            Ok(reply) => return Ok(field(&reply, "id")?.to_owned()),
            Err(error) => error,
        };
        // Unlike a direct caller, an offline schedule has no one waiting
        // for the rejection. Keep only the same public, bounded error text.
        let id = encode(random::<16>()?);
        let cause: String = error
            .to_string()
            .chars()
            .filter(|c| !c.is_control())
            .take(512)
            .collect();
        private(
            &self.dir.join(format!("{id}.log")),
            format!("Scheduled run failed to start. {cause}\n").as_bytes(),
        )?;
        self.db.execute(
            "INSERT INTO runs(id,engine,state,started,ended,label)
             VALUES(?,?,'failed',unixepoch(),unixepoch(),?)",
            params![id, engine, job_label(&job)],
        )?;
        Ok(id)
    }
}

fn elapsed_slots(next: i64, every: i64, time: i64) -> i64 {
    if every == 0 {
        1
    } else {
        1 + (time - next) / every
    }
}

#[cfg(test)]
mod tests;
