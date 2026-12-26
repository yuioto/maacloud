//! Resolve only paths selected by the local operator. No installer or subprocesses.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
};

fn directory(hint: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(hint)?;
    if path.is_dir() {
        return Ok(path);
    }
    ensure!(path.is_file(), "No file found at {}", hint.display());
    Ok(path
        .parent()
        .context("Missing installation directory")?
        .to_owned())
}

fn data_dir() -> Result<PathBuf> {
    if let Some(data) = env::var_os("MAA_DATA_DIR").filter(|s| !s.is_empty()) {
        return Ok(data.into());
    }
    let base = env::var_os("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .context("Specify the MAA installation directory")?;
    Ok(base.join("maa"))
}

fn resources(dir: &Path) -> bool {
    let data = dir.join("resource");
    data.join("config.json").is_file()
        && (data.join("tasks/tasks.json").is_file() || data.join("tasks.json").is_file())
}

pub(super) fn classic(cfg: &mut Value, hint: &str, data: Option<&str>) -> Result<()> {
    let path = if hint == "auto" {
        data_dir()?
    } else {
        PathBuf::from(hint)
    };
    let dir = directory(&path)?;
    let prefix = match dir.file_name().and_then(|s| s.to_str()) {
        Some("bin" | "lib" | "lib64") => dir.parent().unwrap_or(&dir),
        _ => &dir,
    };
    let name = if cfg!(windows) {
        "MaaCore.dll"
    } else {
        "libMaaCore.so"
    };
    let lib = [dir.clone(), prefix.join("lib"), prefix.join("lib64")]
        .into_iter()
        .find(|p| p.join(name).is_file())
        .with_context(|| {
            format!(
                "Directory {} does not contain {name}. Specify the library file or installation directory",
                path.display()
            )
        })?;
    let root = if let Some(data) = data {
        let dir = directory(Path::new(data))?;
        if resources(&dir) {
            dir
        } else if dir.ends_with("resource") && dir.parent().is_some_and(resources) {
            dir.parent().unwrap().to_owned()
        } else {
            bail!("Could not find a complete MAA resource set. Check --maa-resource")
        }
    } else {
        [
            lib.clone(),
            dir.clone(),
            prefix.to_owned(),
            prefix.join("share/maa"),
        ]
        .into_iter()
        .find(|p| resources(p))
        .context("Missing resource directory. Specify it with --maa-resource")?
    };
    cfg["maa"] = json!(lib);
    if root != lib {
        cfg["maa_resource_root"] = json!(root);
    }
    Ok(())
}

fn framework(dir: &Path) -> Result<PathBuf> {
    let name = libloading::library_filename("MaaFramework");
    [
        dir.to_owned(),
        dir.join("maafw"),
        dir.join("bin"),
        dir.join("lib"),
    ]
    .into_iter()
    .find(|dir| dir.join(&name).is_file())
    .context("Use --framework to specify an existing MaaFramework shared library directory")
}

pub(super) fn project(
    cfg: &mut Value,
    hint: &str,
    controller: &str,
    library: Option<&str>,
) -> Result<()> {
    let path = directory(Path::new(hint))?;
    ensure!(
        path.join("interface.json").is_file(),
        "PI v2 directory is missing interface.json"
    );
    cfg["project"] = json!(path);
    cfg["controller"] = controller.into();
    if let Some(explicit) = library {
        cfg["framework_dir"] = json!(framework(&directory(Path::new(explicit))?)?);
    } else if let Ok(bundled) = framework(&path) {
        cfg["framework_dir"] = json!(bundled);
    } else if let Some(binary) = env::var_os("MAAFW_BINARY_PATH").filter(|s| !s.is_empty()) {
        cfg["framework_dir"] = json!(framework(&directory(Path::new(&binary))?)?);
    } else {
        eprintln!(
            "No bundled engine found. You can browse the catalog. Set framework_dir before running PI tasks."
        );
    }
    Ok(())
}
