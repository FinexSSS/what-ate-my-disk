//! What is on this PC: installed programs, Microsoft Store apps, running programs and command-line
//! tools. Cleanup suggestions are only shown for things this PC actually has.

use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use crate::reg::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, Key};
use crate::util::{env_path, wide};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    /// Registry key name or Store package full name.
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub install_location: String,
    /// Size the installer reported, in bytes (often missing or out of date).
    pub reported_size: u64,
    /// "program" or "store"
    pub source: String,
    /// Store package name (for example "Microsoft.BingNews"); empty for programs.
    pub package_name: String,
    /// Set when this is a preinstalled extra that most people can remove.
    pub removable_extra: Option<String>,
}

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const STORE_PACKAGES: &str =
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

/// Programs from the three Uninstall registry views, plus the current user's Store apps.
pub fn installed_apps() -> Vec<InstalledApp> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let views: [(Option<Key>, &str); 3] = [
        (Key::open(HKEY_LOCAL_MACHINE, UNINSTALL), "machine"),
        (Key::open_32(HKEY_LOCAL_MACHINE, UNINSTALL), "machine32"),
        (Key::open(HKEY_CURRENT_USER, UNINSTALL), "user"),
    ];
    for (key, _) in views.iter() {
        let Some(key) = key else { continue };
        for sub in key.subkeys() {
            let Some(k) = key.open_sub(&sub) else { continue };
            let Some(name) = k.string("DisplayName").filter(|n| !n.trim().is_empty()) else { continue };
            if k.dword("SystemComponent") == Some(1) || k.string("ParentKeyName").is_some() {
                continue;
            }
            let version = k.string("DisplayVersion").unwrap_or_default();
            if !seen.insert((name.to_lowercase(), version.clone())) {
                continue;
            }
            let removable_extra = trial_hint(&name);
            out.push(InstalledApp {
                id: sub,
                publisher: k.string("Publisher").unwrap_or_default(),
                version,
                install_location: k.string("InstallLocation").unwrap_or_default().trim_matches('"').trim_end_matches('\\').to_string(),
                reported_size: k.dword("EstimatedSize").map_or(0, |kb| kb as u64 * 1024),
                source: "program".into(),
                package_name: String::new(),
                removable_extra,
                name,
            });
        }
    }
    out.extend(store_apps());
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Store packages that are frameworks or system parts, never shown.
fn is_framework(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "Microsoft.VCLibs",
        "Microsoft.NET.",
        "Microsoft.UI.Xaml",
        "Microsoft.WindowsAppRuntime",
        "Microsoft.Services.Store",
        "Microsoft.DirectX",
        "Microsoft.Advertising",
        "Microsoft.Windows.",
        "Microsoft.AAD.",
        "Microsoft.AccountsControl",
        "Microsoft.LockApp",
        "Microsoft.ECApp",
        "Microsoft.CredDialogHost",
        "Microsoft.AsyncTextService",
        "Microsoft.BioEnrollment",
        "MicrosoftWindows.",
        "windows.",
        "Windows.",
        "NcsiUwpApp",
        "Microsoft.Win32WebViewHost",
        "Microsoft.MicrosoftEdgeDevToolsClient",
        "c5e2524a-ea46-4f67-841f-6a9465d9d515",
        "1527c705-839a-4832-9118-54d4Bd6a0c89",
        "E2A4F912-2574-4A75-9BB0-0D023378592B",
        "F46D4000-FD22-4DB4-AC8E-4E1DDDE828FE",
        "Microsoft.XboxGameCallableUI",
        "Microsoft.Wallet",
    ];
    PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Preinstalled Store apps that most people can remove and reinstall later from the Store.
/// (package name, friendly name)
pub const REMOVABLE_STORE_EXTRAS: &[(&str, &str)] = &[
    ("Microsoft.BingNews", "News"),
    ("Microsoft.BingWeather", "Weather"),
    ("Microsoft.BingSearch", "Bing Search"),
    ("Microsoft.GetHelp", "Get Help"),
    ("Microsoft.Getstarted", "Tips"),
    ("Microsoft.MicrosoftSolitaireCollection", "Solitaire Collection"),
    ("Microsoft.MicrosoftOfficeHub", "Microsoft 365 (Office) hub"),
    ("Microsoft.People", "People"),
    ("Microsoft.WindowsFeedbackHub", "Feedback Hub"),
    ("Microsoft.ZuneVideo", "Movies & TV"),
    ("Microsoft.MixedReality.Portal", "Mixed Reality Portal"),
    ("Microsoft.Microsoft3DViewer", "3D Viewer"),
    ("Microsoft.Print3D", "Print 3D"),
    ("Microsoft.3DBuilder", "3D Builder"),
    ("Microsoft.SkypeApp", "Skype"),
    ("Microsoft.PowerAutomateDesktop", "Power Automate"),
    ("Clipchamp.Clipchamp", "Clipchamp video editor"),
    ("MicrosoftCorporationII.MicrosoftFamily", "Microsoft Family"),
    ("Microsoft.549981C3F5F10", "Cortana"),
    ("Microsoft.WindowsMaps", "Maps"),
    ("Microsoft.Windows.DevHome", "Dev Home"),
    ("Microsoft.MicrosoftJournal", "Journal"),
    ("Microsoft.Todos", "Microsoft To Do"),
    ("king.com.CandyCrushSaga", "Candy Crush Saga"),
    ("king.com.CandyCrushSodaSaga", "Candy Crush Soda Saga"),
    ("king.com.BubbleWitch3Saga", "Bubble Witch 3 Saga"),
    ("Disney.37853FC22B2CE", "Disney+"),
    ("BytedancePte.Ltd.TikTok", "TikTok"),
    ("Facebook.Facebook", "Facebook"),
    ("FACEBOOK.317180B0BB486", "Messenger"),
    ("Facebook.InstagramBeta", "Instagram"),
    ("7EE7776C.LinkedInforWindows", "LinkedIn"),
    ("AmazonVideo.PrimeVideo", "Prime Video"),
    ("5A894077.McAfeeSecurity", "McAfee Security (trial)"),
];

