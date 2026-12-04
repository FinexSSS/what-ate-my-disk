//! Builds the list of things that can go on this PC, and removes the ones the user picked.
//!
//! Groups:
//! * "safe": caches that rebuild themselves; preselected.
//! * "check": things to look at first (Recycle Bin, old installers, big old files, project
//!   build folders, caches that download again); never preselected.
//! * Windows' own space is handled separately by [`crate::system_items`] and the helper.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rayon::prelude::*;
use serde::Serialize;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT,
};

use crate::delete::{Boundary, Outcome, delete_matching, protected_reason, recycle};
use crate::inventory::Facts;
use crate::rules::{self, catalog};
use crate::scan::{FLAG_LINK, ScanTree, read_dir};
use crate::system_items::{empty_recycle_bin, recycle_bin_size};
use crate::util::{KnownFolder, cloud_roots, data_dir, env_path, is_same_or_inside, known_folder, now_unix};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub modified: i64,
    /// Preselected inside the item.
    pub selected: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub id: String,
    /// "safe" or "check"
    pub group: String,
    pub category: String,
    pub title: String,
    pub description: String,
    /// What happens when it goes.
    pub impact: String,
    /// How to get it back.
    pub restore: String,
    pub size: u64,
    pub files: u64,
    pub selected: bool,
    /// "delete" (rebuildable cache), "recycle" (to the Recycle Bin), "empty-bin", "delete-project"
    pub method: String,
    /// Apps that must be closed first.
    pub needs_close: Vec<String>,
    /// Individual files or folders the user can pick from.
    pub entries: Vec<Entry>,
    pub references: Vec<String>,
    /// Drives the space is on ("C:"), so the list can be shown for one drive.
    pub drives: Vec<String>,
}

/// "C:" for a path on a drive.
fn drive_of(path: &str) -> Option<String> {
    let p = path.strip_prefix(r"\\?\").unwrap_or(path);
    (p.len() >= 2 && p.as_bytes()[1] == b':').then(|| p[..2].to_uppercase())
}

fn drives_of<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut d: Vec<String> = paths.filter_map(drive_of).collect();
    d.sort();
    d.dedup();
    d
}

const MIN_ITEM: u64 = 1 << 20;

/// Caches that games and apps rebuild within hours. Clearing them frees space only briefly and
/// can make games stutter while they rebuild, so they are listed but never ticked for the user.
const REGROWS_QUICKLY: &[&str] = &["system.directx-shader-cache"];

pub fn friendly_process(exe: &str) -> String {
    let l = exe.to_lowercase();
    let name = match l.as_str() {
        "chrome.exe" => "Google Chrome",
        "msedge.exe" => "Microsoft Edge",
        "firefox.exe" => "Firefox",
        "brave.exe" => "Brave",
        "opera.exe" => "Opera",
        "vivaldi.exe" => "Vivaldi",
        "steam.exe" | "steamwebhelper.exe" => "Steam",
        "discord.exe" => "Discord",
        "ms-teams.exe" | "teams.exe" => "Microsoft Teams",
        "spotify.exe" => "Spotify",
        "code.exe" => "Visual Studio Code",
        "slack.exe" => "Slack",
        "zoom.exe" => "Zoom",
        "telegram.exe" => "Telegram",
        "whatsapp.exe" | "whatsapp.root.exe" => "WhatsApp",
        "notion.exe" => "Notion",
        "obs64.exe" => "OBS Studio",
        "postman.exe" => "Postman",
        "signal.exe" => "Signal",
        _ => return exe.trim_end_matches(".exe").trim_end_matches(".EXE").to_string(),
    };
    name.to_string()
}

