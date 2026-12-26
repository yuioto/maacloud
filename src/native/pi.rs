//! ProjectInterface v2: resolve only locally declared tasks, options and programs.
//! This module never loads a native library or starts a process.
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, sync::LazyLock};

mod keys;
mod manifest;
mod options;
#[cfg(test)]
mod tests;

type Object = Map<String, Value>;
const INVALID: &str = "Check that the PI task, options, resource and controller match";
const PASSWORD: &str = "PI password fields are not supported. Sign in locally first";
const MAX_DEPTH: usize = 32;

pub struct Project {
    pub manifest: Value,
    pub controller: Value,
    pub resource: Value,
}

fn text(value: &Value) -> Result<&str> {
    value.as_str().filter(|s| !s.is_empty()).context(INVALID)
}

fn list<'a>(item: &'a Value, key: &str) -> Result<&'a [Value]> {
    match item.get(key) {
        Some(v) => v.as_array().map(Vec::as_slice).context(INVALID),
        None => Ok(&[]),
    }
}

fn object<'a>(item: &'a Value, key: &str) -> Result<&'a Object> {
    static EMPTY: LazyLock<Object> = LazyLock::new(Object::new);
    match item.get(key) {
        Some(v) => v.as_object().context(INVALID),
        None => Ok(&EMPTY),
    }
}

fn named<'a>(items: &'a [Value], name: &str) -> Result<&'a Value> {
    items
        .iter()
        .find(|item| item["name"] == name)
        .context(INVALID)
}

fn enabled(item: &Value) -> Result<bool> {
    item.get("enabled")
        .map_or(Ok(true), |v| v.as_bool().context(INVALID))
}

fn password(item: &Value) -> bool {
    item["password"] == true
        || ["inputs", "hotkeys"].iter().any(|key| {
            item[*key]
                .as_array()
                .is_some_and(|fields| fields.iter().any(|v| v["password"] == true))
        })
}

impl Project {
    fn active(&self, item: &Value) -> Result<bool> {
        for (key, chosen) in [
            ("controller", &self.controller),
            ("resource", &self.resource),
        ] {
            if let Some(filter) = item.get(key) {
                let applies = match filter.as_array() {
                    Some(names) => names.is_empty() || names.contains(&chosen["name"]),
                    None => {
                        filter.as_str().context(INVALID)?.is_empty() || filter == &chosen["name"]
                    }
                };
                if !applies {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn preset<'a>(&'a self, job: &Value) -> Result<Option<&'a Value>> {
        if let Some(name) = job.get("preset") {
            ensure!(job.get("tasks").is_none(), INVALID);
            let preset = named(list(&self.manifest, "preset")?, text(name)?)?;
            ensure!(self.active(preset)?, INVALID);
            Ok(Some(preset))
        } else {
            Ok(None)
        }
    }

    // Include disabled steps and unused options. Templates and schedules retain the
    // original request, so secrets must be rejected even when a task would skip them.
    fn check_supplied(&self, job: &Value) -> Result<()> {
        let options = object(&self.manifest, "option")?;
        let check = |supplied: &Object| -> Result<()> {
            for key in supplied.keys() {
                if let Some(option) = options.get(key) {
                    ensure!(!password(option), PASSWORD);
                }
            }
            Ok(())
        };
        check(object(job, "global")?)?;
        for item in list(job, "tasks")? {
            check(object(item, "option")?)?;
        }
        for selected in object(job, "pretask")?.values() {
            check(selected.as_object().context(INVALID)?)?;
        }
        Ok(())
    }

    pub fn plan(&self, job: &Value) -> Result<Vec<(String, Value)>> {
        self.check_supplied(job)?;
        let preset = self.preset(job)?;
        ensure!(self.active(&self.resource)?, INVALID);
        let global = object(job, "global")?;
        let items = match preset {
            Some(p) => list(p, "task")?,
            None => list(job, "tasks")?,
        };
        let mut result = Vec::new();
        let mut budget = options::Budget::default();
        for item in items {
            if !enabled(item)? {
                continue;
            }
            let task = named(list(&self.manifest, "task")?, text(&item["name"])?)?;
            if !self.active(task)? {
                ensure!(preset.is_some(), INVALID);
                continue;
            }
            let patch = self.resolve(
                task,
                object(item, "option")?,
                global,
                preset.is_some(),
                &mut budget,
            )?;
            let entry = text(&task["entry"])?;
            budget.add(entry.len())?;
            result.push((entry.to_owned(), patch));
        }
        ensure!(!result.is_empty(), "No PI tasks available");
        Ok(result)
    }

    pub fn pretasks(&self, cfg: &Value, job: &Value) -> Result<Vec<(String, Vec<String>)>> {
        self.check_supplied(job)?;
        let mut selected = HashMap::new();
        let explicit = object(job, "pretask")?;
        if let Some(items) = self.preset(job)?.and_then(|p| p.get("pretask")) {
            for item in items.as_array().context(INVALID)? {
                if enabled(item)? {
                    let name = text(&item["name"])?;
                    ensure!(
                        selected.insert(name, object(item, "option")?).is_none(),
                        INVALID
                    );
                }
            }
        } else {
            for (name, values) in explicit {
                selected.insert(name.as_str(), values.as_object().context(INVALID)?);
            }
        }

        let mut programs = Vec::new();
        let mut budget = options::Budget::default();
        for step in list(&self.manifest, "pretask")? {
            if !self.active(step)? {
                continue;
            }
            let exec = text(&step["exec"])?;
            let name = step.get("name").map(text).transpose()?.unwrap_or(exec);
            let Some(values) = selected.remove(name) else {
                continue;
            };
            ensure!(
                list(cfg, "allow_pretasks")?.iter().any(|s| s == name),
                "Node has not authorized this PI pretask"
            );

            // Only the installed project can name an executable or supply argv.
            // User-selected fields are passed as a single, schema-checked JSON object.
            let mut args = list(step, "args")?
                .iter()
                .map(|v| v.as_str().map(str::to_owned).context(INVALID))
                .collect::<Result<Vec<_>>>()?;
            let options = self.collect(step, values, &mut budget)?;
            if !list(step, "option")?.is_empty() {
                args.push(options.to_string());
            }
            programs.push((exec.to_owned(), args));
        }
        ensure!(selected.is_empty(), "No matching PI pretask found");
        Ok(programs)
    }
}

pub fn catalog(cfg: &Value, job: Option<&Value>) -> Result<Value> {
    let project = Project::load(cfg)?;
    let adb = cfg["backend"] != "rrwl" && project.controller["type"] == "Adb";
    if let Some(job) = job {
        project.plan(job)?;
        project.pretasks(cfg, job)?;
        return Ok(json!({"adb": adb}));
    }
    project.describe(cfg, adb)
}
