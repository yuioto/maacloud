//! Local capture and directed input shared by the two engines and WebRTC.
mod android;
mod rrwl;
mod x11;

use android::Android;
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use rrwl::Rrwl;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    process::Command,
    time::{Duration, Instant},
};
use x11::X11;

pub(crate) fn prepare_game(
    cfg: &mut Value,
    backend: &str,
    pinned: bool,
    mut command: Command,
) -> Result<Option<Command>> {
    match backend {
        "rrwl" => Rrwl::new(cfg)?.prepare(cfg, pinned, command),
        "x11" => {
            if x11::present(&cfg["x11"])? {
                return Ok(None);
            }
            command
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("WAYLAND_SOCKET")
                .env("XDG_SESSION_TYPE", "x11");
            Ok(Some(command))
        }
        _ => bail!("unsupported game display"),
    }
}

enum Source {
    Rrwl(Rrwl),
    X11(Box<X11>),
    Android(Android),
}

type Held = BTreeSet<(&'static str, i32)>;
pub struct Display {
    source: Source,
    held: Held,
    size: Option<(u32, u32)>,
}

impl Display {
    pub fn open(cfg: &Value, backend: &str) -> Result<Self> {
        let source = match backend {
            "rrwl" => Source::Rrwl(Rrwl::new(cfg)?),
            "x11" => Source::X11(Box::new(X11::open(&cfg["x11"])?)),
            "adb" => Source::Android(Android::new(cfg)?),
            _ => bail!("unknown display backend"),
        };
        Ok(Self {
            source,
            held: Held::new(),
            size: None,
        })
    }

    pub fn name(&self) -> String {
        match &self.source {
            Source::Rrwl(r) => format!("rrwl-{}", r.id()),
            Source::X11(x) => format!("x11-{}", x.id()),
            Source::Android(_) => "adb".to_owned(),
        }
    }

    pub fn guard_input(&mut self) -> Result<()> {
        match &mut self.source {
            Source::Rrwl(r) => r.guard()?,
            Source::X11(x) => ensure!(x.input, "X11 input disabled by local policy"),
            Source::Android(_) => {}
        }
        Ok(())
    }

    pub fn ready(&mut self, timeout: Duration) -> Result<bool> {
        match &mut self.source {
            Source::Rrwl(r) => r.dimensions().map(|_| true),
            Source::X11(x) => x.check().map(|_| true),
            Source::Android(a) => a.booted(timeout),
        }
    }

    pub fn capture(&mut self) -> Result<RgbaImage> {
        let frame = match &mut self.source {
            Source::Rrwl(r) => r.capture()?,
            Source::X11(x) => x.capture()?,
            Source::Android(a) => a.capture()?,
        };
        let size = frame.dimensions();
        ensure!(size.0 > 0 && size.1 > 0, "empty frame");
        ensure!(
            self.size.is_none_or(|old| old == size),
            "window size changed"
        );
        self.size = Some(size);
        Ok(frame)
    }

    pub fn motion(&mut self, x: i32, y: i32) -> Result<()> {
        ensure!(
            x >= 0
                && y >= 0
                && self
                    .size
                    .is_none_or(|(w, h)| (x as u32) < w && (y as u32) < h),
            "point outside frame"
        );
        match &mut self.source {
            Source::Rrwl(r) => r.input(format!("motion {x} {y}"))?,
            Source::X11(win) => win.motion(x, y, &self.held)?,
            Source::Android(a) => a.pos = Some((x, y)),
        }
        Ok(())
    }

    pub fn press(&mut self, kind: &str, code: i32, down: bool) -> Result<()> {
        let key = match (kind, code) {
            ("button", 272) => ("button", 272),
            ("key", 1..=255) => ("key", code),
            _ => bail!("unsupported input"),
        };
        if self.held.contains(&key) == down {
            return Ok(());
        }
        match &mut self.source {
            Source::Rrwl(r) => r.input(format!(
                "{kind} {code} {}",
                if down { "down" } else { "up" }
            ))?,
            Source::X11(win) => win.send(kind, code, down, &self.held)?,
            Source::Android(a) => {
                ensure!(kind == "button", "unsupported Android key");
                a.touch(down)?;
            }
        }
        if down {
            self.held.insert(key);
        } else {
            self.held.remove(&key);
        }
        Ok(())
    }

    pub fn scroll(&mut self, x: i32, y: i32) -> Result<()> {
        let Source::Rrwl(r) = &mut self.source else {
            bail!("scroll unsupported")
        };
        r.input(format!("scroll {x} {y}"))
    }

    pub fn release(&mut self) {
        if let Source::Android(a) = &mut self.source {
            // Never turn a cancelled swipe into an ADB tap.
            a.down = None;
            self.held.clear();
        }
        while let Some(&(kind, code)) = self.held.first() {
            if self.press(kind, code, false).is_err() {
                self.held.remove(&(kind, code));
            }
        }
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        self.release();
    }
}

/// Wait only before the first action. A failed task is never retried here.
pub fn wait_ready(cfg: &Value, kind: &str, probe: bool) -> Result<()> {
    let seconds = cfg
        .get("wait_ready_seconds")
        .map_or(Some(0), Value::as_u64)
        .filter(|v| *v <= 600)
        .context("invalid wait_ready_seconds")?;
    if seconds == 0 && !probe {
        return Ok(());
    }
    let end = Instant::now() + Duration::from_secs(if seconds == 0 { 5 } else { seconds });
    println!("waiting for {kind}");
    loop {
        let left = end.saturating_duration_since(Instant::now());
        ensure!(
            !left.is_zero(),
            "{kind} not ready, check the local device binding"
        );
        if Display::open(cfg, kind)
            .and_then(|mut d| d.ready(left.min(Duration::from_secs(4))))
            .unwrap_or(false)
        {
            println!("{kind} ready");
            return Ok(());
        }
        std::thread::sleep(
            end.saturating_duration_since(Instant::now())
                .min(Duration::from_secs(1)),
        );
    }
}
