use crate::Profile;
use std::{
    io,
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

/// The caller can display this result without exposing launch arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// A matching instance existed before this session. Never terminate it.
    Attached,
    /// The foreground process we started is still active.
    Running,
    /// A new process was just created. Its window may not be ready yet.
    Spawned,
}

/// Own at most one foreground process. An external instance belongs to its
/// original launcher. Drop stops only a live process started by this handle.
#[derive(Default)]
pub struct Session {
    child: Option<Child>,
}

impl Session {
    /// Reuse a running foreground process or a caller-verified existing window.
    /// Return an error from the probe when its result is uncertain. An error
    /// never counts as evidence that a new instance is needed.
    pub fn ensure<E: From<io::Error>>(
        &mut self,
        profile: &Profile,
        present: impl FnOnce() -> Result<bool, E>,
    ) -> Result<Start, E> {
        self.ensure_with(|| {
            if present()? {
                Ok(None)
            } else {
                Ok(Some(profile.command()?))
            }
        })
    }

    /// Prepare a display-specific command only if the previous child exited.
    /// Return `None` for an external instance or an error if the display is
    /// uncertain. The command runs with null stdin, stdout and stderr.
    pub fn ensure_with<E: From<io::Error>>(
        &mut self,
        prepare: impl FnOnce() -> Result<Option<Command>, E>,
    ) -> Result<Start, E> {
        if self.child.is_some() && self.try_wait()?.is_none() {
            return Ok(Start::Running);
        }
        let Some(mut command) = prepare()? else {
            return Ok(Start::Attached);
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.start(&mut command)?;
        Ok(Start::Spawned)
    }

    /// Start with caller-configured I/O or a prepared display environment.
    pub fn start(&mut self, command: &mut Command) -> io::Result<u32> {
        if self.child.is_some() && self.try_wait()?.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "foreground program still running",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let child = command.spawn()?;
        let id = child.id();
        self.child = Some(child);
        Ok(id)
    }

    /// PID of the owned process until reaped. An external window has no owned PID.
    pub fn id(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// Reap a finished process and report the exit status exactly once.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(None);
        };
        let result = child.try_wait()?;
        if result.is_some() {
            self.child = None;
        }
        Ok(result)
    }

    /// Ask a Unix process group to terminate before escalating to a hard stop.
    /// When a launcher hands off to a pre-existing process, we never chase it.
    pub fn stop(&mut self) -> io::Result<()> {
        if self.try_wait()?.is_some() {
            return Ok(());
        }
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            if let Some(pid) = Pid::from_raw(child.id() as i32) {
                let _ = kill_process_group(pid, Signal::TERM);
                let end = Instant::now() + Duration::from_secs(5);
                while Instant::now() < end {
                    if child.try_wait()?.is_some() {
                        self.child = None;
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let _ = kill_process_group(pid, Signal::KILL);
            }
        }
        child.kill()?;
        child.wait()?;
        self.child = None;
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
