use super::*;
use anyhow::{anyhow, bail};
use regex::Regex;
use std::collections::HashSet;

const INVALID_INPUT: &str = "Invalid PI input field or type";

#[derive(Default)]
pub(super) struct Budget {
    visits: usize,
    bytes: usize,
}

impl Budget {
    pub(super) fn add(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.saturating_add(bytes);
        ensure!(
            self.bytes <= 16 * 1024 * 1024,
            "Expanded PI parameters are too large"
        );
        Ok(())
    }
}

fn checkbox<'a>(spec: &'a Value, value: &Value) -> Result<Vec<&'a Value>> {
    let selected = value.as_array().context(INVALID)?;
    let cases = list(spec, "cases")?;
    let limit = |key, default| match spec.get(key) {
        Some(v) => v.as_u64().context(INVALID),
        None => Ok(default),
    };
    let low = limit("min_count", 0)?;
    let high = limit("max_count", cases.len() as u64)?;
    ensure!(
        high <= cases.len() as u64 && (low..=high).contains(&(selected.len() as u64)),
        "PI checkbox selection count is outside the allowed range"
    );
    let choices = selected.iter().map(text).collect::<Result<HashSet<_>>>()?;
    ensure!(
        choices.len() == selected.len(),
        "Duplicate PI checkbox selection"
    );
    let mut result = Vec::new();
    let mut names = HashSet::new();
    for case in cases {
        let name = text(&case["name"])?;
        ensure!(names.insert(name), INVALID);
        if choices.contains(name) {
            result.push(case);
        }
    }
    ensure!(result.len() == choices.len(), INVALID);
    Ok(result)
}

fn merge(dst: &mut Object, src: &Object) {
    for (key, value) in src {
        if let (Some(Value::Object(target)), Value::Object(patch)) = (dst.get_mut(key), value) {
            merge(target, patch);
        } else {
            dst.insert(key.clone(), value.clone());
        }
    }
}

fn input_value(spec: &Value, raw: &str) -> Result<Value> {
    let invalid = || anyhow!(INVALID_INPUT);
    match spec
        .get("pipeline_type")
        .map(text)
        .transpose()?
        .unwrap_or("string")
    {
        "int" => Ok(raw.trim().parse::<i64>().map_err(|_| invalid())?.into()),
        "float" => {
            let value = raw.trim().parse::<f64>().map_err(|_| invalid())?;
            ensure!(value.is_finite(), INVALID_INPUT);
            Ok(value.into())
        }
        "bool" => Ok(raw
            .trim()
            .to_ascii_lowercase()
            .parse::<bool>()
            .map_err(|_| invalid())?
            .into()),
        "string" => Ok(raw.into()),
        _ => bail!(INVALID_INPUT),
    }
}

fn hotkey_component(name: &str) -> bool {
    let digits = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    name == "primary"
        || name.strip_prefix("modifier").is_some_and(digits)
        || name
            .strip_prefix("modifiers[")
            .and_then(|s| s.strip_suffix(']'))
            .is_some_and(digits)
}

// Preserve the legacy worker's display text for boolean inputs.
fn scalar_text(value: &Value) -> Result<String> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Bool(true) => Ok("True".into()),
        Value::Bool(false) => Ok("False".into()),
        Value::Number(_) => Ok(value.to_string()),
        _ => bail!(INVALID_INPUT),
    }
}

// A complete placeholder keeps its native JSON type. Embedded fields become text.
fn substitute(s: &str, fields: &Object, budget: &mut Budget) -> Result<Value> {
    let placeholder = s.strip_prefix('{').and_then(|t| t.strip_suffix('}'));
    if let Some(key) = placeholder
        && let Some(value) = fields.get(key)
    {
        budget.add(value.to_string().len())?;
        return Ok(value.clone());
    }
    if let Some((name, component)) = s
        .strip_prefix('{')
        .and_then(|t| t.split_once("}."))
        .or_else(|| placeholder.and_then(|t| t.rsplit_once('.')))
        && hotkey_component(component)
    {
        return fields
            .get(&format!("{name}.{component}"))
            .cloned()
            .context("missing hotkey component");
    }
    let mut out = String::new();
    for segment in s.split_inclusive('}') {
        if let Some((prefix, key)) = segment.strip_suffix('}').and_then(|s| s.rsplit_once('{'))
            && let Some(value) = fields.get(key)
        {
            out.push_str(prefix);
            let rendered = scalar_text(value)?;
            budget.add(rendered.len())?;
            out.push_str(&rendered);
        } else {
            out.push_str(segment);
        }
    }
    Ok(out.into())
}

fn interpolate(v: &mut Value, fields: &Object, budget: &mut Budget) -> Result<()> {
    match v {
        Value::String(s) if s.contains('{') => *v = substitute(s, fields, budget)?,
        Value::Array(items) => {
            for item in items {
                interpolate(item, fields, budget)?;
            }
        }
        Value::Object(items) => {
            for item in items.values_mut() {
                interpolate(item, fields, budget)?;
            }
        }
        _ => {}
    }
    Ok(())
}

struct Resolve<'a, 'b> {
    project: &'a Project,
    chosen: &'a Object,
    // Tasks merge pipeline patches with global defaults. Pretasks receive
    // only checked option values, with no global defaults or pipeline data.
    global: Option<&'a Object>,
    result: Object,
    used: HashSet<&'a str>,
    stack: Vec<&'a str>,
    budget: &'b mut Budget,
}

