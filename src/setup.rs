//! Offline configuration for an existing installation. Preview by default.
mod paths;

use anyhow::{Context, Result, bail, ensure};
use maacloud::identity::{private, valid};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path};

pub const USAGE: &str = "maacloud setup ROOT NODE [--maa DIR|auto] [--maa-resource DIR]
    [--project DIR --controller NAME [--framework DIR]]
    [--rrwl SOCKET [--window ID] | --x11 TITLE [--input] | --serial SERIAL [--adb FILE]]
    [--game PROFILE.json] [--write]";

pub fn run(root: &Path, node: &str, args: &[&str]) -> Result<()> {
    ensure!(valid(node), "invalid node name");
    let mut opts = BTreeMap::new();
    let mut it = args.iter().copied();
    while let Some(flag) = it.next() {
        let val = match flag {
            "--write" | "--input" => "true",
            "--maa" | "--maa-resource" | "--project" | "--controller" | "--framework" | "--x11"
            | "--rrwl" | "--window" | "--serial" | "--adb" | "--game" => it
                .next()
                .filter(|s| !s.starts_with("--") && !s.trim().is_empty())
                .with_context(|| format!("Missing argument for {flag}"))?,
            _ => bail!("Unknown option {flag}\n{USAGE}"),
        };
        ensure!(opts.insert(flag, val).is_none(), "Duplicate option {flag}");
    }
    let has = |flag: &str| opts.contains_key(flag);
    ensure!(
        has("--maa") || has("--project"),
        "Specify --maa or --project\n{USAGE}"
    );
    for (child, parent) in [
        ("--maa-resource", "--maa"),
        ("--controller", "--project"),
        ("--framework", "--project"),
        ("--project", "--controller"),
        ("--input", "--x11"),
        ("--window", "--rrwl"),
        ("--adb", "--serial"),
    ] {
        ensure!(!has(child) || has(parent), "{child} requires {parent}");
    }
    ensure!(
        ["--rrwl", "--x11", "--serial"]
            .iter()
            .filter(|k| has(k))
            .count()
            <= 1,
        "Select only one display or device per instance"
    );
    let mut cfg = json!({"allow_control":false});
    if let Some(hint) = opts.get("--maa") {
        paths::classic(&mut cfg, hint, opts.get("--maa-resource").copied())?;
    }
    if let Some(hint) = opts.get("--project") {
        paths::project(
            &mut cfg,
            hint,
            opts["--controller"],
            opts.get("--framework").copied(),
        )?;
    }
    if let Some(hint) = opts.get("--adb") {
        let path = std::path::absolute(hint)?;
        ensure!(path.is_file(), "--adb requires a local executable file");
        cfg["adb"] = json!(path);
    }
    if let Some(title) = opts.get("--x11") {
        cfg["x11"] = json!({"title":title,"input":has("--input")});
        cfg["video"] = "x11".into();
    } else if let Some(socket) = opts.get("--rrwl") {
        let id = opts.get("--window").unwrap_or(&"1").parse::<u64>()?;
        ensure!(id > 0, "Window ID must be greater than 0");
        if has("--window") || !has("--game") {
            cfg["window"] = id.into();
        }
        cfg["socket"] = json!(std::path::absolute(socket)?);
        cfg["video"] = "rrwl".into();
    } else if let Some(serial) = opts.get("--serial") {
        cfg["serial"] = json!(serial);
        cfg["video"] = "adb".into();
    }
    if has("--x11") || has("--rrwl") {
        if has("--maa") {
            cfg["maa_backend"] = cfg["video"].clone();
        }
        if has("--project") {
            cfg["backend"] = cfg["video"].clone();
        }
    }
    if let Some(path) = opts.get("--game") {
        ensure!(
            has("--rrwl") || has("--input"),
            "--game requires --rrwl or both --x11 and --input"
        );
        let path = std::path::absolute(path)?;
        game_launcher::Profile::read(&path)?;
        cfg["game_profile"] = json!(path);
        cfg["wait_ready_seconds"] = 60.into();
    }
    let content = serde_json::to_string_pretty(&cfg)?;
    if has("--write") {
        let dir = root.join("agent").join(node);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&dir)?;
        let file = dir.join("local.json");
        private(&file, content.as_bytes()).with_context(|| {
            format!(
                "Could not write {}. Existing files are never overwritten",
                file.display()
            )
        })?;
        eprintln!("Created {}", file.display());
    } else {
        println!("{content}");
        eprintln!("Preview only. Add --write to create a new local.json");
    }
    Ok(())
}
