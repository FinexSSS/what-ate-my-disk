//! User settings, shared by the app and the background agent (a small JSON file).

use serde::{Deserialize, Serialize};

use crate::util::data_dir;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Check the drives every day in the background (starts the agent with Windows).
    pub watch: bool,
    /// Show the small desktop widget.
    pub widget: bool,
    /// Keep the widget above other windows.
    pub widget_on_top: bool,
    /// Widget position in screen pixels; None places it at the top right.
    pub widget_pos: Option<(i32, i32)>,
    pub notifications: bool,
    /// No notifications from this hour until `quiet_until` (24-hour clock).
    pub quiet_from: u8,
    pub quiet_until: u8,
    /// "normal", "large" or "larger"
    pub text_size: String,
    /// "system", "light" or "dark"
    pub theme: String,
    /// Show treemap-style details and file paths for experienced users.
    pub expert: bool,
    /// Drives to leave out of daily checks ("D:").
    pub skip_drives: Vec<String>,
    /// "What's taking space here?" in File Explorer's right-click menu.
    pub explorer_menu: bool,
    /// Once a week, clean the safe caches automatically (only those preselected as safe; apps
    /// that are open are skipped).
    pub auto_clean: bool,
    /// Ask GitHub for a newer version when the app opens (at most once a day).
    pub auto_update_check: bool,
    pub first_run_done: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            watch: false,
            widget: false,
            widget_on_top: false,
            widget_pos: None,
            notifications: true,
            quiet_from: 22,
            quiet_until: 8,
            text_size: "normal".into(),
            theme: "system".into(),
            expert: false,
            skip_drives: Vec::new(),
            explorer_menu: false,
            auto_clean: false,
            auto_update_check: false,
            first_run_done: false,
        }
    }
}

fn path() -> std::path::PathBuf {
    data_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Settings {
        std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let tmp = path().with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, path())
    }

    pub fn modified() -> Option<std::time::SystemTime> {
        std::fs::metadata(path()).and_then(|m| m.modified()).ok()
    }

    /// True during quiet hours (local time).
    pub fn is_quiet_now(&self) -> bool {
        let h = local_hour();
        let (a, b) = (self.quiet_from as u32, self.quiet_until as u32);
        if a == b { false } else if a < b { h >= a && h < b } else { h >= a || h < b }
    }
}

pub fn local_hour() -> u32 {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: plain out-parameter.
    let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    t.wHour as u32
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "WhatAteMyDisk";

/// Starts (or stops starting) the background agent when the user signs in.
pub fn set_autostart(agent: Option<&std::path::Path>) -> bool {
    use crate::reg::{HKEY_CURRENT_USER, delete_value, set_string};
    match agent {
        Some(p) => set_string(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, &format!("\"{}\" --background", p.display())),
        None => {
            delete_value(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
            true
        }
    }
}

pub fn autostart_enabled() -> bool {
    crate::reg::Key::open(crate::reg::HKEY_CURRENT_USER, RUN_KEY).is_some_and(|k| k.string(RUN_VALUE).is_some())
}

const MENU_KEYS: [&str; 2] = [r"Software\Classes\Directory\shell\WhatAteMyDisk", r"Software\Classes\Drive\shell\WhatAteMyDisk"];

/// Adds or removes "What's taking space here?" in File Explorer's right-click menu (for the
/// current user only; on Windows 11 it appears under "Show more options").
pub fn set_explorer_menu(app: Option<&std::path::Path>) -> bool {
    use crate::reg::{HKEY_CURRENT_USER, create_with_strings, delete_tree};
    for key in MENU_KEYS {
        delete_tree(HKEY_CURRENT_USER, key);
    }
    let Some(exe) = app else { return true };
    let exe = exe.display().to_string();
    MENU_KEYS.iter().all(|key| {
        create_with_strings(HKEY_CURRENT_USER, key, &[("MUIVerb", "What's taking space here?"), ("Icon", &format!("\"{exe}\",0"))])
            && create_with_strings(HKEY_CURRENT_USER, &format!(r"{key}\command"), &[("", &format!("\"{exe}\" --explore \"%V\""))])
    })
}
