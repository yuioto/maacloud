//! ADB readiness and manual input. MaaCore and MaaFramework use their own
//! controllers. Only the local node supplies a device serial and adb executable.
use anyhow::{Context, Result, bail, ensure};
use image::{ImageFormat, ImageReader, Limits, RgbaImage};
use serde_json::Value;
use std::{
    io::{BufReader, Read, Seek},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(super) struct Android {
    adb: String,
    serial: String,
    pub pos: Option<(i32, i32)>,
    pub down: Option<(i32, i32, Instant)>,
}

impl Android {
    pub(super) fn new(cfg: &Value) -> Result<Self> {
        let serial = cfg["serial"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("ADB serial required")?;
        Ok(Self {
            adb: cfg["adb"].as_str().unwrap_or("adb").to_owned(),
            serial: serial.into(),
            pos: None,
            down: None,
        })
    }

    // An anonymous file keeps a full PNG from blocking on a pipe during
    // the bounded wait. Nothing persists after the worker exits.
    fn run(&self, args: &[&str], timeout: Duration, max: u64) -> Result<std::fs::File> {
        let mut output = tempfile::tempfile()?;
        let mut child = Command::new(&self.adb)
            .args(["-s", &self.serial])
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(output.try_clone()?)
            .spawn()?;
        let end = Instant::now() + timeout;
        loop {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "ADB command failed");
                ensure!(output.metadata()?.len() <= max, "oversized ADB output");
                output.rewind()?;
                return Ok(output);
            }
            if Instant::now() >= end || output.metadata()?.len() > max {
                let _ = child.kill();
                child.wait()?;
                bail!("ADB timeout or oversized output");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub(super) fn booted(&self, timeout: Duration) -> Result<bool> {
        let mut reply = String::new();
        self.run(&["shell", "getprop", "sys.boot_completed"], timeout, 64)?
            .read_to_string(&mut reply)?;
        Ok(reply.trim() == "1")
    }

    pub(super) fn capture(&self) -> Result<RgbaImage> {
        let file = self.run(
            &["exec-out", "screencap", "-p"],
            Duration::from_secs(4),
            72 << 20,
        )?;
        let mut image = ImageReader::with_format(BufReader::new(file), ImageFormat::Png);
        let mut limits = Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(144 << 20);
        image.limits(limits);
        Ok(image.decode()?.into_rgba8())
    }

    pub(super) fn touch(&mut self, down: bool) -> Result<()> {
        let (x, y) = self.pos.context("no touch position")?;
        if down {
            self.down = Some((x, y, Instant::now()));
        } else if let Some((a, b, start)) = self.down.take() {
            let elapsed = start.elapsed().as_millis().clamp(50, 2000);
            let args = if (a, b) == (x, y) && elapsed < 500 {
                vec!["tap".to_owned(), x.to_string(), y.to_string()]
            } else {
                vec![
                    "swipe".to_owned(),
                    a.to_string(),
                    b.to_string(),
                    x.to_string(),
                    y.to_string(),
                    elapsed.to_string(),
                ]
            };
            let mut cmd = vec!["shell", "input"];
            cmd.extend(args.iter().map(String::as_str));
            self.run(&cmd, Duration::from_secs(5), 4096)?;
        }
        Ok(())
    }
}
