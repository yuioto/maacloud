//! Both tests re-enter their own test binary inside rrwl's private X server.
//! No process-wide display changes are made in the parent test harness.
use super::dir;
use anyhow::{Context, Result, bail, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{Event, xproto::*},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

pub fn isolated(check: impl FnOnce(&RustConnection, Window) -> Result<()>) -> Result<()> {
    let Some(dir) = env::var_os("MAACLOUD_TEST_X11").map(PathBuf::from) else {
        return relaunch();
    };
    let display = env::var("DISPLAY")?;
    let authority = PathBuf::from(env::var_os("XAUTHORITY").context("missing Xauthority")?);
    ensure!(
        dir.is_absolute()
            && env::var_os("XDG_RUNTIME_DIR").as_deref() == Some(dir.as_os_str())
            && authority.parent() == Some(dir.as_path())
            && authority.is_file()
            && dir.join("rrwl-x11/control.sock").exists()
            && display
                .strip_prefix(':')
                .is_some_and(|n| n.parse::<u16>().is_ok()),
        "refusing to use an external X11 display"
    );
    let (conn, screen) = x11rb::connect(Some(&display))?;
    let screen = &conn.setup().roots[screen];
    ensure!((screen.width_in_pixels, screen.height_in_pixels) == (1280, 720));
    let dri3 = conn.query_extension(b"DRI3")?.reply()?.present;
    ensure!(
        env::var_os("RRWL_RENDER_NODE").is_none() || dri3,
        "GPU test requires Xwayland DRI3"
    );
    check(&conn, screen.root)?;
    fs::write(dir.join("passed"), [])?;
    Ok(())
}

fn relaunch() -> Result<()> {
    let rrwl = env::var_os("RRWL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../rrwl/target/release/rrwl")
        })
        .canonicalize()
        .context("set RRWL_BIN to a built rrwl executable")?;
    let temp = dir::private()?;
    let dir = temp.path().canonicalize()?;
    let run = || {
        let mut cmd = Command::new(&rrwl);
        cmd.env_clear()
            .env("HOME", &dir)
            .env("TMPDIR", &dir)
            .env("XDG_RUNTIME_DIR", &dir)
            .env("RRWL_INSTANCE", "x11")
            .env("RRWL_LAYOUT", "fullscreen");
        for key in [
            "PATH",
            "LANG",
            "RRWL_RENDER_NODE",
            "MAA_ROOT",
            "MAAFW_BINARY_PATH",
            "MAACLOUD",
            "CHROME",
        ] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd
    };

    let mut server = run().args(["serve", "1280", "720"]).spawn()?;
    let result = (|| -> Result<()> {
        let end = Instant::now() + Duration::from_secs(8);
        while !dir.join("rrwl-x11/control.sock").exists() {
            ensure!(
                server.try_wait()?.is_none() && Instant::now() < end,
                "rrwl startup failed"
            );
            thread::sleep(Duration::from_millis(25));
        }
        let status = run()
            .env("MAACLOUD_TEST_X11", &dir)
            .args(["run", "--xwayland", "--"])
            .arg(env::current_exe()?)
            .args([
                "--exact",
                thread::current().name().context("unnamed test")?,
                "--ignored",
                "--nocapture",
            ])
            .status()?;
        // libtest returns a successful status even if a filter selected zero tests.
        ensure!(
            status.success() && dir.join("passed").is_file(),
            "isolated X11 test failed"
        );
        Ok(())
    })();
    let _ = server.kill();
    server.wait()?;
    result
}

pub fn set_title(c: &RustConnection, id: Window, title: &str) -> Result<()> {
    c.change_property8(
        PropMode::REPLACE,
        id,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        title.as_bytes(),
    )?
    .check()?;
    Ok(())
}

pub fn window(c: &RustConnection, root: Window, x: i16, title: &str, color: u32) -> Result<Window> {
    let id = c.generate_id()?;
    let mask = EventMask::BUTTON_PRESS
        | EventMask::BUTTON_RELEASE
        | EventMask::POINTER_MOTION
        | EventMask::KEY_PRESS
        | EventMask::KEY_RELEASE;
    c.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        id,
        root,
        x,
        80,
        320,
        240,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new()
            .background_pixel(color)
            .event_mask(mask),
    )?
    .check()?;
    set_title(c, id, title)?;
    c.map_window(id)?.check()?;
    ensure!(c.get_window_attributes(id)?.reply()?.map_state == MapState::VIEWABLE);
    Ok(id)
}

pub struct Input {
    pub kind: u8,
    pub detail: u8,
    pub x: i16,
    pub y: i16,
}

pub fn drain(c: &RustConnection, target: Window) -> Result<Vec<Input>> {
    c.sync()?;
    let mut received = Vec::new();
    while let Some(event) = c.poll_for_event()? {
        let (id, x, y, detail) = match &event {
            Event::MappingNotify(_) => continue,
            Event::MotionNotify(e) => (e.event, e.event_x, e.event_y, 0),
            Event::ButtonPress(e) | Event::ButtonRelease(e) => {
                (e.event, e.event_x, e.event_y, e.detail)
            }
            Event::KeyPress(e) | Event::KeyRelease(e) => (e.event, e.event_x, e.event_y, e.detail),
            _ => bail!("unexpected fixture event"),
        };
        ensure!(
            event.sent_event() && id == target,
            "input was not directed to the pinned window"
        );
        received.push(Input {
            kind: event.response_type(),
            detail,
            x,
            y,
        });
    }
    Ok(received)
}
