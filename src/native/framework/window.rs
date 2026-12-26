//! Adapt rrwl or a pinned X11 window to MaaFramework's custom controller.
use super::super::{display::Display, pi::Project};
use anyhow::{Result, ensure};
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use maa_framework::custom_controller::CustomControllerCallback;
use std::{sync::Mutex, time::Duration};

pub struct Window {
    source: Mutex<Display>,
    project: Project,
}

impl Window {
    pub fn new(mut display: Display, project: Project) -> Result<Self> {
        display.guard_input()?;
        Ok(Self {
            source: Mutex::new(display),
            project,
        })
    }

    fn with(&self, op: impl FnOnce(&mut Display) -> Result<()>) -> bool {
        self.source.lock().is_ok_and(|mut d| op(&mut d).is_ok())
    }

    fn key(&self, key: i32, down: bool) -> bool {
        self.project
            .map_key(key)
            .is_some_and(|code| self.with(|d| d.press("key", code, down)))
    }
}

impl CustomControllerCallback for Window {
    fn connect(&self) -> bool {
        self.with(|d| {
            ensure!(d.ready(Duration::from_secs(4))?, "window not ready");
            Ok(())
        })
    }

    fn request_uuid(&self) -> Option<String> {
        Some(self.source.lock().ok()?.name())
    }

    fn screencap(&self) -> Option<Vec<u8>> {
        // The upstream Rust callback takes an encoded, lossless image.
        let frame = self.source.lock().ok()?.capture().ok()?;
        let mut output = Vec::new();
        PngEncoder::new_with_quality(&mut output, CompressionType::Fast, FilterType::NoFilter)
            .write_image(
                frame.as_raw(),
                frame.width(),
                frame.height(),
                ExtendedColorType::Rgba8,
            )
            .ok()?;
        Some(output)
    }

    fn touch_down(&self, contact: i32, x: i32, y: i32, _pressure: i32) -> bool {
        contact == 0
            && self.with(|d| {
                d.motion(x, y)?;
                d.press("button", 272, true)
            })
    }
    fn touch_move(&self, contact: i32, x: i32, y: i32, _pressure: i32) -> bool {
        contact == 0 && self.with(|d| d.motion(x, y))
    }
    fn touch_up(&self, contact: i32) -> bool {
        contact == 0 && self.with(|d| d.press("button", 272, false))
    }

    fn click(&self, x: i32, y: i32) -> bool {
        self.touch_down(0, x, y, 1) && self.touch_up(0)
    }

    fn swipe(&self, x1: i32, y1: i32, x2: i32, y2: i32, ms: i32) -> bool {
        if !(0..=60_000).contains(&ms) || !self.touch_down(0, x1, y1, 1) {
            return false;
        }
        let steps = (ms / 16).clamp(1, 600);
        let ok = (1..=steps).all(|i| {
            std::thread::sleep(Duration::from_secs_f64(
                f64::from(ms) / 1000. / f64::from(steps),
            ));
            let point = |a: i32, b: i32| {
                let fill = i64::from(i);
                let length = i64::from(steps);
                ((i64::from(a) * (length - fill) + i64::from(b) * fill) / length) as i32
            };
            self.touch_move(0, point(x1, x2), point(y1, y2), 1)
        });
        self.touch_up(0) && ok
    }
    fn key_down(&self, code: i32) -> bool {
        self.key(code, true)
    }
    fn key_up(&self, code: i32) -> bool {
        self.key(code, false)
    }
    fn click_key(&self, code: i32) -> bool {
        self.key_down(code) && self.key_up(code)
    }
    fn scroll(&self, dx: i32, dy: i32) -> bool {
        self.with(|d| d.scroll(dx, dy))
    }
}
