//! Compares two scans and names, in plain words, what grew or shrank.
//!
//! Starting at the drive root it keeps stepping into the subfolders that explain most of a
//! folder's growth, and reports the deepest folders that still explain it, with labels such as
//! "Windows Update downloads" or "Steam game: Cyberpunk 2077".

use std::collections::HashMap;

use serde::Serialize;

use crate::store::{ScanRow, Store};
use crate::util::path_key;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub path: String,
    pub label: String,
    pub hint: String,
    pub before: u64,
    pub after: u64,
    pub delta: i64,
    /// "folder", "file" or "newFile"
    pub kind: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    pub drive: String,
    pub from: ScanRow,
    pub to: ScanRow,
    /// Change in used space reported by Windows (includes places the scan cannot see).
    pub used_delta: i64,
    pub grew: Vec<Change>,
    pub shrank: Vec<Change>,
}

/// Growth smaller than this is not worth mentioning.
const MIN_CHANGE: i64 = 50 << 20;
const MIN_FILE_CHANGE: i64 = 256 << 20;
const MAX_ITEMS: usize = 8;

pub fn compare(store: &Store, from: &ScanRow, to: &ScanRow, labels: &Labeler) -> rusqlite::Result<Comparison> {
    let a = store.folders(from.id)?;
    let b = store.folders(to.id)?;
    let root = path_key(&format!("{}\\", to.drive));
    let mut grew = explain(&root, &a, &b, 1, labels);
    let mut shrank = explain(&root, &a, &b, -1, labels);

    let fa: HashMap<String, (String, u64)> =
        store.top_files(from.id)?.into_iter().map(|(p, s, _)| (path_key(&p), (p, s))).collect();
    for (path, size, modified) in store.top_files(to.id)? {
        let key = path_key(&path);
        let (before, kind) = match fa.get(&key) {
            Some((_, s)) => (*s, "file"),
            None if modified >= from.finished => (0, "newFile"),
            None => continue,
        };
        let delta = size as i64 - before as i64;
        // A file inside a folder that is already listed would show the same growth twice.
        let inside_listed = grew.iter().any(|c| c.kind == "folder" && crate::util::is_strictly_inside(&path, &c.path));
        if delta >= MIN_FILE_CHANGE && !inside_listed {
            let (name, hint) = labels.describe_file(&path);
            let label = format!("{name} (in {})", labels.place_of(&path));
            grew.push(Change { path, label, hint, before, after: size, delta, kind: kind.into() });
        }
    }
    grew.sort_by_key(|c| std::cmp::Reverse(c.delta));
    grew.truncate(MAX_ITEMS);
    shrank.sort_by_key(|x| x.delta);
    shrank.truncate(MAX_ITEMS);
    Ok(Comparison {
        drive: to.drive.clone(),
        from: from.clone(),
        to: to.clone(),
        used_delta: to.used() as i64 - from.used() as i64,
        grew,
        shrank,
    })
}

type FolderMap = HashMap<String, (String, u64, u64)>;

fn parent_key(key: &str) -> Option<String> {
    let trimmed = key.trim_end_matches('\\');
    let idx = trimmed.rfind('\\')?;
    if idx == 2 && trimmed.as_bytes().get(1) == Some(&b':') {
        Some(trimmed[..3].to_string())
    } else {
        Some(trimmed[..idx].to_string())
    }
}

