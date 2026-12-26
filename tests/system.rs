//! Optional local end-to-end tests. See docs/testing.md for prerequisites.

#[path = "system/adb.rs"]
mod adb;
#[path = "system/engines.rs"]
mod engines;
#[path = "system/network.rs"]
mod network;
#[path = "system/service.rs"]
mod service;
