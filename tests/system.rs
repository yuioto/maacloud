//! Optional local end-to-end tests. See docs/testing.md for prerequisites.

#[path = "system/adb.rs"]
mod adb;
#[path = "system/engines.rs"]
mod engines;
#[path = "system/hosted.rs"]
mod hosted;
#[path = "system/installed.rs"]
mod installed;
#[path = "system/network.rs"]
mod network;
#[path = "system/orphan.rs"]
mod orphan;
#[path = "system/service.rs"]
mod service;
#[path = "system/standalone.rs"]
mod standalone;