/// Finds the deepest folders that explain growth (`sign` = 1) or shrinkage (`sign` = -1).
fn explain(root: &str, a: &FolderMap, b: &FolderMap, sign: i64, labels: &Labeler) -> Vec<Change> {
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    for key in a.keys().chain(b.keys()) {
        if key == root {
            continue;
        }
        if let Some(p) = parent_key(key) {
            let list = children.entry(p).or_default();
            if !list.contains(key) {
                list.push(key.clone());
            }
        }
    }
    let delta = |k: &str| -> i64 {
        let after = b.get(k).map_or(0, |v| v.1) as i64;
        let before = a.get(k).map_or(0, |v| v.1) as i64;
        (after - before) * sign
    };
    let mut out = Vec::new();
    let mut stack = vec![root.to_string()];
    while let Some(k) = stack.pop() {
        let d = delta(&k);
        let kids: Vec<&String> =
            children.get(&k).map(|v| v.iter().filter(|c| delta(c) >= MIN_CHANGE).collect()).unwrap_or_default();
        let sum: i64 = kids.iter().map(|c| delta(c)).sum();
        let is_root = k == root;
        if !kids.is_empty() && (is_root || sum as f64 >= 0.6 * d as f64) {
            stack.extend(kids.into_iter().cloned());
        } else if !is_root && d >= MIN_CHANGE {
            let path = b.get(&k).or_else(|| a.get(&k)).map(|v| v.0.clone()).unwrap_or_else(|| k.clone());
            let (label, hint) = labels.describe(&path);
            out.push(Change {
                path,
                label,
                hint,
                before: a.get(&k).map_or(0, |v| v.1),
                after: b.get(&k).map_or(0, |v| v.1),
                delta: d * sign,
                kind: "folder".into(),
            });
        }
    }
    out
}

/// Gives folders and files names people recognise.
pub struct Labeler {
    /// Install folder key -> program name, from the list of installed programs.
    programs: Vec<(String, String)>,
}

