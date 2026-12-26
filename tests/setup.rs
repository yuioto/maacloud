//! Configuration only. Do not launch any program belonging to the installation.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn setup(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_maacloud"));
    cmd.current_dir(dir)
        .args(["setup", "state", "node"])
        .env_remove("MAA_DATA_DIR")
        .env_remove("MAAFW_BINARY_PATH")
        .env("XDG_DATA_HOME", dir);
    cmd
}
fn file(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"placeholder").unwrap();
}
fn core() -> &'static str {
    if cfg!(windows) {
        "MaaCore.dll"
    } else {
        "libMaaCore.so"
    }
}
fn assets(dir: &Path) {
    file(&dir.join("resource/config.json"));
    file(&dir.join("resource/tasks/tasks.json"));
}

#[test]
fn preview_and_create_without_overwriting() {
    let root = tempdir().unwrap();
    let dir = root.path();
    let data = dir.join("maa");
    file(&data.join("lib").join(core()));
    assets(&data);
    let args = ["--maa", "auto", "--rrwl", "play.sock", "--window", "9"];
    let preview = setup(dir).args(args).output().unwrap();
    assert!(preview.status.success());
    assert!(!dir.join("state").exists());
    let cfg: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(
        cfg,
        json!({"maa":data.join("lib"),"maa_resource_root":data,
        "maa_backend":"rrwl","video":"rrwl","window":9,"socket":dir.join("play.sock"),"allow_control":false})
    );
    assert!(
        setup(dir)
            .args(args)
            .arg("--write")
            .output()
            .unwrap()
            .status
            .success()
    );
    let dst = dir.join("state/agent/node/local.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&dst).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(
        !setup(dir)
            .args(["--maa", "auto", "--write"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(dst).unwrap()).unwrap(),
        cfg
    );
}

#[test]
fn existing_binaries_and_project_share_an_opt_in_window() {
    let root = tempdir().unwrap();
    let dir = root.path();
    file(&dir.join("prefix/bin/maa"));
    file(&dir.join("prefix/lib").join(core()));
    assets(&dir.join("data"));
    file(&dir.join("PI/interface.json"));
    let library = if cfg!(windows) {
        "MaaFramework.dll"
    } else {
        "libMaaFramework.so"
    };
    file(&dir.join("PI/maafw").join(library));
    let args = [
        "--maa",
        "prefix/bin/maa",
        "--maa-resource",
        "data/resource",
        "--project",
        "PI/interface.json",
        "--controller",
        "Desktop",
        "--x11",
        "Demo",
    ];
    let out = setup(dir).args(args).output().unwrap();
    assert!(out.status.success());
    let cfg: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(cfg["maa_resource_root"], json!(dir.join("data")));
    assert_eq!(cfg["framework_dir"], json!(dir.join("PI/maafw")));
    assert_eq!(cfg["backend"], "x11");
    assert_eq!(cfg["maa_backend"], "x11");
    assert_eq!(cfg["x11"]["input"], false);
    assert_eq!(cfg["allow_control"], false);
    assert!(cfg.get("trust_agents").is_none());
    for bad in [
        vec!["--serial", "local"],
        vec!["--x11", "other"],
        vec!["--window", "1"],
        vec!["--unknown"],
    ] {
        assert!(
            !setup(dir)
                .args(args)
                .args(bad)
                .arg("--write")
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert!(!dir.join("state").exists());
}

#[test]
fn framework_path_is_explicit_and_does_not_run_installed_tools() {
    let root = tempdir().unwrap();
    let dir = root.path();
    file(&dir.join("PI/interface.json"));
    let name = libloading::library_filename("MaaFramework");
    file(&dir.join("PI/maafw").join(&name));
    file(&dir.join("local SDK/bin").join(&name));
    let run = |path: &str| {
        setup(dir)
            .args([
                "--project",
                "PI",
                "--controller",
                "ADB",
                "--framework",
                path,
            ])
            .output()
            .unwrap()
    };
    assert!(!run("missing").status.success());
    let output = run("local SDK");
    assert!(output.status.success());
    let cfg: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cfg["framework_dir"], json!(dir.join("local SDK/bin")));
    assert_eq!(cfg["project"], json!(dir.join("PI")));
    assert_eq!(cfg["controller"], "ADB");
    assert!(!dir.join("state").exists());
}

#[test]
fn local_launch_is_explicit_and_preview_does_not_run_or_copy_arguments() -> anyhow::Result<()> {
    let tmp = tempdir()?;
    let dir = tmp.path();
    file(&dir.join("maa/lib").join(core()));
    assets(&dir.join("maa"));
    let marker = dir.join("private-argument");
    let profile = dir.join("game.json");
    fs::write(
        &profile,
        json!({"program":"/usr/bin/touch","args":[marker]}).to_string(),
    )?;
    let run = |extra: &[&str]| {
        setup(dir)
            .args(["--maa", "auto", "--game", "game.json"])
            .args(extra)
            .output()
            .unwrap()
    };
    for invalid in [&[][..], &["--x11", "Test"], &["--serial", "dummy"]] {
        assert!(!run(invalid).status.success());
    }
    for options in [&["--x11", "Test", "--input"][..], &["--rrwl", "play.sock"]] {
        let out = run(options);
        assert!(out.status.success());
        let cfg: Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(cfg["game_profile"], json!(profile));
        assert_eq!(cfg["wait_ready_seconds"], 60);
        assert!(!cfg.to_string().contains("private-argument"));
        assert!(cfg.get("window").is_none());
    }
    let out = run(&["--rrwl", "play.sock", "--window", "23"]);
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout)?["window"], 23);
    assert!(!marker.exists());
    let launch = |path: &Path| {
        Command::new(env!("CARGO_BIN_EXE_maacloud"))
            .arg("launch")
            .arg(path)
            .env_clear()
            .output()
    };
    assert!(launch(&profile)?.status.success());
    assert!(marker.is_file());
    fs::write(&profile, json!({"program":"/usr/bin/false"}).to_string())?;
    assert_eq!(launch(&profile)?.status.code(), Some(1));
    fs::write(&profile, json!({"program":"untrusted"}).to_string())?;
    assert!(!run(&["--rrwl", "play.sock"]).status.success());
    Ok(())
}

#[test]
fn foreground_command_reports_termination_and_reaps_the_owned_process() -> anyhow::Result<()> {
    use rustix::process::{Pid, Signal, kill_process};
    use std::time::{Duration, Instant};
    let tmp = tempdir()?;
    let launch = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_maacloud"));
        cmd.current_dir(tmp.path()).env_clear().arg("launch");
        cmd
    };
    let help = launch().arg("--help").output()?;
    assert!(help.status.success() && String::from_utf8(help.stdout)?.contains("program"));
    fs::write(
        tmp.path().join("game.json"),
        json!({"program":"/usr/bin/sleep","args":["8"]}).to_string(),
    )?;
    let mut owner = launch().arg("game.json").spawn()?;
    let pid = owner.id();
    let until = Instant::now() + Duration::from_secs(4);
    let child = loop {
        let ids = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))?;
        if let Some(id) = ids.split_whitespace().next() {
            break id.parse::<u32>()?;
        }
        anyhow::ensure!(
            Instant::now() < until && owner.try_wait()?.is_none(),
            "foreground process not started"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    kill_process(Pid::from_raw(pid as i32).unwrap(), Signal::TERM)?;
    assert_eq!(owner.wait()?.code(), Some(143));
    assert!(!Path::new(&format!("/proc/{child}")).exists());
    Ok(())
}
