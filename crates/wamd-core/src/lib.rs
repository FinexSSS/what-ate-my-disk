//! What Ate My Disk: scanning, history, plain-language explanations and safe cleanup for Windows.
//!
//! Cleanup rule files and their English texts come from MangoDisk
//! (https://github.com/harry0703/MangoDisk), GPL-3.0-only. See NOTICE.md.

#![cfg(windows)]

pub mod categories;
pub mod cleanup;
pub mod delete;
pub mod drives;
pub mod duplicates;
pub mod explain;
pub mod forecast;
pub mod helper;
pub mod inventory;
pub mod reg;
pub mod rules;
pub mod scan;
pub mod settings;
pub mod store;
pub mod system_items;
pub mod util;

/// Window class of the background agent, so the app can find it and send it messages.
pub const AGENT_WINDOW_CLASS: &str = "WhatAteMyDiskAgent";
/// Messages the app sends the agent (WM_APP + n).
pub const MSG_RELOAD_SETTINGS: u32 = 0x8000 + 1;
pub const MSG_SCAN_NOW: u32 = 0x8000 + 2;
pub const MSG_SCAN_FINISHED: u32 = 0x8000 + 3;