impl<'a> Resolve<'a, '_> {
    fn patch(&mut self, source: &Value, fields: Option<&Object>) -> Result<()> {
        if self.global.is_some()
            && let Some(patch) = source.get("pipeline_override")
        {
            self.budget.add(patch.to_string().len())?;
            let source = patch.as_object().context(INVALID)?;
            if let Some(fields) = fields {
                let mut data = source.clone();
                for value in data.values_mut() {
                    interpolate(value, fields, self.budget)?;
                }
                merge(&mut self.result, &data);
            } else {
                merge(&mut self.result, source);
            }
        }
        Ok(())
    }

    fn fields(&mut self, spec: &Value, raw: Option<&Value>, hotkey: bool) -> Result<Value> {
        let supplied = raw
            .map(|value| value.as_object().context(INVALID_INPUT))
            .transpose()?;
        let inputs = if spec.get("inputs").is_some() {
            "inputs"
        } else {
            "hotkeys"
        };
        let mut fields = Object::new();
        let mut originals = Object::new();
        for field in list(spec, inputs)? {
            let name = text(&field["name"])?;
            let value = supplied
                .and_then(|m| m.get(name))
                .or_else(|| field.get("default"))
                .cloned()
                .unwrap_or_else(|| "".into());
            let content = scalar_text(&value)?;
            self.budget.add(content.len())?;
            if let Some(pattern) = field.get("verify").filter(|v| *v != "") {
                let pattern = pattern.as_str().context(INVALID_INPUT)?;
                let verify = Regex::new(&format!(r"\A(?:{pattern})\z"))
                    .map_err(|_| anyhow!(INVALID_INPUT))?;
                ensure!(verify.is_match(&content), INVALID_INPUT);
            }
            if hotkey {
                self.project.hotkey(&mut fields, name, &content)?;
            } else {
                fields.insert(name.into(), input_value(field, &content)?);
            }
            ensure!(originals.insert(name.to_owned(), value).is_none(), INVALID);
        }
        if let Some(supplied) = supplied {
            ensure!(
                supplied.keys().all(|name| originals.contains_key(name)),
                INVALID_INPUT
            );
        }
        self.patch(spec, Some(&fields))?;
        Ok(originals.into())
    }

    fn children(&mut self, parent: &'a Value, key: &str) -> Result<()> {
        for name in list(parent, key)? {
            self.apply(text(name)?)?;
        }
        Ok(())
    }

    fn apply(&mut self, key: &'a str) -> Result<()> {
        self.budget.visits += 1;
        ensure!(
            self.budget.visits <= 16_384
                && self.stack.len() < MAX_DEPTH
                && !self.stack.contains(&key),
            "PI options exceed the count or depth limit or contain a cycle"
        );
        let spec = object(&self.project.manifest, "option")?
            .get(key)
            .context(INVALID)?;
        if !self.project.active(spec)? {
            return Ok(());
        }
        ensure!(!password(spec), PASSWORD);
        if !self.used.insert(key) && self.global.is_none() {
            return Ok(());
        }
        self.stack.push(key);
        let value = self
            .chosen
            .get(key)
            .or_else(|| self.global.and_then(|g| g.get(key)))
            .or_else(|| spec.get("default_case"));
        let kind = spec.get("type").map(text).transpose()?.unwrap_or("select");
        let resolved = match kind {
            "input" | "hotkey" => self.fields(spec, value, kind == "hotkey")?,
            "switch" | "select" | "checkbox" => {
                let cases = list(spec, "cases")?;
                let choices = if kind == "checkbox" {
                    checkbox(spec, value.unwrap_or(&json!([])))?
                } else {
                    let name = match value {
                        Some(value) => text(value)?,
                        None => text(&cases.first().context(INVALID)?["name"])?,
                    };
                    vec![named(cases, name)?]
                };
                let mut names = Vec::new();
                for case in choices {
                    self.patch(case, None)?;
                    self.children(case, "option")?;
                    names.push(case["name"].clone());
                }
                if kind == "checkbox" {
                    names.into()
                } else {
                    names.pop().context(INVALID)?
                }
            }
            _ => bail!("Unsupported PI option type"),
        };
        if self.global.is_none() {
            self.result.insert(key.into(), resolved);
        }
        self.children(spec, "option")?;
        self.stack.pop();
        Ok(())
    }

    fn finish(self, preset: bool) -> Result<Value> {
        ensure!(
            preset || self.chosen.keys().all(|k| self.used.contains(k.as_str())),
            "PI option is disabled"
        );
        Ok(self.result.into())
    }
}

impl Project {
    pub(super) fn resolve(
        &self,
        task: &Value,
        chosen: &Object,
        global: &Object,
        preset: bool,
        budget: &mut Budget,
    ) -> Result<Value> {
        let mut r = Resolve {
            project: self,
            chosen,
            global: Some(global),
            result: Object::new(),
            used: HashSet::new(),
            stack: vec![],
            budget,
        };
        r.children(&self.manifest, "global_option")?;
        r.children(&self.resource, "option")?;
        r.children(&self.controller, "option")?;
        r.patch(task, None)?;
        r.children(task, "option")?;
        r.finish(preset)
    }

    pub(super) fn collect(
        &self,
        step: &Value,
        chosen: &Object,
        budget: &mut Budget,
    ) -> Result<Value> {
        let mut r = Resolve {
            project: self,
            chosen,
            global: None,
            result: Object::new(),
            used: HashSet::new(),
            stack: vec![],
            budget,
        };
        r.children(step, "option")?;
        r.finish(false)
    }
}
