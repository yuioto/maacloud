//! Production workers launched with no interpreter, shell or engine on PATH.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
};

fn probe(cfg: Value, target: &str) -> Result<(bool, String)> {
    let root = tempfile::tempdir()?;
    let empty = root.path().join("empty");
    fs::create_dir(&empty)?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_maacloud"))
        .args(["__worker", &std::process::id().to_string()])
        .current_dir(root.path())
        .env("PATH", &empty)
        .env("HOME", root.path())
        .env_remove("MAAFW_BINARY_PATH")
        .env_remove("PYTHONPATH")
        .env_remove("VIRTUAL_ENV")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let message = json!({"id":"test","local":cfg,"job":{"action":"start","engine":"inspect","target":target}});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&message)?)?;
    let output = child.wait_with_output()?;
    let log = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    Ok((output.status.success(), log))
}

#[test]
fn missing_configured_library_does_not_fall_back() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture");
    let cfg = json!({"project":project,"controller":"Desktop","framework_dir":root.path().join("missing")});
    let (ok, log) = probe(cfg, "maafw")?;
    ensure!(!ok && log.contains("framework_dir"), "{log}");
    Ok(())
}

#[test]
#[ignore = "set MAA_ROOT and MAAEND_ROOT to trusted local installations"]
fn inspect_installed_engines_without_path() -> Result<()> {
    let project = fs::canonicalize(env::var("MAAEND_ROOT")?)?;
    let cfg = json!({
        "maa":fs::canonicalize(env::var("MAA_ROOT")?)?,
        "project":project, "controller":"ADB","framework_dir":project.join("maafw"),
        "worker_python":"/not-an-interpreter","python":"/not-an-interpreter"
    });
    for target in ["maa", "maafw"] {
        let (ok, log) = probe(cfg.clone(), target)?;
        ensure!(ok && log.contains("resources ready"), "{log}");
    }
    Ok(())
}
