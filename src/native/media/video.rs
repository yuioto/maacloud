//! Keep capture and encoding off the ICE/DTLS thread. Only one complete
//! encoded frame can wait for the transport. The display has a single owner.
use super::Display;
use anyhow::{Result, ensure};
use image::{RgbaImage, imageops};
use openh264::{
    OpenH264API, Timestamp,
    encoder::{
        BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, Level, Profile,
    },
    formats::{RgbaSliceU8, YUVBuffer},
};
use serde_json::Value;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};

const FPS: u32 = 24;
pub(super) enum Command {
    Start,
    KeyFrame,
    Input(Vec<u8>),
}
pub(super) struct Frame {
    pub at: Instant,
    pub data: Vec<u8>,
}

fn dimensions((w, h): (u32, u32)) -> (u32, u32) {
    let ratio = (1280.0 / w.max(h) as f64)
        .min(720.0 / w.min(h) as f64)
        .min(1.0);
    let even = |n| ((n as f64 * ratio / 2.0).round() as u32).max(8) * 2;
    (even(w), even(h))
}

fn encode(encoder: &mut Encoder, pixels: RgbaImage, stamp: Timestamp) -> Result<Vec<u8>> {
    let (w, h) = dimensions(pixels.dimensions());
    let pixels = if (w, h) == pixels.dimensions() {
        pixels
    } else {
        imageops::thumbnail(&pixels, w, h)
    };
    let rgba = RgbaSliceU8::new(pixels.as_raw(), (w as usize, h as usize));
    let yuv = YUVBuffer::from_rgba8_source(rgba);
    Ok(encoder.encode_at(&yuv, stamp)?.to_vec())
}

fn position(value: &Value, (w, h): (u32, u32)) -> Option<(i32, i32)> {
    let axis = |v: &Value, size: u32| {
        let n = v.as_f64()?;
        (size > 0 && (0.0..=1.0).contains(&n)).then(|| (n * (size - 1) as f64) as i32)
    };
    Some((axis(&value["x"], w)?, axis(&value["y"], h)?))
}

#[derive(Debug, PartialEq)]
enum Input {
    Release,
    Key(i32, bool),
    Pointer(i32, i32, Option<bool>),
}

impl Input {
    fn parse(data: &[u8], size: (u32, u32), keyboard: bool) -> Option<Self> {
        let event: Value = serde_json::from_slice(data).ok()?;
        match event["type"].as_str()? {
            "release" => Some(Self::Release),
            "key" if keyboard => {
                let code = event["code"].as_i64()?;
                if !(1..=255).contains(&code) {
                    return None;
                }
                Some(Self::Key(code as i32, event["down"].as_bool()?))
            }
            kind @ ("up" | "down" | "move") => {
                let (x, y) = position(&event, size)?;
                Some(Self::Pointer(
                    x,
                    y,
                    (kind != "move").then_some(kind == "down"),
                ))
            }
            _ => None,
        }
    }

    fn apply(self, display: &mut Display) -> Result<()> {
        match self {
            Self::Release => display.release(),
            Self::Key(code, down) => display.press("key", code, down)?,
            Self::Pointer(x, y, button) => {
                display.motion(x, y)?;
                if let Some(down) = button {
                    display.press("button", 272, down)?;
                }
            }
        }
        Ok(())
    }
}

pub(super) fn stream(
    mut display: Display,
    first: RgbaImage,
    keyboard: bool,
    rx: Receiver<Command>,
    tx: SyncSender<Frame>,
    stop: &AtomicBool,
) -> Result<()> {
    // The initial capture also verifies the local binding before the answer
    // is published. Do not spend CPU encoding until DTLS has connected.
    if !matches!(rx.recv(), Ok(Command::Start)) {
        return Ok(());
    }
    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(2_500_000))
        .max_frame_rate(FrameRate::from_hz(FPS as f32))
        .intra_frame_period(IntraFramePeriod::from_num_frames(FPS * 2))
        .profile(Profile::Baseline)
        .level(Level::Level_3_1)
        .complexity(Complexity::Low)
        .num_threads(2);
    let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), config)?;
    let mut size = first.dimensions();
    let mut first = Some(first);
    let start = Instant::now();
    let mut next = start;
    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        if now >= next {
            let pixels = match first.take() {
                Some(p) => p,
                None => display.capture()?,
            };
            if size != pixels.dimensions() {
                display.release();
                size = pixels.dimensions();
            }
            ensure!(size.0 != 0 && size.1 != 0, "empty display");
            let at = Instant::now();
            let data = encode(
                &mut encoder,
                pixels,
                Timestamp::from_millis(start.elapsed().as_millis() as u64),
            )?;
            if !data.is_empty() && tx.send(Frame { at, data }).is_err() {
                return Ok(());
            }
            next = now + Duration::from_secs_f64(1.0 / FPS as f64);
        }
        let cmd = match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(c) => c,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        // Slow screencaps can leave several pointer events queued. Apply
        // them together in order before starting another expensive capture.
        for cmd in std::iter::once(cmd).chain(rx.try_iter()).take(64) {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            match cmd {
                Command::KeyFrame => encoder.force_intra_frame(),
                Command::Input(data) => {
                    if let Some(event) = Input::parse(&data, size, keyboard)
                        && event.apply(&mut display).is_err()
                    {
                        display.release();
                    }
                }
                Command::Start => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_and_unavailable_input_is_never_dispatched() {
        let size = (600, 400);
        for value in [
            r#"{"type":"key","code":0,"down":true}"#,
            r#"{"type":"key","code":256,"down":true}"#,
            r#"{"type":"key","code":30,"down":"true"}"#,
            r#"{"type":"key","code":-1,"down":false}"#,
            r#"{"type":"down","x":1.1,"y":0}"#,
            r#"{"type":"up","x":0,"y":-0.001}"#,
            r#"{"type":"move","x":0}"#,
            r#"{"type":"unknown"}"#,
            "null",
            "x",
            "",
        ] {
            assert_eq!(Input::parse(value.as_bytes(), size, true), None, "{value}");
        }
        let key = br#"{"type":"key","code":30,"down":true}"#;
        assert_eq!(Input::parse(key, size, false), None);
        assert_eq!(Input::parse(key, size, true), Some(Input::Key(30, true)));
    }

    #[test]
    fn video_resize_keeps_input_in_original_coordinates() {
        assert_eq!(dimensions((1920, 1080)), (1280, 720));
        assert_eq!(dimensions((721, 1281)), (720, 1280));
        assert_eq!(dimensions((960, 600)), (960, 600));
        let input = br#"{"type":"down","x":1,"y":1}"#;
        assert_eq!(
            Input::parse(input, (1920, 1080), false),
            Some(Input::Pointer(1919, 1079, Some(true)))
        );
        assert_eq!(Input::parse(input, (0, 0), true), None);
    }
}
