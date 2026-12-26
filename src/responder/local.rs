//! Optional worker-side inference. A relay outage must not interrupt it.
use super::{Model, Plan};
use crate::runner::Runner;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    path::Path,
    sync::Arc,
    thread::{self, JoinHandle},
};

pub(crate) struct Local {
    model: Arc<Model>,
    pending: Option<JoinHandle<Value>>,
}

impl Local {
    pub fn take(dir: &Path, cfg: &mut Value) -> Result<Option<Self>> {
        let Some(path) = cfg.as_object_mut().and_then(|o| o.remove("local_model")) else {
            return Ok(None);
        };
        let path = path.as_str().context("local_model must be a file name")?;
        let model = Model::load(&dir.join(path))?;
        let uri: ureq::http::Uri = model.cfg.endpoint.parse()?;
        ensure!(
            matches!(uri.host(), Some("127.0.0.1" | "[::1]")),
            "local_model requires a loopback IP"
        );
        Ok(Some(Self {
            model: Arc::new(model),
            pending: None,
        }))
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    // Inference never blocks the agent's command, schedule or timeout loop.
    // Reauthorize on the agent thread immediately before applying a choice.
    pub fn tick(&mut self, r: &mut Runner) -> Result<()> {
        if let Some(handle) = &self.pending {
            if handle.is_finished() {
                let request = self
                    .pending
                    .take()
                    .unwrap()
                    .join()
                    .map_err(|_| anyhow::anyhow!("model thread failed"))?;
                if r.delegated("local", &request).is_err() {
                    // No retry of a stale or uncertain gesture.
                    let _ = r.respond(
                        "local",
                        request["id"].as_str().unwrap_or_default(),
                        "review",
                    );
                }
            }
        } else if r.needs_response()? {
            let event = r.incident("local")?;
            let plan = Plan::prepare(&event, Some(&self.model), |req| r.delegated("local", &req))?;
            let model = Arc::clone(&self.model);
            self.pending = Some(thread::Builder::new().spawn(move || plan.choose(Some(&model)))?);
        }
        Ok(())
    }
}