/// Everything that can be cleaned on this PC. Scanned drives (`trees`) add big old files and
/// project build folders.
pub fn plan(facts: &Facts, trees: &[&ScanTree]) -> Vec<PlanItem> {
    let mut items: Vec<PlanItem> = catalog()
        .par_iter()
        .filter_map(|rule| {
            let roots = rules::expand_roots(rule);
            if !rules::applies(rule, &roots, facts) {
                return None;
            }
            let (size, files) = rules::measure(rule, &roots);
            if size < MIN_ITEM {
                return None;
            }
            let mut text = rules::text(&rule.id);
            let regrows = REGROWS_QUICKLY.contains(&rule.id.as_str());
            if regrows {
                text.impact = format!(
                    "{} Games build this again the next time you play, often within hours, so the space comes back only briefly. Clear it when a game was removed or graphics glitch.",
                    text.impact
                );
            }
            let safe = rule.risk == "safe" && !regrows;
            let recommended = rule.default_selected || rule.recommended_selected == Some(true);
            let needs_close: Vec<String> =
                rules::blocking_processes(rule, facts).into_iter().map(friendly_process).collect::<Vec<_>>();
            let mut needs_close = needs_close;
            needs_close.dedup();
            Some(PlanItem {
                id: format!("rule:{}", rule.id),
                group: if safe { "safe" } else { "check" }.into(),
                category: rules::category_label(&rule.category).into(),
                title: text.name,
                description: text.description,
                impact: text.impact,
                restore: if safe {
                    "Nothing you need is lost. Caches are rebuilt automatically when needed.".into()
                } else {
                    "It is downloaded or rebuilt again when the app needs it, which can take a little time.".into()
                },
                size,
                files,
                selected: safe && recommended,
                method: "delete".into(),
                needs_close,
                entries: Vec::new(),
                references: rule.verification.references.clone(),
                drives: drives_of(roots.iter().map(|r| r.to_str().unwrap_or_default())),
            })
        })
        .collect();

    for d in crate::drives::list_drives() {
        let letter = d.letter.clone();
        let (bin, bin_items) = recycle_bin_size(Some(&d.root));
        if bin < MIN_ITEM {
            continue;
        }
        items.push(PlanItem {
            id: format!("recycle-bin:{letter}"),
            group: "check".into(),
            category: "Your files".into(),
            title: format!("Recycle Bin on {letter}"),
            description: format!("{bin_items} files and folders you deleted before. They still take up space."),
            impact: "Emptying the Recycle Bin removes them for good.".into(),
            restore: "Cannot be undone. Open the Recycle Bin first if you are not sure.".into(),
            size: bin,
            files: bin_items,
            selected: false,
            method: "empty-bin".into(),
            needs_close: Vec::new(),
            entries: Vec::new(),
            references: Vec::new(),
            drives: vec![letter.clone()],
        });
    }

    if let Some(item) = old_downloads() {
        items.push(item);
    }
    for tree in trees {
        if let Some(item) = cloud_local_copies(tree) {
            items.push(item);
        }
        if let Some(item) = big_old_files(tree) {
            items.push(item);
        }
        if let Some(item) = project_folders(tree) {
            items.push(item);
        }
    }
    for item in items.iter_mut().filter(|i| i.drives.is_empty()) {
        item.drives = drives_of(item.entries.iter().map(|e| e.path.as_str()));
    }
    items.sort_by(|a, b| a.group.cmp(&b.group).reverse().then(b.size.cmp(&a.size)));
    items
}

const INSTALLER_EXTS: &[&str] =
    &["exe", "msi", "msix", "msixbundle", "appx", "appxbundle", "iso", "img", "zip", "7z", "rar", "tar", "gz", "apk"];
const CLOUD_ATTRS: u32 = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_OFFLINE;

