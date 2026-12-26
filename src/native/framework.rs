//! One dynamically loaded MaaFramework runtime per worker. The upstream
//! crate owns handles and implements both current and legacy window callbacks.
mod agents;
mod controllers;
mod window;

use super::pi::Project;
use agents::Programs;
use anyhow::{Context, Result, anyhow, ensure};
use maa_framework::{resource::Resource, tasker::Tasker, toolkit::Toolkit};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn path_text(path: &Path) -> Result<&str> {
    path.to_str().context("expected UTF-8 path")
}

fn library_dir(root: &Path, cfg: &Value) -> Result<PathBuf> {
    let name = libloading::library_filename("MaaFramework");
    // Explicit pointers win. A missing configured library must never silently
    // switch a project to a different ABI or agent protocol.
    if let Some(path) = cfg["framework_dir"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("MAAFW_BINARY_PATH")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
    {
        ensure!(
            path.join(&name).is_file(),
            "MaaFramework missing in framework_dir"
        );
        return Ok(path.canonicalize()?);
    }
    if cfg["trust_agents"] == true && root.join("maafw").join(&name).is_file() {
        return Ok(root.join("maafw").canonicalize()?);
    }
    // For a pre-upgrade node use only files from the configured venv.
    // Never invoke its interpreter, import a module, or search the host PATH.
    if let Some(prefix) = cfg["worker_python"]
        .as_str()
        .or_else(|| cfg["python"].as_str())
        .map(Path::new)
        .filter(|p| p.is_absolute())
        .and_then(Path::parent)
        .and_then(Path::parent)
        && let Ok(entries) = fs::read_dir(prefix.join("lib"))
    {
        let mut matches = entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("python"))
            .map(|e| e.path().join("site-packages/maa/bin"))
            .filter(|p| p.join(&name).is_file());
        if let Some(path) = matches.next()
            && matches.next().is_none()
        {
            return Ok(path.canonicalize()?);
        }
    }
    Err(anyhow!(
        "Use setup --framework to specify the MaaFramework shared library directory"
    ))
}

fn load(dir: &Path, agents: bool) -> Result<()> {
    let library = dir.join(libloading::library_filename("MaaFramework"));
    maa_framework::load_library(&library).map_err(|e| anyhow!("MaaFramework load: {e}"))?;
    // Upstream's dynamic shims panic on missing symbols. Check component
    // availability before creating their RAII handles.
    let lib = maa_framework::sys::loaded_library().context("MaaFramework unavailable")?;
    ensure!(
        lib.MaaVersion.is_ok()
            && lib.MaaToolkitConfigInitOption.is_ok()
            && lib.MaaResourcePostBundle.is_ok()
            && lib.MaaResourceClearSinks.is_ok()
            && lib.MaaControllerClearSinks.is_ok()
            && lib.MaaTaskerClearContextSinks.is_ok(),
        "MaaFramework or MaaToolkit missing or incompatible"
    );
    ensure!(
        !agents || (lib.MaaAgentClientCreateV2.is_ok() && lib.MaaAgentClientConnect.is_ok()),
        "MaaAgentClient missing or incompatible"
    );
    println!("MaaFramework {}", maa_framework::util::version());
    Toolkit::init_option(path_text(&env::current_dir()?)?, "{}")?;
    Ok(())
}

fn resources(root: &Path, cfg: &Value, p: &Project) -> Result<Resource> {
    let bundle = Resource::new()?;
    if cfg["cpu"] != false {
        bundle.use_cpu()?;
    }
    let paths = p.resource["path"]
        .as_array()
        .filter(|p| !p.is_empty())
        .context("missing resource paths")?;
    let attached = p
        .controller
        .get("attach_resource_path")
        .map(|v| v.as_array().context("invalid controller resource paths"))
        .transpose()?;
    for value in paths.iter().chain(attached.into_iter().flatten()) {
        // Resource paths come only from the operator's installed PI manifest.
        let path = root.join(value.as_str().context("invalid resource path")?);
        ensure!(
            bundle.post_bundle(path_text(&path)?)?.wait().succeeded(),
            "resource loading failed"
        );
    }
    Ok(bundle)
}

/// Resolve the locally authorized programs before launching a game. Never
/// load a project library or start an extension in the long-running agent.
pub(crate) fn preflight_game(cfg: &Value, job: &Value) -> Result<()> {
    let root = Path::new(cfg["project"].as_str().context("missing PI project")?).canonicalize()?;
    let project = Project::load(cfg)?;
    library_dir(&root, cfg)?;
    Programs::resolve(&root, cfg, &project, job)?;
    Ok(())
}

pub fn run(cfg: &Value, job: &Value) -> Result<()> {
    let root = Path::new(cfg["project"].as_str().context("missing PI project")?).canonicalize()?;
    let project = Project::load(cfg)?;
    let dir = library_dir(&root, cfg)?;
    let inspect = job["engine"] == "inspect";
    let agents = project
        .manifest
        .get("agent")
        .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()));
    load(&dir, !inspect && agents)?;
    let resource = resources(&root, cfg, &project)?;
    if inspect {
        println!("MaaFramework resources ready");
        return Ok(());
    }
    let plan = project.plan(job)?;
    let mut programs = Programs::resolve(&root, cfg, &project, job)?;
    let ctrl = controllers::open(cfg, &dir, project)?;
    programs.prepare()?;
    ensure!(
        ctrl.wait(ctrl.post_connection()?).succeeded(),
        "controller connection failed"
    );
    let _agents = programs.connect(&resource)?;
    // Drop in reverse order. The tasker must release all borrowed handles
    // before the extension clients, controller and resource go away.
    let tasker = Tasker::new()?;
    tasker.bind(&resource, &ctrl)?;
    ensure!(tasker.inited(), "tasker binding failed");
    for (entry, patch) in plan {
        println!("starting {entry}");
        ensure!(
            tasker.post_task_json(&entry, &patch)?.wait().succeeded(),
            "task failed: {entry}"
        );
        println!("completed {entry}");
    }
    Ok(())
}
