//! Optional native-engine integration on a private rrwl seat.
use super::service::{Process, exe, until};
use anyhow::{Context, Result, bail, ensure};
use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, Permissions},
    io::{Read, Seek, Write},
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixStream,
        process::{CommandExt, ExitStatusExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

fn isolated(program: impl AsRef<std::ffi::OsStr>, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .env("HOME", dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_CACHE_HOME", dir)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("RRWL_SOCKET")
        .env_remove("RRWL_9P_SOCKET")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY");
    cmd
}

pub(crate) fn worker(
    dir: &Path,
    cfg: &Value,
    mut job: Value,
    expected_error: Option<&str>,
) -> Result<String> {
    job["action"] = "start".into();
    let message = json!({"local": cfg, "job": job, "id":"test"});
    let mut log = tempfile::tempfile_in(dir)?;
    let mut child = Process::start(
        isolated(exe(), dir)
            .args(["__worker", &std::process::id().to_string()])
            .env("MAACLOUD_PC_TMP", dir)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(log.try_clone()?),
    )?;
    child
        .0
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&message)?)?;
    let status = child.wait(60).inspect_err(|_| {
        // The worker can have its own project extensions or ADB subprocesses.
        let _ = kill_process_group(Pid::from_child(&child.0), Signal::KILL);
    })?;
    if !status.success() {
        let line = child.line("Error:").unwrap_or_default();
        ensure!(
            expected_error.is_some_and(|text| line.contains(text)),
            "engine exited {status}: {line}"
        );
        return Ok(line);
    }
    ensure!(
        expected_error.is_none(),
        "engine accepted a guarded operation"
    );
    log.rewind()?;
    let mut output = Vec::new();
    log.read_to_end(&mut output)?;
    Ok(String::from_utf8_lossy(&output).into_owned())
}

fn hold_input() -> Result<()> {
    let send = |request: Value| -> Result<UnixStream> {
        let mut conn = UnixStream::connect("rrwl-check/control.sock")?;
        conn.set_read_timeout(Some(Duration::from_secs(4)))?;
        serde_json::to_writer(&mut conn, &request)?;
        conn.write_all(b"\n")?;
        let mut header = [0; 5];
        conn.read_exact(&mut header)?;
        ensure!(header == [0; 5], "rrwl rejected input lease or event");
        Ok(conn)
    };
    let _lease = send(json!({"op":"guard","window":1}))?;
    for data in ["motion 15 15", "button 272 down", "key 42 down"] {
        send(json!({"op":"write","path":"/windows/1/input","data":data}))?;
    }
    eprintln!("input held");
    thread::sleep(Duration::from_secs(140));
    bail!("test did not terminate the lease holder")
}

fn click() -> Value {
    json!({"engine":"maafw","tasks":[{"name":"Click"}]})
}