fn old_downloads() -> Option<PlanItem> {
    let dl = known_folder(KnownFolder::Downloads)?;
    if cloud_roots().iter().any(|c| is_same_or_inside(&dl.to_string_lossy(), &c.to_string_lossy())) {
        return None;
    }
    let cutoff = now_unix() - 30 * 86_400;
    let mut entries = Vec::new();
    let mut stack = vec![(dl.clone(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(list) = read_dir(&dir) else { continue };
        for e in list {
            if e.attrs & (FILE_ATTRIBUTE_REPARSE_POINT | CLOUD_ATTRS) != 0 {
                continue;
            }
            let p = dir.join(&e.name);
            if e.attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
                if depth < 1 {
                    stack.push((p, depth + 1));
                }
                continue;
            }
            let ext = e.name.rsplit_once('.').map(|(_, x)| x.to_lowercase()).unwrap_or_default();
            if INSTALLER_EXTS.contains(&ext.as_str()) && e.modified > 0 && e.modified < cutoff && e.alloc >= MIN_ITEM {
                entries.push(Entry { path: p.to_string_lossy().to_string(), size: e.alloc, modified: e.modified, selected: true });
            }
        }
    }
    if entries.is_empty() {
        return None;
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.size));
    let size = entries.iter().map(|e| e.size).sum();
    Some(PlanItem {
        id: "old-downloads".into(),
        group: "check".into(),
        category: "Your files".into(),
        title: "Old installers and archives in Downloads".into(),
        description: "Setup files, disk images and ZIP files you downloaded more than a month ago. Once a program is installed or a ZIP is unpacked, these are usually no longer needed.".into(),
        impact: "They go to the Recycle Bin.".into(),
        restore: "Restore them from the Recycle Bin until it is emptied.".into(),
        size,
        files: entries.len() as u64,
        selected: false,
        method: "recycle".into(),
        needs_close: Vec::new(),
        drives: Vec::new(),
        entries,
        references: Vec::new(),
    })
}

const SKIP_BIG_EXTS: &[&str] = &["vhdx", "vhd", "vmdk", "pst", "ost", "edb", "sys", "dat", "db"];

fn big_old_files(tree: &ScanTree) -> Option<PlanItem> {
    let home = env_path("USERPROFILE")?.to_string_lossy().to_string();
    let appdata = env_path("APPDATA").map(|p| p.to_string_lossy().to_string());
    let local = env_path("LOCALAPPDATA").map(|p| p.to_string_lossy().to_string());
    let clouds: Vec<String> = cloud_roots().iter().map(|c| c.to_string_lossy().to_string()).collect();
    let on_system = tree.root.to_uppercase().starts_with(&crate::util::system_drive());
    let cutoff = now_unix() - 180 * 86_400;
    let mut entries = Vec::new();
    for (path, item) in &tree.top_files {
        if item.alloc < 500 << 20 || item.modified <= 0 || item.modified > cutoff || item.attrs & CLOUD_ATTRS != 0 {
            continue;
        }
        let ext = path.rsplit_once('.').map(|(_, x)| x.to_lowercase()).unwrap_or_default();
        if SKIP_BIG_EXTS.contains(&ext.as_str()) {
            continue;
        }
        // Never offer files of Windows, programs, games, app data or code projects. Outside the
        // user's own folder, only the kinds of files people keep themselves are offered.
        let in_user_area = !crate::duplicates::in_app_folder(path)
            && if on_system {
                is_same_or_inside(path, &home)
                    && !appdata.as_ref().is_some_and(|a| is_same_or_inside(path, a))
                    && !local.as_ref().is_some_and(|a| is_same_or_inside(path, a))
            } else {
                protected_reason(path).is_none() && crate::duplicates::is_personal_type(path)
            };
        if !in_user_area || clouds.iter().any(|c| is_same_or_inside(path, c)) {
            continue;
        }
        entries.push(Entry { path: path.clone(), size: item.alloc, modified: item.modified, selected: false });
        if entries.len() >= 60 {
            break;
        }
    }
    if entries.is_empty() {
        return None;
    }
    let size = entries.iter().map(|e| e.size).sum();
    Some(PlanItem {
        id: format!("big-files:{}", tree.root.trim_end_matches('\\')),
        group: "check".into(),
        category: "Your files".into(),
        title: "Big files you have not changed in 6 months".into(),
        description: "Large videos, disk images and other files that have not been changed for a long time. Look through them: keep what matters to you.".into(),
        impact: "The ones you pick go to the Recycle Bin.".into(),
        restore: "Restore them from the Recycle Bin until it is emptied.".into(),
        size,
        files: entries.len() as u64,
        selected: false,
        method: "recycle".into(),
        needs_close: Vec::new(),
        drives: Vec::new(),
        entries,
        references: Vec::new(),
    })
}