fn store_extra(package_name: &str) -> Option<&'static str> {
    REMOVABLE_STORE_EXTRAS.iter().find(|(p, _)| p.eq_ignore_ascii_case(package_name)).map(|(_, n)| *n)
}

/// Trial programs that PC makers preinstall.
fn trial_hint(name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    const TRIALS: &[&str] = &["mcafee", "norton security", "norton 360", "wildtangent", "expressvpn", "booking.com", "avast free", "avg antivirus", "dropbox promotion"];
    TRIALS
        .iter()
        .any(|t| lower.contains(t))
        .then(|| "Often preinstalled as a trial. If you do not use it, uninstall it from Windows Settings.".to_string())
}

fn store_apps() -> Vec<InstalledApp> {
    let Some(root) = Key::open(HKEY_CURRENT_USER, STORE_PACKAGES) else { return Vec::new() };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for full in root.subkeys() {
        let package_name = full.split('_').next().unwrap_or(&full).to_string();
        if is_framework(&package_name) || full.contains("_neutral_~_") || !seen.insert(package_name.to_lowercase()) {
            continue;
        }
        let Some(k) = root.open_sub(&full) else { continue };
        let raw = k.string("DisplayName").unwrap_or_default();
        let mut name = resolve_indirect(&raw).unwrap_or(raw);
        if name.is_empty() || name.starts_with("@{") || name.starts_with("ms-resource:") {
            name = package_name.rsplit('.').next().unwrap_or(&package_name).to_string();
        }
        let extra = store_extra(&package_name);
        if let Some(friendly) = extra {
            name = friendly.to_string();
        }
        let version = full.split('_').nth(1).unwrap_or_default().to_string();
        out.push(InstalledApp {
            id: full.clone(),
            name,
            publisher: String::new(),
            version,
            install_location: k.string("PackageRootFolder").unwrap_or_default(),
            reported_size: 0,
            source: "store".into(),
            package_name,
            removable_extra: extra.map(|_| "Came with Windows. You can reinstall it from the Microsoft Store any time.".to_string()),
        });
    }
    out
}

fn resolve_indirect(s: &str) -> Option<String> {
    use windows_sys::Win32::UI::Shell::SHLoadIndirectString;
    if !s.starts_with('@') {
        return None;
    }
    let src = wide(s);
    let mut buf = [0u16; 512];
    // SAFETY: buffer length passed in characters.
    let hr = unsafe { SHLoadIndirectString(src.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, std::ptr::null()) };
    (hr >= 0).then(|| crate::util::from_wide(&buf)).filter(|v| !v.is_empty())
}

/// Lower-case executable names of every running process ("chrome.exe").
pub fn running_processes() -> HashSet<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let mut out = HashSet::new();
    // SAFETY: the snapshot handle is closed below.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return out;
    }
    let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut ok = unsafe { Process32FirstW(snap, &mut e) };
    while ok != 0 {
        out.insert(crate::util::from_wide(&e.szExeFile).to_lowercase());
        ok = unsafe { Process32NextW(snap, &mut e) };
    }
    unsafe { CloseHandle(snap) };
    out
}

/// True when any of `names` ("chrome.exe" or "Google Chrome") is running.
pub fn which_running<'a>(names: &'a [String], running: &HashSet<String>) -> Vec<&'a str> {
    names
        .iter()
        .filter(|n| {
            let l = n.to_lowercase();
            l.ends_with(".exe") && running.contains(&l)
        })
        .map(|s| s.as_str())
        .collect()
}

/// True when a command such as "npm" or "cargo" can be found on PATH.
pub fn executable_available(name: &str) -> bool {
    let Some(path) = env_path("PATH") else { return false };
    let exts = ["", ".exe", ".cmd", ".bat"];
    std::env::split_paths(&path).any(|dir| exts.iter().any(|e| Path::new(&dir).join(format!("{name}{e}")).is_file()))
}

#[derive(Default)]
pub struct Facts {
    pub apps: Vec<InstalledApp>,
    pub running: HashSet<String>,
}

impl Facts {
    pub fn gather() -> Self {
        Facts { apps: installed_apps(), running: running_processes() }
    }

    /// Matches rule identifiers such as "Google Chrome" or "MSTeams" against installed apps.
    pub fn has_app(&self, identifiers: &[String]) -> bool {
        identifiers.iter().any(|id| {
            let id = id.to_lowercase();
            self.apps.iter().any(|a| {
                let name = a.name.to_lowercase();
                name == id || name.starts_with(&format!("{id} ")) || a.package_name.to_lowercase() == id
            })
        })
    }
}