fn interrupted_input(dir: &Path, cfg: &Value) -> Result<()> {
    // Crash a different process with both the mouse and Shift held. A probe
    // may still view the window, but a second input controller must fail.
    let mut holder = Process::start(
        Command::new(env::current_exe()?)
            .args([
                "--exact",
                thread::current().name().unwrap(),
                "--ignored",
                "--nocapture",
            ])
            .current_dir(dir)
            .env_clear()
            .env("MAACLOUD_TEST_HOLD_INPUT", dir)
            .stdout(Stdio::null()),
    )?;
    holder.line("input held")?;
    worker(dir, cfg, json!({"engine":"inspect","target":"rrwl"}), None)?;
    worker(dir, cfg, click(), Some("window input is busy"))?;
    holder.0.kill()?;
    ensure!(
        holder.wait(4)?.signal() == Some(Signal::KILL.as_raw()),
        "input holder did not crash"
    );
    worker(dir, cfg, click(), None)?;
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else {
            ensure!(kind.is_file(), "unexpected project file type");
            fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

fn maaend(dir: &Path, mut cfg: Value, fixture: &Path) -> Result<()> {
    // Real bundled agent processes, but a private project and just one test click.
    let src = Path::new(&env::var_os("MAAEND_ROOT").context("set MAAEND_ROOT")?).canonicalize()?;
    let project = dir.join("probe");
    fs::create_dir(&project)?;
    for name in ["agent", "data"] {
        copy_tree(&src.join(name), &project.join(name))?;
    }
    for name in ["resource", "resource_wlroots", "maafw", "locales"] {
        symlink(src.join(name), project.join(name))?;
    }
    let mut pi: Value = serde_json::from_slice(&fs::read(src.join("interface.json"))?)?;
    pi["import"] = json!([]);
    pi["task"] = json!([{"name":"Click","entry":"Inspect"}]);
    pi["resource"][0]["path"]
        .as_array_mut()
        .context("invalid resource paths")?
        .push(json!(fixture.join("resource")));
    fs::write(project.join("interface.json"), serde_json::to_vec(&pi)?)?;
    cfg["project"] = json!(project);
    cfg["controller"] = "Wlroots".into();
    cfg["framework_dir"] = json!(src.join("maafw"));
    cfg["trust_agents"] = true.into();
    let log = worker(dir, &cfg, click(), None)?;
    ensure!(
        log.contains("completed Inspect"),
        "MaaEnd test task did not finish"
    );
    Ok(())
}

fn windows(dir: &Path) -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let rrwl = env::var_os("RRWL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("../rrwl/target/release/rrwl"))
        .canonicalize()?;
    let display = "wayland-rrwl-check";
    let desktop = |program: &Path| {
        let mut cmd = isolated(program, dir);
        cmd.env("RRWL_INSTANCE", "check")
            .env("WAYLAND_DISPLAY", display)
            .env("RRWL_LAYOUT", "fullscreen")
            .env("GDK_BACKEND", "wayland")
            .env("GSK_RENDERER", "cairo")
            .env("GSETTINGS_BACKEND", "memory")
            .env("GTK_A11Y", "none");
        cmd
    };
    let mut server = Process::start(desktop(&rrwl).args(["serve", "1280", "720"]))?;
    until(5, || {
        ensure!(server.0.try_wait()?.is_none(), "rrwl did not start");
        Ok(dir.join(display).exists().then_some(()))
    })?;
    let mut app = Process::start(desktop(Path::new("zenity")).args([
        "--info",
        "--text=Window check",
        "--timeout=90",
    ]))?;
    let fixture = root.join("tests/fixture");
    let mut cfg = json!({"project":fixture,"controller":"Desktop","backend":"rrwl","wait_ready_seconds":5,"socket":dir.join("rrwl-check/control.sock")});
    worker(dir, &cfg, json!({"engine":"inspect","target":"rrwl"}), None)?;
    if let Some(maa) = env::var_os("MAA_ROOT") {
        cfg["maa"] = json!(Path::new(&maa).canonicalize()?);
        cfg["maa_backend"] = "rrwl".into();
        worker(
            dir,
            &cfg,
            json!({"engine":"inspect","target":"maa_window"}),
            None,
        )?;
        // v6.17.5 skips all battle steps at times=0; restart the same handle
        // with an inert Custom step after the PC guard has loaded.
        cfg["maa_tasks"] = json!(["Fight", "Custom"]);
        cfg["maa_pc_guard"] = true.into();
        let job = json!({"engine":"maa","tasks":[
            {"type":"Fight","params":{"times":0}},
            {"type":"Custom","params":{"task_names":["AwardCheckSkip"]}}
        ]});
        worker(dir, &cfg, job, None)?;
    }
    worker(dir, &cfg, click(), None)?;
    interrupted_input(dir, &cfg)?;
    if env::var("MAAEND_AGENT_TEST").as_deref() == Ok("1") {
        maaend(dir, cfg, &fixture)?;
    }
    app.stop()?;
    server.stop()
}

#[test]
#[ignore = "requires rrwl, zenity and trusted native engine installations"]
fn engines() -> Result<()> {
    if env::var_os("MAACLOUD_TEST_HOLD_INPUT").as_deref() == Some(env::current_dir()?.as_os_str()) {
        return hold_input();
    }
    let tmp = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let dir = tmp.path();
    if let Some(maa) = env::var_os("MAA_ROOT") {
        worker(
            dir,
            &json!({"maa":Path::new(&maa).canonicalize()?}),
            json!({"engine":"inspect","target":"maa"}),
            None,
        )?;
    }
    if let Some(project) = env::var_os("MAAEND_ROOT") {
        worker(
            dir,
            &json!({"project":Path::new(&project).canonicalize()?,"controller":"ADB"}),
            json!({"engine":"inspect","target":"maafw"}),
            None,
        )?;
    }
    windows(dir)
}