/// (pattern relative to the drive root, label, hint). `*` matches one folder; `{}` also captures it
/// for the label.
const KNOWN: &[(&str, &str, &str)] = &[
    ("windows/softwaredistribution", "Windows Update downloads", "Windows keeps update files here while it installs them. Disk Cleanup removes the leftovers."),
    ("windows/softwaredistribution/download", "Windows Update downloads", "Windows keeps update files here while it installs them. Disk Cleanup removes the leftovers."),
    ("windows/winsxs", "Windows component store", "Windows keeps parts needed for updates here. Explorer over-counts it. Only Windows' own cleanup should touch it."),
    ("windows/installer", "Program installer cache", "Programs need these files to repair, update or uninstall. Never delete them by hand."),
    ("windows/temp", "Windows temporary files", "Temporary files from Windows and installers. Disk Cleanup removes the old ones safely."),
    ("windows/logs", "Windows logs", "Records Windows keeps about updates and problems."),
    ("windows/logs/cbs", "Windows update logs (CBS)", "Logs of Windows updates. They sometimes grow very large when an update keeps failing."),
    ("windows/system32/driverstore", "Device driver store", "Copies of device drivers, including older graphics drivers."),
    ("windows/system32/driverstore/filerepository", "Device driver store", "Copies of device drivers, including older graphics drivers."),
    ("windows/livekernelreports", "Windows crash reports", "Reports Windows writes when a driver or the system hangs. Safe to clear with Disk Cleanup."),
    ("windows/minidump", "Crash dumps", "Small files Windows writes after a crash."),
    ("windows/servicing", "Windows servicing files", "Files Windows uses to install updates."),
    ("windows/system32", "Windows system files", "The core of Windows. Leave it alone."),
    ("windows/syswow64", "Windows system files (32-bit)", "The core of Windows. Leave it alone."),
    ("windows/serviceprofiles/networkservice/appdata/local/microsoft/windows/deliveryoptimization", "Delivery Optimization cache", "Update pieces Windows shares with other PCs. Disk Cleanup can clear it."),
    ("windows/serviceprofiles/localservice/appdata/local/temp", "Windows service temporary files", "Temporary files of Windows services. In 2026 crash dumps sometimes piled up here."),
    ("windows", "Windows", "The Windows system folder."),
    ("windows.old", "Previous Windows version", "A copy of your old Windows, kept so you can go back. Windows removes it after about 10 days."),
    ("$windows.~bt", "Windows upgrade files", "Temporary files from a Windows upgrade."),
    ("$windows.~ws", "Windows upgrade files", "Temporary files from a Windows upgrade."),
    ("$winreagent", "Windows recovery update files", "Temporary files from updating the recovery environment."),
    ("$recycle.bin", "Recycle Bin", "Files you deleted. Space comes back when the Recycle Bin is emptied."),
    ("system volume information", "Restore points and system data", "Windows keeps restore points here. Limit their space in System Protection; never delete them by hand."),
    ("programdata/microsoft/windows/wer", "Windows error reports", "Reports about app and system crashes. Safe to clear with Disk Cleanup."),
    ("programdata/microsoft/search", "Windows Search index", "The index that makes searching fast. If it is huge, rebuilding it in Settings shrinks it."),
    ("programdata/microsoft/windows/capabilityaccessmanager", "App permission records", "A 2026 Windows bug made a file here grow very large. The July 2026 update fixed it."),
    ("programdata/microsoft/windows defender", "Microsoft Defender", "Virus definitions and scan history."),
    ("programdata/package cache", "Installer package cache", "Installers kept so programs can repair or uninstall. Do not delete by hand."),
    ("programdata", "Shared app data", "Data that programs share between all users."),
    ("program files/windowsapps", "Microsoft Store apps", "Apps and games installed from the Microsoft Store."),
    ("program files (x86)/steam/steamapps/common/{}", "Steam game: {}", "A game installed with Steam. Uninstall it in Steam if you no longer play it."),
    ("program files/steam/steamapps/common/{}", "Steam game: {}", "A game installed with Steam. Uninstall it in Steam if you no longer play it."),
    ("program files (x86)/steam/steamapps/shadercache", "Steam shader cache", "Graphics data Steam games build to load faster. It rebuilds itself."),
    ("program files (x86)/steam/steamapps/downloading", "Steam downloads in progress", "Game updates Steam is downloading."),
    ("program files (x86)/steam/steamapps/workshop", "Steam Workshop items", "Mods and maps you subscribed to."),
    ("program files (x86)/steam/steamapps", "Steam games", "Games installed with Steam."),
    ("program files (x86)/steam", "Steam", "The Steam app and its games."),
    ("steamlibrary/steamapps/common/{}", "Steam game: {}", "A game installed with Steam."),
    ("steamlibrary", "Steam games", "Games installed with Steam."),
    ("program files/epic games/{}", "Epic game: {}", "A game installed with the Epic Games launcher."),
    ("xboxgames/{}", "Xbox game: {}", "A game installed with the Xbox app."),
    ("program files/{}", "Program: {}", "An installed program."),
    ("program files (x86)/{}", "Program: {}", "An installed program."),
    ("users/*/appdata/local/temp", "Your temporary files", "Files apps leave behind while they work. Old ones are safe to remove."),
    ("users/*/appdata/local/google/chrome", "Google Chrome data", "Your Chrome profile and its caches."),
    ("users/*/appdata/local/microsoft/edge", "Microsoft Edge data", "Your Edge profile and its caches."),
    ("users/*/appdata/local/mozilla", "Firefox cache", "Firefox's caches."),
    ("users/*/appdata/roaming/mozilla", "Firefox profile", "Your Firefox profile (bookmarks, passwords, history)."),
    ("users/*/appdata/local/bravesoftware", "Brave data", "Your Brave profile and its caches."),
    ("users/*/appdata/local/packages", "Microsoft Store app data", "Data saved by apps from the Microsoft Store."),
    ("users/*/appdata/local/packages/{}", "Store app data: {}", "Data saved by an app from the Microsoft Store."),
    ("users/*/appdata/local/nvidia/dxcache", "NVIDIA shader cache", "Graphics data games build to load faster. It rebuilds itself."),
    ("users/*/appdata/local/nvidia/glcache", "NVIDIA shader cache", "Graphics data games build to load faster. It rebuilds itself."),
    ("users/*/appdata/local/d3dscache", "DirectX shader cache", "Graphics data games build to load faster. It rebuilds itself."),
    ("users/*/appdata/local/docker", "Docker data", "Docker's virtual disk. It only grows; Docker can compact it."),
    ("users/*/appdata/local/wsl", "Linux (WSL) disks", "Virtual disks of Linux installed with WSL. They only grow; WSL can compact them."),
    ("users/*/appdata/roaming/apple computer/mobilesync", "iPhone backups", "Backups of an iPhone or iPad. Remove old ones in the Apple Devices app."),
    ("users/*/apple/mobilesync", "iPhone backups", "Backups of an iPhone or iPad. Remove old ones in the Apple Devices app."),
    ("users/*/appdata/local/microsoft/outlook", "Outlook mailbox copy", "Outlook's offline copy of your mail. Outlook can make it smaller."),
    ("users/*/appdata/local/microsoft/teams", "Microsoft Teams (classic) data", "Teams data and caches."),
    ("users/*/appdata/roaming/discord", "Discord data", "Discord's data and caches."),
    ("users/*/appdata/roaming/spotify", "Spotify", "Spotify's data."),
    ("users/*/appdata/local/spotify", "Spotify cache", "Music Spotify keeps to play faster, plus downloaded songs."),
    ("users/*/appdata/local/crashdumps", "App crash dumps", "Files apps write when they crash."),
    ("users/*/appdata/local/programs/{}", "Program: {}", "A program installed just for you."),
    ("users/*/appdata/local/npm-cache", "npm download cache", "Packages npm downloaded. They download again when needed."),
    ("users/*/appdata/roaming/npm-cache", "npm download cache", "Packages npm downloaded. They download again when needed."),
    ("users/*/appdata/local/pip", "Python pip cache", "Packages pip downloaded. They download again when needed."),
    ("users/*/appdata/local/android/sdk", "Android SDK", "Android development tools and emulator images."),
    ("users/*/appdata/local/ollama", "Ollama models", "AI models you downloaded with Ollama."),
    ("users/*/.ollama", "Ollama models", "AI models you downloaded with Ollama."),
    ("users/*/.cargo", "Rust (Cargo) files", "Rust packages and tools."),
    ("users/*/.rustup", "Rust toolchains", "Installed versions of the Rust compiler."),
    ("users/*/.gradle", "Gradle cache", "Java and Android build files. They download again when needed."),
    ("users/*/.m2", "Maven cache", "Java packages. They download again when needed."),
    ("users/*/.nuget", "NuGet packages", ".NET packages. They download again when needed."),
    ("users/*/.android", "Android emulator files", "Virtual phones for Android development."),
    ("users/*/.cache", "App caches", "Caches of developer tools."),
    ("users/*/appdata/local", "App data (local)", "Data and caches apps keep on this PC."),
    ("users/*/appdata/roaming", "App data (roaming)", "Settings and data apps keep for you."),
    ("users/*/appdata", "App data", "Data, settings and caches of your apps."),
    ("users/*/downloads", "Downloads", "Files you downloaded."),
    ("users/*/pictures", "Pictures", "Your photos and pictures."),
    ("users/*/videos", "Videos", "Your videos."),
    ("users/*/videos/captures", "Screen recordings", "Recordings made with Xbox Game Bar."),
    ("users/*/music", "Music", "Your music."),
    ("users/*/documents", "Documents", "Your documents."),
    ("users/*/desktop", "Desktop", "Files on your desktop."),
    ("users/{}", "User folder: {}", "Everything that belongs to this user."),
    ("users", "Users", "The folders of everyone who uses this PC."),
];

