//! Local launch profiles for games, compatibility tools and third-party UIs.
//! No coordinator, game service, shell expansion or display server required.
//!
//! Profiles are executable configuration. Read only a file the local operator
//! trusts. Keep account credentials out of arguments, logs and profiles.
//!
//! ```no_run
//! use game_launcher::Profile;
//! let game = Profile::read("/opt/games/example.json")?;
//! let mut command = game.command()?;
//! command.env("WAYLAND_DISPLAY", "wayland-rrwl-demo");
//! let mut child = command.spawn()?;
//! child.wait()?;
//! # Ok::<(), std::io::Error>(())
//! ```

mod session;

pub use session::{Session, Start};

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
};

/// An existing executable and its literal argument vector. Relative program
/// paths are rejected to avoid resolving against a service's working directory.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Absolute path to an installed executable, wrapper or compatibility tool.
    pub program: PathBuf,
    /// Literal arguments after the program name. No shell expansion is applied.
    #[serde(default)]
    pub args: Vec<String>,
    /// Absolute working directory. An omitted value inherits the caller's directory.
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// Child-only overrides for the inherited environment.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

impl Profile {
    /// Create a profile for an executable. Validation occurs when calling
    /// [`Self::validate`] or building a [`Self::command`].
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: vec![],
            cwd: None,
            env: BTreeMap::new(),
        }
    }

    /// Parse a bounded local profile without executing it.
    pub fn read(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut data = Vec::new();
        file.take(65537).read_to_end(&mut data)?;
        if data.len() > 65536 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "launch profile exceeds 64 KiB",
            ));
        }
        let spec: Self = serde_json::from_slice(&data).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "invalid launch profile JSON")
        })?;
        spec.validate()?;
        Ok(spec)
    }

    /// Check local files and the shape of argv and environment overrides.
    pub fn validate(&self) -> io::Result<()> {
        let invalid = |msg: &'static str| io::Error::new(io::ErrorKind::InvalidInput, msg);
        if !self.program.is_absolute() || !self.program.is_file() {
            return Err(invalid("program must be an absolute path to a local file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if self.program.metadata()?.permissions().mode() & 0o111 == 0 {
                return Err(invalid("program is not executable"));
            }
        }
        if self
            .cwd
            .as_ref()
            .is_some_and(|p| !p.is_absolute() || !p.is_dir())
        {
            return Err(invalid("cwd must be an existing absolute directory"));
        }
        if self.args.iter().any(|s| s.contains('\0'))
            || self.env.iter().any(|(key, value)| {
                key.is_empty() || key.contains(['\0', '=']) || value.contains('\0')
            })
        {
            return Err(invalid("invalid launch arguments or environment"));
        }
        Ok(())
    }

    /// Build an ordinary command without changing the caller's environment.
    /// Use this method when an embedding launcher already owns process lifetimes.
    pub fn command(&self) -> io::Result<Command> {
        self.validate()?;
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args).envs(&self.env);
        if let Some(cwd) = &self.cwd {
            cmd.current_dir(cwd);
        }
        Ok(cmd)
    }
}
