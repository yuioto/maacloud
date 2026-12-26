//! A private 720p Wayland window for the native engine and WebRTC suites.
use super::service::{Process, until};
use anyhow::{Result, ensure};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(crate) fn isolated(program: impl AsRef<std::ffi::OsStr>, dir: &Path) -> Command {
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

fn display(program: &Path, dir: &Path) -> Command {
    let mut cmd = isolated(program, dir);
    cmd.env("RRWL_INSTANCE", "check")
        .env("WAYLAND_DISPLAY", "wayland-rrwl-check")
        .env("RRWL_LAYOUT", "fullscreen")
        .env("GDK_BACKEND", "wayland")
        .env("GSK_RENDERER", "cairo")
        .env("GSETTINGS_BACKEND", "memory")
        .env("GTK_A11Y", "none");
    cmd
}

pub(crate) struct Seat {
    _app: Process,
    _server: Process,
    dir: PathBuf,
    rrwl: PathBuf,
}

impl Seat {
    pub fn new(dir: &Path) -> Result<Self> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let rrwl = env::var_os("RRWL_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("../rrwl/target/release/rrwl"))
            .canonicalize()?;
        let mut server = Process::start(display(&rrwl, dir).args(["serve", "1280", "720"]))?;
        until(5, || {
            ensure!(server.0.try_wait()?.is_none(), "rrwl did not start");
            Ok(dir.join("wayland-rrwl-check").exists().then_some(()))
        })?;
        let mut app = Process::start(display(Path::new("zenity"), dir).args([
            "--info",
            "--text=MaaCloud window check",
            "--timeout=480",
        ]))?;
        until(8, || {
            ensure!(app.0.try_wait()?.is_none(), "test window closed");
            let mut probe = Process::start(
                display(&rrwl, dir)
                    .args(["read", "/windows/1/info"])
                    .stdout(Stdio::null()),
            )?;
            Ok(probe.wait(2)?.success().then_some(()))
        })?;
        Ok(Self {
            _app: app,
            _server: server,
            dir: dir.to_owned(),
            rrwl,
        })
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.join("rrwl-check/control.sock")
    }

    pub fn key(&self, state: &str) -> Result<bool> {
        let mut probe = Process::start(
            display(&self.rrwl, &self.dir)
                .args(["write", "/windows/1/input", &format!("key 30 {state}")])
                .stdout(Stdio::null()),
        )?;
        Ok(probe.wait(3)?.success())
    }
}