const KNOWN_FILES: &[(&str, &str, &str)] = &[
    ("hiberfil.sys", "Hibernation file", "Windows saves memory here to hibernate and to start faster."),
    ("pagefile.sys", "Page file", "Windows uses it as extra memory. Leave it to Windows."),
    ("swapfile.sys", "Swap file", "Windows uses it for apps. Leave it to Windows."),
    ("memory.dmp", "Crash dump", "Written when Windows crashed. Disk Cleanup can remove it."),
    ("capabilityaccessmanager.db-wal", "App permission records (Windows bug)", "A 2026 Windows bug made this file grow very large. Install Windows updates; the July 2026 update fixed it."),
    ("windows.edb", "Windows Search index", "If it is huge, rebuilding the index in Settings shrinks it."),
    ("ext4.vhdx", "Linux (WSL) disk", "A virtual disk that only grows. WSL can compact it."),
    ("docker_data.vhdx", "Docker disk", "A virtual disk that only grows. Docker can compact it."),
];

fn match_pattern(pattern: &str, segs: &[&str], orig: &[&str]) -> Option<Option<String>> {
    let pat: Vec<&str> = pattern.split('/').collect();
    if pat.len() != segs.len() {
        return None;
    }
    let mut capture = None;
    for (i, p) in pat.iter().enumerate() {
        match *p {
            "*" => {}
            "{}" => capture = Some(orig[i].to_string()),
            lit if lit == segs[i] => {}
            _ => return None,
        }
    }
    Some(capture)
}

