//! Delegates have a separate, closed command vocabulary.
use super::Runner;
use crate::identity::field;
use anyhow::{Result, bail};
use serde_json::{Value, json};

impl Runner {
    pub(crate) fn delegated(&mut self, role: &str, req: &Value) -> Result<Value> {
        self.tick()?;
        match (role, field(req, "action")?) {
            ("assistant", "overview") => self.overview(),
            _ => bail!("unsupported delegate action"),
        }
    }

    // No labels, parameters, template names, controller IDs, logs or media.
    fn overview(&self) -> Result<Value> {
        let mut q = self
            .db
            .prepare("SELECT id,engine,state FROM runs ORDER BY rowid DESC LIMIT 10")?;
        let runs = q
            .query_map([], |r| {
                Ok(json!({
                    "id":r.get::<_,String>(0)?,
                    "engine":r.get::<_,String>(1)?,
                    "state":r.get::<_,String>(2)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"busy":self.busy(),"runs":runs}))
    }
}
