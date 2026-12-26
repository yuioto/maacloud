use super::*;
use anyhow::anyhow;
use jsonc_parser::{ParseOptions, Scanner, ScannerOptions, parse_to_serde_value, tokens::Token};
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
};

const BAD_FILE: &str = "PI project file is unreadable or malformed";
const FILE_LIMIT: u64 = 8 * 1024 * 1024;
const IMPORT_LISTS: [&str; 6] = [
    "task",
    "pretask",
    "preset",
    "group",
    "setting",
    "global_option",
];

fn project_file(root: &Path, name: &str) -> Result<PathBuf> {
    let part = Path::new(name);
    ensure!(
        part.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
        "PI files must stay inside the project directory"
    );
    let path = root
        .join(part)
        .canonicalize()
        .map_err(|_| anyhow!(BAD_FILE))?;
    ensure!(path.starts_with(root) && path.is_file(), BAD_FILE);
    Ok(path)
}

fn jsonc(path: &Path, remaining: &mut u64) -> Result<Value> {
    let bytes = fs::metadata(path).map_err(|_| anyhow!(BAD_FILE))?.len();
    ensure!(
        bytes <= FILE_LIMIT && bytes <= *remaining,
        "PI file is too large"
    );
    *remaining -= bytes;
    let source = fs::read_to_string(path).map_err(|_| anyhow!(BAD_FILE))?;
    let source = source.trim_start_matches('\u{feff}');
    // Bound nesting before the recursive JSONC parser. Braces in comments or
    // strings do not count. Reject extensions other than comments/trailing commas.
    let mut scanner = Scanner::new(
        source,
        &ScannerOptions {
            allow_single_quoted_strings: false,
            allow_hexadecimal_numbers: false,
            allow_unary_plus_numbers: false,
        },
    );
    let mut depth = 0usize;
    while let Some(token) = scanner.scan().map_err(|_| anyhow!(BAD_FILE))? {
        match token {
            Token::OpenBrace | Token::OpenBracket => {
                depth += 1;
                ensure!(depth <= 64, "PI JSON nesting is too deep");
            }
            Token::CloseBrace | Token::CloseBracket => {
                depth = depth.checked_sub(1).context(BAD_FILE)?;
            }
            _ => {}
        }
    }
    let opts = ParseOptions {
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        ..Default::default()
    };
    parse_to_serde_value(source, &opts)
        .map_err(|_| anyhow!(BAD_FILE))?
        .filter(Value::is_object)
        .context(BAD_FILE)
}

struct Imports<'a> {
    root: &'a Path,
    loaded: HashSet<PathBuf>,
    stack: Vec<PathBuf>,
    remaining: u64,
}

impl Imports<'_> {
    fn import(&mut self, merged: &mut Value, name: &str) -> Result<()> {
        let path = project_file(self.root, name)?;
        ensure!(
            self.stack.len() < MAX_DEPTH && !self.stack.contains(&path),
            "PI imports exceed the nesting limit or contain a cycle"
        );
        if self.loaded.contains(&path) {
            return Ok(());
        }
        ensure!(self.loaded.len() < 512, "Too many imported PI files");
        self.loaded.insert(path.clone());
        let part = jsonc(&path, &mut self.remaining)?;
        self.stack.push(path);
        for child in list(&part, "import")? {
            self.import(merged, text(child)?)?;
        }
        self.stack.pop();
        for key in IMPORT_LISTS {
            merged[key]
                .as_array_mut()
                .context(INVALID)?
                .extend_from_slice(many(&part, key)?);
        }
        merged["option"]
            .as_object_mut()
            .context(INVALID)?
            .extend(object(&part, "option")?.clone());
        Ok(())
    }
}

fn many<'a>(part: &'a Value, key: &str) -> Result<&'a [Value]> {
    if key == "pretask" && part[key].is_object() {
        return Ok(std::slice::from_ref(&part[key]));
    }
    list(part, key)
}