impl Labeler {
    pub fn new(programs: &[crate::inventory::InstalledApp]) -> Self {
        let programs = programs
            .iter()
            .filter(|p| !p.install_location.is_empty())
            .map(|p| (path_key(&p.install_location), p.name.clone()))
            .collect();
        Labeler { programs }
    }

    pub fn empty() -> Self {
        Labeler { programs: Vec::new() }
    }

    /// A label and a one-line hint for a folder.
    pub fn describe(&self, path: &str) -> (String, String) {
        let key = path_key(path);
        if let Some((_, name)) = self.programs.iter().find(|(k, _)| *k == key) {
            return (format!("Program: {name}"), "An installed program.".into());
        }
        let orig_rel = rel_of(path);
        let rel = orig_rel.to_lowercase();
        let segs: Vec<&str> = rel.split('\\').filter(|s| !s.is_empty()).collect();
        let orig: Vec<&str> = orig_rel.split('\\').filter(|s| !s.is_empty()).collect();
        if segs.is_empty() {
            return (format!("Drive {}", &path[..2.min(path.len())]), String::new());
        }
        if let Some(found) = known_label(&segs, &orig) {
            return found;
        }
        let last = orig.last().copied().unwrap_or_default();
        if last.len() > 2 && last.starts_with('%') && last.ends_with('%') {
            return (
                format!("Misplaced folder {last}"),
                "An app made this by mistake: it used the name of a setting instead of the real folder. Look inside to see which app, before removing anything.".into(),
            );
        }
        if segs.contains(&"node_modules") {
            return ("Project packages (node_modules)".into(), "Packages a JavaScript project downloaded. npm install brings them back.".into());
        }
        // Name it after the nearest known parent.
        for cut in (1..segs.len()).rev() {
            if let Some((parent, _)) = known_label(&segs[..cut], &orig[..cut]) {
                let name = orig.last().copied().unwrap_or_default();
                return (format!("{name} (in {parent})"), String::new());
            }
            let parent_path = orig[..cut].join("\\");
            let parent_key = path_key(&format!("{}\\{}", &path[..2.min(path.len())], parent_path));
            if let Some((_, prog)) = self.programs.iter().find(|(k, _)| *k == parent_key) {
                let name = orig.last().copied().unwrap_or_default();
                return (format!("{name} (in {prog})"), String::new());
            }
        }
        (orig.last().copied().unwrap_or(path).to_string(), String::new())
    }

    pub fn describe_file(&self, path: &str) -> (String, String) {
        let name = path.rsplit('\\').next().unwrap_or(path);
        let lower = name.to_lowercase();
        if let Some((_, l, h)) = KNOWN_FILES.iter().find(|(f, _, _)| *f == lower) {
            return ((*l).into(), (*h).into());
        }
        if path.to_lowercase().contains(r"\system volume information\") && lower.starts_with('{') {
            return (
                "Restore point".into(),
                "A restore point Windows made. Limit how much space they use in System Protection; never delete them by hand.".into(),
            );
        }
        let hint = if lower.ends_with(".log") || lower.ends_with(".etl") {
            "A log file. When a log grows by gigabytes, the app writing it usually has a problem.".to_string()
        } else if lower.ends_with(".dmp") {
            "A crash dump. Apps write these when they crash.".to_string()
        } else {
            String::new()
        };
        (name.to_string(), hint)
    }

