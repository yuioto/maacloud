//! Temporary node profiles and display sockets are private even with a permissive umask.
use std::{fs::Permissions, os::unix::fs::PermissionsExt};

pub fn private() -> std::io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
}