/// Big files in OneDrive (or another cloud folder) that are also stored on this PC. Making them
/// "online only" frees the space and keeps them in the cloud.
fn cloud_local_copies(tree: &ScanTree) -> Option<PlanItem> {
    let onedrive: Vec<String> = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
        .iter()
        .filter_map(|v| env_path(v))
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    if onedrive.is_empty() {
        return None;
    }
    let mut entries: Vec<Entry> = tree
        .top_files
        .iter()
        .filter(|(path, item)| {
            item.alloc >= 100 << 20
                && item.attrs & CLOUD_ATTRS == 0
                && onedrive.iter().any(|r| crate::util::is_strictly_inside(path, r))
        })
        .map(|(path, item)| Entry { path: path.clone(), size: item.alloc, modified: item.modified, selected: false })
        .collect();
    if entries.is_empty() {
        return None;
    }
    entries.truncate(60);
    let size = entries.iter().map(|e| e.size).sum();
    Some(PlanItem {
        id: format!("online-only:{}", tree.root.trim_end_matches('\\')),
        group: "check".into(),
        category: "Your files".into(),
        title: "OneDrive files you can keep online only".into(),
        description: "Big files in your OneDrive folder that are also stored on this PC. Making them online-only frees the space here; they stay safe in OneDrive and download again when you open them.".into(),
        impact: "The copy on this PC is removed. The file stays in OneDrive and in the folder, with a cloud icon.".into(),
        restore: "Right-click the file in File Explorer and choose \"Always keep on this device\".".into(),
        size,
        files: entries.len() as u64,
        selected: false,
        method: "online-only".into(),
        needs_close: Vec::new(),
        drives: Vec::new(),
        entries,
        references: vec!["https://learn.microsoft.com/en-us/onedrive/files-on-demand-windows".into()],
    })
}

fn project_folders(tree: &ScanTree) -> Option<PlanItem> {
    let mut entries = Vec::new();
    for (id, n) in tree.nodes.iter().enumerate() {
        let name = n.name.to_lowercase();
        if n.flags & FLAG_LINK != 0 || n.alloc < 50 << 20 || !(name == "node_modules" || name == "target") {
            continue;
        }
        // Skip folders nested inside another node_modules (they go with the outer one).
        let mut cur = n.parent;
        let mut nested = false;
        while cur != crate::scan::NO_PARENT {
            if tree.nodes[cur as usize].name.eq_ignore_ascii_case("node_modules") {
                nested = true;
                break;
            }
            cur = tree.nodes[cur as usize].parent;
        }
        if nested {
            continue;
        }
        let path = tree.path_of(id as u32);
        let p = Path::new(&path);
        let Some(parent) = p.parent() else { continue };
        let ok = match name.as_str() {
            "node_modules" => parent.join("package.json").is_file(),
            _ => parent.join("Cargo.toml").is_file() && p.join("CACHEDIR.TAG").is_file(),
        };
        if ok && protected_reason(&path).is_none() {
            entries.push(Entry { path, size: n.alloc, modified: 0, selected: false });
        }
    }
    if entries.is_empty() {
        return None;
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.size));
    entries.truncate(60);
    let size = entries.iter().map(|e| e.size).sum();
    Some(PlanItem {
        id: format!("projects:{}", tree.root.trim_end_matches('\\')),
        group: "check".into(),
        category: "Developer tools".into(),
        title: "Build folders in code projects".into(),
        description: "node_modules and Rust target folders inside your projects. Your code is not touched.".into(),
        impact: "Removed for good. The project downloads or builds them again (npm install, cargo build).".into(),
        restore: "Run npm install or cargo build in the project.".into(),
        size,
        files: entries.len() as u64,
        selected: false,
        method: "delete-project".into(),
        needs_close: Vec::new(),
        drives: Vec::new(),
        entries,
        references: Vec::new(),
    })
}