    /// Where a file is, in words: the label of its folder ("Downloads", "Python pip cache").
    pub fn place_of(&self, path: &str) -> String {
        let parent = path.rsplit_once('\\').map_or("", |(p, _)| p);
        let (label, _) = self.describe(parent);
        // "abc (in Your temporary files)" -> "Your temporary files"
        match label.rsplit_once(" (in ") {
            Some((_, inner)) => inner.trim_end_matches(')').to_string(),
            None => label,
        }
    }
}

fn known_label(segs: &[&str], orig: &[&str]) -> Option<(String, String)> {
    for (pat, label, hint) in KNOWN {
        if let Some(cap) = match_pattern(pat, segs, orig) {
            let label = match cap {
                Some(c) => label.replace("{}", &c),
                None => (*label).to_string(),
            };
            return Some((label, (*hint).to_string()));
        }
    }
    None
}

/// The path without its drive ("Users\Ann" for "C:\Users\Ann").
fn rel_of(path: &str) -> &str {
    let p = path.strip_prefix(r"\\?\").unwrap_or(path);
    if p.len() >= 2 && p.as_bytes()[1] == b':' { p[2..].trim_start_matches('\\') } else { p }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        let l = Labeler::empty();
        assert_eq!(l.describe(r"C:\Windows\SoftwareDistribution").0, "Windows Update downloads");
        assert_eq!(l.describe(r"C:\Program Files (x86)\Steam\steamapps\common\Portal 2").0, "Steam game: Portal 2");
        assert_eq!(l.describe(r"C:\Users\Ann\AppData\Local\Temp").0, "Your temporary files");
        assert_eq!(l.describe(r"C:\Users\Ann\AppData\Local\Temp\abc").0, "abc (in Your temporary files)");
        assert_eq!(l.describe(r"C:\Users\Ann").0, "User folder: Ann");
        assert_eq!(l.describe_file(r"C:\hiberfil.sys").0, "Hibernation file");
        assert_eq!(l.describe_file(r"C:\Users\Ann\Downloads\a.zip").0, "a.zip");
        assert_eq!(l.describe_file(r"C:\System Volume Information\{64f0a31b}{3808876b}").0, "Restore point");
        assert_eq!(l.place_of(r"C:\Users\Ann\Downloads\a.zip"), "Downloads");
        assert_eq!(l.place_of(r"C:\Users\Ann\Downloads\x\a.zip"), "Downloads");
    }

    #[test]
    fn parents() {
        assert_eq!(parent_key(r"c:\users").as_deref(), Some(r"c:\"));
        assert_eq!(parent_key(r"c:\users\ann").as_deref(), Some(r"c:\users"));
        assert_eq!(parent_key(r"c:\"), None);
    }

    #[test]
    fn explains_growth_down_to_the_folder_that_grew() {
        let mk = |v: &[(&str, u64)]| -> FolderMap {
            v.iter().map(|(p, s)| (path_key(p), (p.to_string(), *s, 1))).collect()
        };
        let gb = 1u64 << 30;
        let a = mk(&[(r"C:\", 50 * gb), (r"C:\Users", 20 * gb), (r"C:\Users\Ann", 20 * gb), (r"C:\Users\Ann\Videos", 5 * gb), (r"C:\Windows", 30 * gb)]);
        let b = mk(&[(r"C:\", 58 * gb), (r"C:\Users", 28 * gb), (r"C:\Users\Ann", 28 * gb), (r"C:\Users\Ann\Videos", 13 * gb), (r"C:\Windows", 30 * gb)]);
        let out = explain(r"c:\", &a, &b, 1, &Labeler::empty());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].path, r"C:\Users\Ann\Videos");
        assert_eq!(out[0].delta, 8 * gb as i64);
        assert!(explain(r"c:\", &a, &b, -1, &Labeler::empty()).is_empty());
    }
}
