//! Optional control-plane companion with an incident-only signing identity.
use crate::{
    http::{Link, endpoint},
    identity::{field, valid},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs, path::Path, thread, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    endpoint: String,
    model: String,
    #[serde(default)]
    use_token: bool,
}

struct Model {
    cfg: Config,
    http: ureq::Agent,
    token: Option<String>,
}

impl Model {
    fn load(path: &Path) -> Result<Self> {
        let cfg: Config = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(
            !cfg.model.trim().is_empty() && cfg.model.len() <= 256,
            "invalid model name"
        );
        let http = endpoint(&cfg.endpoint, 15)?;
        let token = if cfg.use_token {
            Some(
                std::env::var("MAACLOUD_MODEL_TOKEN")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .context("set MAACLOUD_MODEL_TOKEN")?,
            )
        } else {
            None
        };
        Ok(Self { cfg, http, token })
    }

    fn choose(&self, context: &Value) -> Result<String> {
        let prompt = "Choose exactly one allowed response to an automation incident. Reply with one word from choices. pause suspends future occurrences of the failing schedule. probe checks device readiness once without changing the schedule. review flags the incident for the owner. Prefer pause for a recurring failure, probe for a device failure, otherwise review.";
        let body = json!({"model":self.cfg.model,"stream":false,"messages":[
            {"role":"system","content":prompt},
            {"role":"user","content":context.to_string()}]});
        let mut request = self
            .http
            .post(&self.cfg.endpoint)
            .header("Content-Type", "application/json");
        if let Some(token) = &self.token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let mut answer = request.send(serde_json::to_vec(&body)?)?;
        ensure!(answer.status() == 200, "model rejected request");
        let data = answer.body_mut().with_config().limit(65536).read_to_vec()?;
        let result: Value = serde_json::from_slice(&data)?;
        let word = field(&result["choices"][0]["message"], "content")?.trim();
        ensure!(
            context["choices"]
                .as_array()
                .is_some_and(|list| list.iter().any(|a| a == word)),
            "invalid selection"
        );
        Ok(word.to_owned())
    }
}

// Explicitly reconstruct the input from enums. Never forward ticket IDs,
// labels, node names, configuration, images or diagnostic logs to a model.
fn context(event: &Value) -> Result<Value> {
    let engine = field(event, "engine")?;
    let kind = field(event, "kind")?;
    let phase = field(event, "phase")?;
    ensure!(crate::native::progress::valid_phase(phase), "unknown phase");
    ensure!(
        matches!(engine, "maa" | "maafw" | "inspect" | "schedule" | "mock")
            && matches!(
                kind,
                "stalled"
                    | "failed"
                    | "start_failed"
                    | "timed_out"
                    | "unknown"
                    | "missed"
                    | "interrupted"
            ),
        "unknown incident"
    );
    let choices = event["choices"].as_array().context("missing choices")?;
    ensure!(
        (1..=3).contains(&choices.len())
            && choices[0] == "review"
            && choices
                .iter()
                .all(|v| matches!(v.as_str(), Some("pause" | "probe" | "review"))),
        "invalid choices"
    );
    Ok(json!({"engine":engine,"kind":kind,"phase":phase,"choices":choices}))
}

fn cycle(link: &Link, model: Option<&Model>) -> Result<()> {
    if link.post("attention", &[])? != b"1" {
        return Ok(());
    }
    let packet = link.call(&json!({"action":"incident"}))?;
    ensure!(packet["ok"] == true, "incident request rejected");
    let event = &packet["data"];
    if event.is_null() {
        return Ok(());
    }
    let id = field(event, "id")?;
    ensure!(valid(id), "invalid incident ID");
    let summary = context(event)?;
    let choices = summary["choices"].as_array().unwrap();
    let default = if choices.iter().any(|c| c == "pause") {
        "pause"
    } else {
        "review"
    };
    let decision = match model {
        Some(model) if choices.len() > 1 => model.choose(&summary).unwrap_or_else(|_| {
            eprintln!("Model unavailable or invalid decision. Applying local rules.");
            default.to_owned()
        }),
        _ => default.to_owned(),
    };
    let response = link.call(&json!({"action":"respond","id":id,"decision":decision}))?;
    ensure!(
        response["ok"] == true,
        "decision rejected or incident changed"
    );
    eprintln!("Incident response recorded: {decision}");
    Ok(())
}

pub fn run(url: &str, profile: &Path, config: Option<&Path>, once: bool) -> Result<()> {
    let link = Link::new(url, profile, "responder")?;
    let model = config.map(Model::load).transpose()?;
    if once {
        return cycle(&link, model.as_ref());
    }
    eprintln!("Responder ready");
    loop {
        if cycle(&link, model.as_ref()).is_err() {
            eprintln!("Incident check failed. Checking again after the next interval.");
        }
        thread::sleep(Duration::from_secs(10));
    }
}
