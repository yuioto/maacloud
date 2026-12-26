//! Optional local end-to-end tests. See docs/testing.md for prerequisites.

#[path = "system/adb.rs"]
mod adb;
#[path = "system/browser.rs"]
mod browser;
#[path = "support/chrome.rs"]
mod chrome;
#[path = "system/delegation.rs"]
mod delegation;
#[path = "system/desktop.rs"]
mod desktop;
#[path = "support/dir.rs"]
mod dir;
#[path = "system/engines.rs"]
mod engines;
#[path = "system/fleet.rs"]
mod fleet;
#[path = "system/hosted.rs"]
mod hosted;
#[path = "system/installed.rs"]
mod installed;
#[path = "system/kubernetes.rs"]
mod kubernetes;
#[path = "system/mcp.rs"]
mod mcp;
#[path = "system/network.rs"]
mod network;
#[path = "system/orphan.rs"]
mod orphan;
#[path = "system/recovery.rs"]
mod recovery;
#[path = "system/responder.rs"]
mod responder;
#[path = "system/seat.rs"]
mod seat;
#[path = "system/service.rs"]
mod service;
#[path = "system/standalone.rs"]
mod standalone;
#[path = "support/xwayland.rs"]
mod xwayland;