impl Project {
    pub fn load(cfg: &Value) -> Result<Self> {
        let root = Path::new(text(&cfg["project"])?)
            .canonicalize()
            .map_err(|_| anyhow!(BAD_FILE))?;
        let interface = project_file(&root, "interface.json")?;
        let mut imports = Imports {
            root: &root,
            loaded: HashSet::new(),
            stack: vec![interface.clone()],
            remaining: 32 * 1024 * 1024,
        };
        let mut manifest = jsonc(&interface, &mut imports.remaining)?;
        ensure!(
            manifest["interface_version"] == 2,
            "ProjectInterface v2 is required"
        );
        for key in IMPORT_LISTS {
            if !manifest[key].is_array() {
                manifest[key] = Value::Array(many(&manifest, key)?.to_vec());
            }
        }
        if manifest.get("option").is_none() {
            manifest["option"] = json!({});
        }
        for name in list(&manifest, "import")?.to_owned() {
            imports.import(&mut manifest, text(&name)?)?;
        }
        let controller = named(list(&manifest, "controller")?, text(&cfg["controller"])?)?.clone();
        let kind = text(&controller["type"])?;
        if cfg["backend"] == "x11" {
            ensure!(
                matches!(kind, "Custom" | "WlRoots" | "Linux" | "Win32"),
                "X11 requires a desktop controller"
            );
        }
        let resources = list(&manifest, "resource")?;
        let resource = match cfg.get("resource") {
            Some(name) => named(resources, text(name)?)?,
            None => resources.first().context(INVALID)?,
        }
        .clone();
        text(&resource["name"])?;
        let project = Self {
            manifest,
            controller,
            resource,
        };
        ensure!(project.active(&project.resource)?, INVALID);
        Ok(project)
    }

    pub(super) fn describe(&self, cfg: &Value, adb: bool) -> Result<Value> {
        let pi = &self.manifest;
        let lang = cfg["language"].as_str().unwrap_or("zh_cn");
        let labels = match pi["languages"][lang].as_str().filter(|s| !s.is_empty()) {
            Some(name) => {
                let root = Path::new(text(&cfg["project"])?)
                    .canonicalize()
                    .map_err(|_| anyhow!(BAD_FILE))?;
                let mut remaining = FILE_LIMIT;
                jsonc(&project_file(&root, name)?, &mut remaining)?
            }
            None => json!({}),
        };
        let mut tasks = Vec::new();
        let mut presets = Vec::new();
        let mut options = Object::new();
        for task in list(pi, "task")? {
            if self.active(task)? {
                tasks.push(subset(task, &labels)?);
            }
        }
        for preset in list(pi, "preset")? {
            if !self.active(preset)? {
                continue;
            }
            for item in list(preset, "task")? {
                if enabled(item)? && self.active(named(list(pi, "task")?, text(&item["name"])?)?)? {
                    presets.push(subset(preset, &labels)?);
                    break;
                }
            }
        }
        for (name, option) in object(pi, "option")? {
            if self.active(option)? {
                options.insert(name.clone(), subset(option, &labels)?);
            }
        }
        let out = json!({"name": pi["name"], "controller": self.controller["name"],
            "adb": adb, "tasks": tasks, "presets": presets, "options": options});
        ensure!(out.to_string().len() < 900_000, "PI catalog is too large");
        Ok(out)
    }
}

fn subset(item: &Value, labels: &Value) -> Result<Value> {
    let label = item["label"].as_str().unwrap_or_default();
    let label = match label.strip_prefix('$') {
        Some(key) => labels[key].as_str().unwrap_or_default(),
        None => label,
    };
    let label = if label.is_empty() {
        item["name"].as_str().unwrap_or_default()
    } else {
        label
    };
    if password(item) {
        return Ok(json!({"label":label,"locked":true}));
    }
    let mut result = json!({"label":label});
    for key in [
        "name",
        "default",
        "default_case",
        "type",
        "option",
        "min_count",
        "max_count",
    ] {
        if let Some(value) = item.get(key) {
            result[key] = value.clone();
        }
    }
    for key in ["cases", "inputs", "hotkeys"] {
        if item.get(key).is_some() {
            let children = list(item, key)?
                .iter()
                .map(|child| subset(child, labels))
                .collect::<Result<_>>()?;
            result[key] = Value::Array(children);
        }
    }
    Ok(result)
}
