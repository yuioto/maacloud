//! The engine reports only a phase code and a progress counter. The agent
//! never parses human logs or forwards native callback payloads to a model.
use anyhow::Result;
use std::{
    fs::File,
    os::unix::fs::FileExt,
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

const PHASES: &[&str] = &[
    "worker",
    "resources",
    "device",
    "connection",
    "extensions",
    "recognition",
    "startup",
    "battle",
    "battle_failed",
    "auto_deploy",
    "staffing",
    "staffing_conflict",
    "shopping",
    "recruitment",
    "rewards",
    "task",
    "pipeline",
    "scale_mismatch",
];

struct Writer {
    file: File,
    phase: u8,
    count: u64,
}

static REPORT: OnceLock<Mutex<Writer>> = OnceLock::new();

pub(super) fn connect(path: &str) -> Result<()> {
    let file = File::options().write(true).open(path)?;
    REPORT
        .set(Mutex::new(Writer {
            file,
            phase: 0,
            count: 0,
        }))
        .map_err(|_| anyhow::anyhow!("progress already initialized"))?;
    Ok(())
}

pub(crate) fn phase(name: &str) {
    report(PHASES.iter().position(|s| *s == name).map(|i| i as u8));
}

pub(crate) fn step() {
    report(None)
}

fn report(phase: Option<u8>) {
    if let Some(writer) = REPORT.get()
        && let Ok(mut writer) = writer.lock()
    {
        // Asynchronous capture can detect an unsafe scale while the
        // task thread is still changing phases. Preserve the stop reason.
        if let Some(p) = phase
            && PHASES[writer.phase as usize] != "scale_mismatch"
        {
            writer.phase = p
        }
        writer.count = writer.count.wrapping_add(1);
        let mut bytes = [writer.phase; 9];
        bytes[1..].copy_from_slice(&writer.count.to_le_bytes());
        let _ = writer.file.write_all_at(&bytes, 0);
    }
}

pub(crate) struct Track {
    file: NamedTempFile,
    last: Instant,
    value: [u8; 9],
    limit: Option<Duration>,
}

impl Track {
    pub fn new(dir: &Path, seconds: Option<u64>) -> Result<Self> {
        Ok(Self {
            file: tempfile::Builder::new()
                .prefix(".progress-")
                .tempfile_in(dir)?,
            last: Instant::now(),
            value: [0; 9],
            limit: seconds.map(Duration::from_secs),
        })
    }
    pub fn path(&self) -> &Path {
        self.file.path()
    }
    pub fn refresh(&mut self) -> bool {
        let mut bytes = [0; 9];
        if self.file.as_file().read_exact_at(&mut bytes, 0).is_ok() && bytes != self.value {
            self.value = bytes;
            self.last = Instant::now();
        }
        self.limit.is_some_and(|limit| self.last.elapsed() >= limit)
    }
    pub fn phase(&self) -> &'static str {
        PHASES
            .get(self.value[0] as usize)
            .copied()
            .unwrap_or("worker")
    }
}

pub(crate) fn valid_phase(name: &str) -> bool {
    PHASES.contains(&name)
}