/// Removes one plan item. `chosen` lists the entries the user kept selected (for items with
/// entries). Paths not in the item are refused.
pub fn run(item: &PlanItem, chosen: &[String], cancel: &AtomicBool) -> Outcome {
    let mut out = Outcome::default();
    let picked = || -> Result<Vec<&Entry>, String> {
        let list: Vec<&Entry> = item.entries.iter().filter(|e| chosen.iter().any(|c| c == &e.path)).collect();
        if list.len() != chosen.len() {
            return Err("Some of the chosen files were not part of this list.".into());
        }
        Ok(list)
    };
    match item.method.as_str() {
        "delete" => {
            let id = item.id.trim_start_matches("rule:");
            let Some(rule) = catalog().iter().find(|r| r.id == id) else {
                out.stopped = Some("Unknown cleanup rule.".into());
                return out;
            };
            let facts = Facts { apps: Vec::new(), running: crate::inventory::running_processes() };
            let blocking = rules::blocking_processes(rule, &facts);
            if !blocking.is_empty() {
                let names: Vec<String> = blocking.into_iter().map(friendly_process).collect();
                out.stopped = Some(format!("Close {} first, then try again.", names.join(" and ")));
                return out;
            }
            out = rules::execute(rule, item.size, cancel);
        }
        "empty-bin" => match empty_recycle_bin(item.id.strip_prefix("recycle-bin:").map(|l| format!("{l}\\")).as_deref()) {
            Ok(()) => {
                out.freed = item.size;
                out.files = item.files;
            }
            Err(e) => out.stopped = Some(e),
        },
        "recycle" => match picked() {
            Ok(list) => {
                let paths: Vec<PathBuf> = list.iter().map(|e| PathBuf::from(&e.path)).collect();
                match recycle(&paths) {
                    Ok(()) => {
                        out.freed = list.iter().map(|e| e.size).sum();
                        out.files = list.len() as u64;
                    }
                    Err(e) => out.stopped = Some(e),
                }
            }
            Err(e) => out.stopped = Some(e),
        },
        "delete-project" => match picked() {
            Ok(list) => {
                for e in list {
                    match Boundary::new_project(Path::new(&e.path)) {
                        Ok(b) => {
                            let o = delete_matching(&b, &|_| true, true, e.size.saturating_mul(2) + (64 << 20), cancel);
                            out.add(&o);
                        }
                        Err(err) => {
                            out.skipped += 1;
                            out.notes.push(err);
                        }
                    }
                }
            }
            Err(e) => out.stopped = Some(e),
        },
        "online-only" => match picked() {
            Ok(list) => {
                let attrib = crate::util::system_root().join("System32").join("attrib.exe");
                for e in list {
                    let inside_cloud = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
                        .iter()
                        .filter_map(|v| env_path(v))
                        .any(|r| crate::util::is_strictly_inside(&e.path, &r.to_string_lossy()));
                    if !inside_cloud {
                        out.skipped += 1;
                        continue;
                    }
                    // Microsoft's documented way: -P clears "always keep", +U marks "online only".
                    use std::os::windows::process::CommandExt;
                    let ok = std::process::Command::new(&attrib)
                        .args(["-P", "+U", &e.path])
                        .creation_flags(0x0800_0000)
                        .status()
                        .is_ok_and(|s| s.success());
                    if ok {
                        out.freed += e.size;
                        out.files += 1;
                    } else {
                        out.failed += 1;
                    }
                }
            }
            Err(e) => out.stopped = Some(e),
        },
        other => out.stopped = Some(format!("Unknown method {other}.")),
    }
    out
}

/// Appends one line to the readable cleanup log (cleanup-log.jsonl in the data folder).
pub fn audit(item: &PlanItem, out: &Outcome) {
    use std::io::Write;
    let line = serde_json::json!({
        "at": now_unix(),
        "item": item.id,
        "title": item.title,
        "method": item.method,
        "freed": out.freed,
        "files": out.files,
        "skipped": out.skipped,
        "failed": out.failed,
        "stopped": out.stopped,
        "notes": out.notes,
    });
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(data_dir().join("cleanup-log.jsonl")) {
        let _ = writeln!(f, "{line}");
    }
}
