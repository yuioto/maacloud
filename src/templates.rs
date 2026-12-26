//! Recipes live with the selected node. Reading one never starts a task.
use crate::{
    identity::field,
    runner::{Runner, job_label},
};
use anyhow::{Result, ensure};
use rusqlite::params;
use serde_json::{Value, json};

impl Runner {
    pub(crate) fn templates(&self) -> Result<Value> {
        let mut st = self
            .db
            .prepare("SELECT name,label FROM templates ORDER BY name")?;
        let rows = st
            .query_map([], |row| {
                Ok(json!({
                    "name":row.get::<_,String>(0)?,
                    "label":row.get::<_,String>(1)?
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Value::Array(rows))
    }

    pub(crate) fn template(&self, req: &Value) -> Result<Value> {
        let action = field(req, "action")?;
        if action == "templates" {
            return self.templates();
        }
        let name = field(req, "name")?.trim();
        ensure!(
            (1..=48).contains(&name.chars().count()) && !name.chars().any(char::is_control),
            "Template names must contain 1 to 48 visible characters"
        );
        match action {
            "template_save" => {
                let job = &req["job"];
                // A user can prepare a recipe before the local device is bound.
                self.validate_job(job, false)?;
                let data = job.to_string();
                ensure!(data.len() < 900_000, "Template is too large");
                let n: i64 = self.db.query_one(
                    "SELECT count(*) FROM templates WHERE name<>?",
                    [name],
                    |r| r.get(0),
                )?;
                ensure!(n < 64, "Each node can store up to 64 templates");
                let changed = self.db.execute(
                    "INSERT INTO templates(name,job,label) VALUES(?1,?2,?3)
                    ON CONFLICT(name) DO UPDATE SET job=excluded.job,label=excluded.label WHERE ?4",
                    params![name, data, job_label(job), req["replace"] == true],
                )?;
                ensure!(
                    changed == 1,
                    "A template with this name already exists. Refresh and confirm whether to overwrite it"
                );
                Ok(json!({"name":name}))
            }
            "template_get" => {
                let data: String =
                    self.db
                        .query_one("SELECT job FROM templates WHERE name=?", [name], |r| {
                            r.get(0)
                        })?;
                Ok(serde_json::from_str(&data)?)
            }
            "template_delete" => {
                let n = self
                    .db
                    .execute("DELETE FROM templates WHERE name=?", [name])?;
                Ok(json!({"removed":n==1}))
            }
            _ => anyhow::bail!("unknown template action"),
        }
    }
}
