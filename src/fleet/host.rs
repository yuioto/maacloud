//! The host runs one copy of this executable per active, pre-paired seat.
use super::{Runtime, State};
use crate::{identity::now, schedule::next_due};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use rustix::process::{Pid, Signal, kill_process};
use std::{
    collections::HashMap,
    fs::{File, TryLockError},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

pub(super) struct Host {
    _lock: File,
    dir: PathBuf,
    url: String,
    children: HashMap<String, Child>,
}

impl Host {
    pub fn new(url: &str, dir: &Path) -> Result<Self> {
        let lock = File::create(dir.join("fleet.lock"))?;
        lock.try_lock().context("host fleet already running")?;
        Ok(Self {
            _lock: lock,
            dir: dir.into(),
            url: url.into(),
            children: HashMap::new(),
        })
    }
}

impl Runtime for Host {
    fn state(&mut self, node: &str) -> Result<State> {
        if let Some(child) = self.children.get_mut(node) {
            let Some(status) = child.try_wait()? else {
                return Ok(State::Running);
            };
            self.children.remove(node);
            if !status.success() {
                return Ok(State::Failed);
            }
        }
        // A previous supervisor may have exited before its children drained.
        let path = self.dir.join(node).join("agent.lock");
        if path.try_exists()? {
            match File::open(path)?.try_lock() {
                Ok(()) => (),
                Err(TryLockError::WouldBlock) => return Ok(State::Running),
                Err(TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        Ok(State::Stopped)
    }

    fn due(&self, node: &str) -> Result<bool> {
        let path = self.dir.join(node).join("jobs.sqlite");
        if !path.try_exists()? {
            return Ok(false);
        }
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let interrupted: bool = db.query_one(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE state='running') OR
                    EXISTS(SELECT 1 FROM schedules WHERE last='claimed')",
            [],
            |r| r.get(0),
        )?;
        let soon = now()? + 5;
        Ok(interrupted || next_due(&db)?.is_some_and(|n| n <= soon))
    }

    fn start(&mut self, node: &str, idle: Option<u64>) -> Result<()> {
        let path = self.dir.join(format!("{node}.secret.json"));
        let child = Command::new(std::env::current_exe()?)
            .arg("__managed")
            .arg(&self.url)
            .arg(path)
            .arg(idle.unwrap_or_default().to_string())
            .arg(std::process::id().to_string())
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()?;
        self.children.insert(node.to_owned(), child);
        Ok(())
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // Managed children drain their own work before accepting shutdown.
        for child in self.children.values_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = kill_process(Pid::from_child(child), Signal::TERM);
            }
        }
        for child in self.children.values_mut() {
            let _ = child.wait();
        }
    }
}
