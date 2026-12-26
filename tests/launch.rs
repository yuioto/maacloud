//! End-to-end opt-in launch on a new rrwl display. No game required.
#[path = "launch/cloudweb.rs"]
mod cloudweb;
#[path = "support/dir.rs"]
mod dir;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const EXE: &str = env!("CARGO_BIN_EXE_maacloud");

struct ChildProcess(Child);
impl ChildProcess {
    fn start(cmd: &mut Command) -> Result<Self> {
        Ok(Self(cmd.stderr(Stdio::piped()).spawn()?))
    }
    fn greeting(&mut self) -> Result<String> {
        let stderr = self.0.stderr.as_mut().unwrap();
        let mut line = String::new();
        BufReader::new(stderr).read_line(&mut line)?;
        ensure!(!line.is_empty(), "missing child greeting");
        Ok(line)
    }
    fn shutdown(&mut self) -> Result<()> {
        use rustix::process::{Pid, Signal, kill_process};
        kill_process(Pid::from_raw(self.0.id() as i32).unwrap(), Signal::TERM)?;
        until(|| Ok(self.0.try_wait()?.is_some()))?;
        ensure!(self.0.wait()?.success(), "unexpected child exit");
        Ok(())
    }
}
impl Drop for ChildProcess {
    fn drop(&mut self) {
        if self.0.try_wait().is_ok_and(|s| s.is_none()) {
            let _ = self.shutdown();
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until(mut done: impl FnMut() -> Result<bool>) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(20);
    while !done()? {
        ensure!(Instant::now() < end, "timed out");
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

#[test]
#[ignore = "set RRWL_BIN and MAAFW_BINARY_PATH, requires zenity"]
fn signed_tasks_launch_once_and_follow_owned_restarts() -> Result<()> {
    exercise(Mode::Wrapped)
}

#[test]
#[ignore = "set RRWL_BIN and MAAFW_BINARY_PATH, requires zenity"]
fn native_wayland_uses_the_bound_display_without_a_wrapper() -> Result<()> {
    exercise(Mode::Direct)
}

#[test]
#[ignore = "set MAA_ROOT, RRWL_BIN and MAAFW_BINARY_PATH, requires Xwayland and zenity"]
fn two_engines_share_one_private_xwayland() -> Result<()> {
    exercise(Mode::Xwayland)
}

#[test]
#[ignore = "set RRWL_BIN and MAAFW_BINARY_PATH, requires Chrome"]
fn cloudweb_clicks_a_private_browser_through_the_local_pi_controller() -> Result<()> {
    exercise(Mode::Browser)
}

#[derive(PartialEq)]
enum Mode {
    Wrapped,
    Direct,
    Xwayland,
    Browser,
}

fn exercise(mode: Mode) -> Result<()> {
    let rrwl = fs::canonicalize(env::var("RRWL_BIN")?)?;
    let framework = fs::canonicalize(env::var("MAAFW_BINARY_PATH")?)?;
    let mut project = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture");
    let temp = dir::private()?;
    let root = temp.path();
    let path = root.join("tools");
    fs::create_dir(&path)?;
    if mode == Mode::Xwayland {
        // Only the two X server programs are discoverable via PATH.
        for name in ["Xwayland", "xkbcomp"] {
            std::os::unix::fs::symlink(Path::new("/usr/bin").join(name), path.join(name))?;
        }
    }
    let command = |program: &Path| {
        let mut cmd = Command::new(program);
        cmd.current_dir(root)
            .env_clear()
            .env("PATH", &path)
            .env("XDG_RUNTIME_DIR", root)
            .env("HOME", root)
            .env("RRWL_INSTANCE", "fixture")
            .env("RRWL_LAYOUT", "fullscreen");
        if let Some(node) = env::var_os("RRWL_RENDER_NODE") {
            cmd.env("RRWL_RENDER_NODE", node);
        }
        cmd
    };
    let node = || command(Path::new(EXE));
    let _server = ChildProcess::start(command(&rrwl).args(["serve", "1280", "720"]))?;
    let socket = root.join("rrwl-fixture/control.sock");
    until(|| Ok(socket.exists()))?;
    let info = || -> Result<Value> {
        let output = command(&rrwl).args(["read", "/output/info"]).output()?;
        ensure!(output.status.success());
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    ensure!(
        node()
            .args(["provision", ".", "fixture"])
            .status()?
            .success()
    );
    let mut profile = json!({
        "program":rrwl,
        "args":["run","--","/usr/bin/zenity","--info","--text=private fixture","--timeout=90"],
        "env":{"GDK_BACKEND":"wayland","GSK_RENDERER":"cairo","RRWL_SOCKET":"/wrong/socket",
            "WAYLAND_SOCKET":"55555","WAYLAND_DISPLAY":"invalid","XDG_RUNTIME_DIR":"/missing"}
    });
    if mode == Mode::Direct {
        profile["program"] = json!("/usr/bin/zenity");
        profile["args"] = json!(["--info", "--text=private fixture", "--timeout=90"]);
    } else if mode == Mode::Xwayland {
        profile["args"]
            .as_array_mut()
            .unwrap()
            .insert(1, json!("--xwayland"));
    } else if mode == Mode::Browser {
        (project, profile) = cloudweb::fixture(root)?;
    }
    fs::write(root.join("game.json"), profile.to_string())?;
    ensure!(
        node()
            .args(["setup", ".", "fixture", "--project"])
            .arg(project)
            .args(["--controller", "Desktop", "--framework"])
            .arg(framework)
            .arg("--rrwl")
            .arg(socket)
            .args(["--game", "game.json", "--write"])
            .status()?
            .success()
    );
    if mode == Mode::Xwayland {
        let file = root.join("agent/fixture/local.json");
        let mut cfg: Value = serde_json::from_slice(&fs::read(&file)?)?;
        cfg["maa"] = json!(fs::canonicalize(env::var("MAA_ROOT")?)?);
        cfg["maa_backend"] = json!("rrwl");
        cfg["maa_tasks"] = json!(["Custom"]);
        fs::write(file, cfg.to_string())?;
    }
    let mut relay = ChildProcess::start(node().args(["serve", "relay", "127.0.0.1:0"]))?;
    let address = relay.greeting()?;
    let url = format!(
        "http://{}",
        address.split_whitespace().last().context("relay")?
    );
    let mut agent = ChildProcess::start(node().args(["agent", &url, "agent/fixture.secret.json"]))?;
    ensure!(agent.greeting()?.contains("ready"));
    let call = |req: Value| -> Result<Value> {
        let out = node()
            .args(["call", &url, "client/fixture.secret.json", &req.to_string()])
            .output()?;
        let reply: Value = serde_json::from_slice(&out.stdout)?;
        ensure!(out.status.success() && reply["ok"] == true, "{reply}");
        Ok(reply["data"].clone())
    };
    let run = |req: Value| -> Result<()> {
        let task = call(req)?;
        until(|| {
            let status = call(json!({"action":"status"}))?;
            let last = &status["runs"][0];
            ensure!(last["id"] == task["id"]);
            if last["state"] == "running" {
                return Ok(false);
            }
            ensure!(
                last["state"] == "succeeded",
                "{last} {}",
                call(json!({"action":"log","id":task["id"]}))?
            );
            Ok(true)
        })
    };
    let status = call(json!({"action":"status"}))?;
    ensure!(status["game_launch"] == true && !status.to_string().contains("private fixture"));
    call(json!({"action":"catalog"}))?;
    run(json!({"action":"start","engine":"inspect","target":"maafw"}))?;
    run(json!({"action":"start","engine":"mock","seconds":0}))?;
    ensure!(call(json!({"action":"start","engine":"maafw","tasks":[{"name":"unknown"}]})).is_err());
    ensure!(info()?["next_window_id"] == 1);
    let job = json!({"action":"start","engine":"maafw","tasks":[{"name":"Click"}],"timeout":15});
    if mode == Mode::Xwayland {
        run(json!({"action":"start","engine":"maa","tasks":[
            {"type":"Custom","params":{"task_names":["AwardCheckSkip"]}}],"timeout":15}))?;
        until(|| {
            let pixels = command(&rrwl)
                .args(["read", "/windows/1/frame.rgba"])
                .output()?;
            Ok(pixels.status.success()
                && pixels
                    .stdout
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .step_by(997)
                    .any(|px| px[0] > 120 && px[1] > 120))
        })?;
    } else {
        run(job.clone())?;
    }
    run(job.clone())?;
    let display = info()?;
    ensure!(display["next_window_id"] == 2 && display["window_count"] == 1);
    if mode == Mode::Browser {
        until(|| {
            let data = command(&rrwl).args(["read", "/windows/1/info"]).output()?;
            let window: Value = serde_json::from_slice(&data.stdout)?;
            Ok(window["title"]
                .as_str()
                .is_some_and(|s| s.contains("Received-2")))
        })?;
        agent.shutdown()?;
        return until(|| Ok(info()?["window_count"] == 0));
    }
    ensure!(
        command(&rrwl)
            .args(["write", "/windows/1/ctl", "close"])
            .status()?
            .success()
    );
    until(|| Ok(info()?["window_count"] == 0))?;
    std::thread::sleep(Duration::from_millis(300));
    if mode == Mode::Xwayland {
        // The node must be able to start the next instance without a relay,
        // a browser, a GUI login session or a second dispatch.
        let first = maacloud::identity::now()? + 4;
        let plan = call(json!({"action":"schedule","first":first,"job":job}))?;
        relay.0.kill()?;
        relay.0.wait()?;
        ensure!(maacloud::identity::now()? < first && info()?["window_count"] == 0);
        let db = rusqlite::Connection::open_with_flags(
            root.join("agent/fixture/jobs.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        until(|| {
            let count: i64 = db.query_one(
                "SELECT count(*) FROM schedules s JOIN runs r ON s.last=r.id
                 WHERE s.id=? AND s.remaining=0 AND r.engine='maafw' AND r.state='succeeded'",
                [plan["id"].as_str().unwrap()],
                |r| r.get(0),
            )?;
            Ok(count == 1)
        })?;
    } else {
        run(job)?;
    }
    ensure!(info()?["next_window_id"] == 3);
    agent.shutdown()?;
    until(|| Ok(info()?["window_count"] == 0))?;
    Ok(())
}
