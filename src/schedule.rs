//! The agent accepts schedules only through the signed command path.
use crate::{
    identity::{encode, field, now, random},
    runner::{Runner, job_label},
};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

impl Runner {
    pub(crate) fn schedule(&self, req: &Value) -> Result<Value> {
        let db = &self.db;
        match field(req, "action")? {
            "schedule" => {
                let job = &req["job"];
                self.validate_job(job)?;
                let first = req["first"].as_i64().unwrap_or(0);
                let every = req["every"].as_i64().unwrap_or(0);
                let count = req["count"].as_i64().unwrap_or(1);
                let now = now()? as i64;
                ensure!(
                    (1..=365).contains(&count)
                        && (now..=now + 366 * 86400).contains(&first)
                        && (0..=366 * 86400).contains(&every)
                        && (count == 1 || every >= 60)
                        && first + every * (count - 1) <= now + 366 * 86400,
                    "invalid schedule: max one year, minimum interval 60s"
                );
                let id = encode(random::<16>()?);
                db.execute(
                    "INSERT INTO schedules(id,next,every,remaining,job,label) VALUES(?,?,?,?,?,?)",
                    params![id, first, every, count, job.to_string(), job_label(job)],
                )?;
                Ok(json!({"id":id}))
            }
            "unschedule" => {
                db.execute("DELETE FROM schedules WHERE id=?", [field(req, "id")?])?;
                Ok(json!({"removed":true}))
            }
            _ => {
                let mut q = db.prepare(
                    "SELECT id,next,every,remaining,last,label FROM schedules
                     ORDER BY remaining>0 DESC, CASE WHEN remaining>0 THEN next ELSE -next END LIMIT 100",
                )?;
                let rows = q
                    .query_map([], |r| {
                        Ok(json!({
                            "id":r.get::<_,String>(0)?,
                            "next":r.get::<_,i64>(1)?,
                            "every":r.get::<_,i64>(2)?,
                            "remaining":r.get::<_,i64>(3)?,
                            "last":r.get::<_,Option<String>>(4)?,
                            "label":r.get::<_,Option<String>>(5)?
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(json!(rows))
            }
        }
    }
    pub fn due(&mut self) -> Result<()> {
        self.tick()?;
        if self.busy() {
            return Ok(());
        }
        let time = now()? as i64;
        let row = self
            .db
            .query_row(
                "SELECT id,job,next,every FROM schedules
             WHERE remaining>0 AND next<=? ORDER BY next LIMIT 1",
                [time],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?;
        if let Some((id, data, next, every)) = row {
            let slots = if every == 0 {
                1
            } else {
                1 + (time - next) / every
            };
            self.db.execute(
                "UPDATE schedules SET remaining=max(0,remaining-?1),
                 next=next+every*?1,last='claimed' WHERE id=?2",
                params![slots, id],
            )?;
            let outcome = if slots > 1 || time - next > 60 {
                "missed".into()
            } else {
                match self.execute(&serde_json::from_str(&data)?) {
                    Ok(v) => field(&v, "id")?.to_string(),
                    Err(_) => "failed".into(),
                }
            };
            self.db
                .execute("UPDATE schedules SET last=? WHERE id=?", [outcome, id])?;
        }
        Ok(())
    }
}
