//! Exact duplicate files in the user's personal folders.
//!
//! Same approach as Czkawka: group by size, compare a quick hash of the start and end, then a full
//! hash. Cloud-only files are never opened (opening would download them), cloud-synced folders and
//! links are skipped, and one copy of every group is always kept.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use rayon::prelude::*;
use serde::Serialize;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
};

use crate::scan::read_dir;
use crate::util::{KnownFolder, cloud_roots, is_same_or_inside, known_folder};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DupFile {
    pub path: String,
    pub modified: i64,
    /// Suggested for removal (every copy but the one to keep).
    pub suggested: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DupGroup {
    pub size: u64,
    pub alloc: u64,
    pub files: Vec<DupFile>,
}

#[derive(Default)]
pub struct DupProgress {
    pub files: AtomicU64,
    pub hashed: AtomicU64,
    pub cancel: AtomicBool,
}

const MIN_SIZE: u64 = 1 << 20;

/// Folders never searched: copies there belong to Windows, programs, games or code projects, and
/// removing one can break them.
const SKIP_DIRS: &[&str] = &[
    "windows", "program files", "program files (x86)", "programdata", "$recycle.bin", "system volume information",
    "appdata", "node_modules", ".git", ".svn", "windowsapps", "steamapps", "steamlibrary", "xboxgames", "epic games",
    "riot games", "games", "steam", "gog games", "ubisoft", "ubisoft game launcher", "ea games", "battle.net",
    "rockstar games", "$windows.~bt", "$windows.~ws", "windows.old", "recovery", "msocache", "$winreagent", "site-packages",
    ".venv", "venv", "target", ".cargo", ".rustup", ".gradle", ".m2", ".nuget",
];

/// Outside the personal folders only these kinds of files are compared: photos, videos, music,
/// documents and archives, the things people copy around by hand.
const PERSONAL_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "heic", "heif", "webp", "bmp", "tif", "tiff", "raw", "cr2", "cr3", "nef", "arw", "dng",
    "orf", "rw2", "mp4", "mov", "mkv", "avi", "wmv", "m4v", "webm", "3gp", "mts", "m2ts", "mpg", "mpeg", "mp3", "wav",
    "flac", "m4a", "aac", "ogg", "wma", "opus", "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp",
    "txt", "rtf", "epub", "psd", "ai", "zip", "rar", "7z", "iso",
];

/// What to search.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The user's own folders: every kind of file is compared.
    Personal,
    /// A drive or any folder: only personal kinds of files are compared.
    Anywhere,
}
const CHUNK: usize = 64 * 1024;

pub fn default_folders() -> Vec<PathBuf> {
    [KnownFolder::Desktop, KnownFolder::Documents, KnownFolder::Downloads, KnownFolder::Pictures, KnownFolder::Videos, KnownFolder::Music]
        .into_iter()
        .filter_map(known_folder)
        .collect()
}

struct Candidate {
    path: PathBuf,
    size: u64,
    alloc: u64,
    modified: i64,
}

fn collect(dir: &Path, clouds: &[String], scope: Scope, out: &mut Vec<Candidate>, progress: &DupProgress) {
    if progress.cancel.load(Ordering::Relaxed) || clouds.iter().any(|c| is_same_or_inside(&dir.to_string_lossy(), c)) {
        return;
    }
    let Ok(entries) = read_dir(dir) else { return };
    const SKIP: u32 = FILE_ATTRIBUTE_REPARSE_POINT
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_SYSTEM;
    for e in entries {
        if e.attrs & SKIP != 0 {
            continue;
        }
        let p = dir.join(&e.name);
        if e.attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
            // Dot folders (.gemini, .vscode, .cache) and hidden folders hold app data, not the
            // user's own copies.
            let app_folder = e.name.starts_with('.') || (scope == Scope::Anywhere && e.attrs & FILE_ATTRIBUTE_HIDDEN != 0);
            if !app_folder && !SKIP_DIRS.contains(&e.name.to_lowercase().as_str()) {
                collect(&p, clouds, scope, out, progress);
            }
        } else if e.size >= MIN_SIZE && (scope == Scope::Personal || is_personal_type(&e.name)) {
            progress.files.fetch_add(1, Ordering::Relaxed);
            out.push(Candidate { path: p, size: e.size, alloc: e.alloc, modified: e.modified });
        }
    }
}

/// True when a path goes through a folder that belongs to Windows, a program, a game, app data or
/// a code project (see SKIP_DIRS), or through a dot folder.
pub(crate) fn in_app_folder(path: &str) -> bool {
    path.split('\\').any(|seg| {
        let l = seg.to_lowercase();
        l.starts_with('.') || SKIP_DIRS.contains(&l.as_str())
    })
}

pub(crate) fn is_personal_type(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, x)| x.to_lowercase()).unwrap_or_default();
    PERSONAL_EXTS.contains(&ext.as_str())
}

fn quick_hash(path: &Path, size: u64) -> Option<[u8; 32]> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; CHUNK];
    let n = f.read(&mut buf).ok()?;
    h.update(&buf[..n]);
    if size > (2 * CHUNK) as u64 {
        f.seek(SeekFrom::End(-(CHUNK as i64))).ok()?;
        let n = f.read(&mut buf).ok()?;
        h.update(&buf[..n]);
    }
    Some(*h.finalize().as_bytes())
}

fn full_hash(path: &Path) -> Option<[u8; 32]> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(*h.finalize().as_bytes())
}

/// Finds duplicate files under `folders`. Groups are sorted by space that could be freed.
pub fn find(folders: &[PathBuf], scope: Scope, progress: &DupProgress) -> Vec<DupGroup> {
    let clouds: Vec<String> = cloud_roots().iter().map(|c| c.to_string_lossy().to_string()).collect();
    let mut all = Vec::new();
    let mut roots: Vec<&PathBuf> = folders.iter().collect();
    roots.sort();
    roots.dedup_by(|a, b| a.starts_with(&**b));
    for f in roots {
        if crate::delete::protected_reason(&f.to_string_lossy()).is_some_and(|r| r != "a whole drive" && r != "one of your personal folders") {
            continue;
        }
        collect(f, &clouds, scope, &mut all, progress);
    }
    let mut by_size: HashMap<u64, Vec<Candidate>> = HashMap::new();
    for c in all {
        by_size.entry(c.size).or_default().push(c);
    }
    let same_size: Vec<Vec<Candidate>> = by_size.into_values().filter(|v| v.len() > 1).collect();
    let mut groups: Vec<DupGroup> = same_size
        .into_par_iter()
        .flat_map_iter(|cands| {
            if progress.cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let mut by_quick: HashMap<[u8; 32], Vec<Candidate>> = HashMap::new();
            for c in cands {
                if let Some(q) = quick_hash(&c.path, c.size) {
                    by_quick.entry(q).or_default().push(c);
                }
            }
            let mut out = Vec::new();
            for (_, list) in by_quick.into_iter().filter(|(_, v)| v.len() > 1) {
                let mut by_full: HashMap<[u8; 32], Vec<Candidate>> = HashMap::new();
                for c in list {
                    progress.hashed.fetch_add(1, Ordering::Relaxed);
                    if let Some(h) = full_hash(&c.path) {
                        by_full.entry(h).or_default().push(c);
                    }
                }
                for (_, mut same) in by_full.into_iter().filter(|(_, v)| v.len() > 1) {
                    // Keep the copy that is not in Downloads, then the oldest.
                    let downloads = known_folder(KnownFolder::Downloads).map(|d| d.to_string_lossy().to_string());
                    same.sort_by_key(|c| {
                        let in_dl = downloads.as_ref().is_some_and(|d| is_same_or_inside(&c.path.to_string_lossy(), d));
                        (in_dl, c.modified)
                    });
                    let size = same[0].size;
                    let alloc = same[0].alloc;
                    let files = same
                        .into_iter()
                        .enumerate()
                        .map(|(i, c)| DupFile { path: c.path.to_string_lossy().to_string(), modified: c.modified, suggested: i > 0 })
                        .collect();
                    out.push(DupGroup { size, alloc, files });
                }
            }
            out
        })
        .collect();
    groups.sort_by_key(|g| std::cmp::Reverse(g.alloc * (g.files.len() as u64 - 1)));
    groups
}

/// Checks a removal request against the groups found: every path must belong to a group, and at
/// least one file of each group must stay.
pub fn validate_removal(groups: &[DupGroup], remove: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for g in groups {
        let chosen: Vec<&DupFile> = g.files.iter().filter(|f| remove.iter().any(|r| r == &f.path)).collect();
        if chosen.len() >= g.files.len() {
            return Err("Every copy of a file was selected. At least one copy must stay.".into());
        }
        for f in chosen {
            let meta = std::fs::symlink_metadata(&f.path).map_err(|e| format!("{}: {e}", f.path))?;
            if meta.len() != g.size {
                return Err(format!("{} changed since it was checked. Please check again.", f.path));
            }
            out.push(PathBuf::from(&f.path));
        }
    }
    if out.len() != remove.len() {
        return Err("Some files were not part of the duplicates found.".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_exact_duplicates_and_keeps_one() {
        let dir = tempfile::tempdir().unwrap();
        let data: Vec<u8> = (0..(2 * MIN_SIZE as usize)).map(|i| (i % 251) as u8).collect();
        std::fs::write(dir.path().join("a.bin"), &data).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub").join("b.bin"), &data).unwrap();
        let mut other = data.clone();
        other[MIN_SIZE as usize] ^= 1; // same size, same start and end, different middle
        std::fs::write(dir.path().join("c.bin"), &other).unwrap();
        let groups = find(&[dir.path().to_path_buf()], Scope::Personal, &DupProgress::default());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].files.len(), 2);
        assert_eq!(groups[0].files.iter().filter(|f| f.suggested).count(), 1);
        let all: Vec<String> = groups[0].files.iter().map(|f| f.path.clone()).collect();
        assert!(validate_removal(&groups, &all).is_err());
        assert!(validate_removal(&groups, &all[1..]).is_ok());
        assert!(validate_removal(&groups, &[r"C:\Windows\notepad.exe".to_string()]).is_err());
    }

    #[test]
    fn wide_scopes_only_compare_personal_files_and_skip_app_folders() {
        let dir = tempfile::tempdir().unwrap();
        let data: Vec<u8> = (0..(2 * MIN_SIZE as usize)).map(|i| (i % 249) as u8).collect();
        for name in ["a.dll", "b.dll", "x.jpg"] {
            std::fs::write(dir.path().join(name), &data).unwrap();
        }
        std::fs::create_dir(dir.path().join("node_modules")).unwrap();
        std::fs::write(dir.path().join("node_modules").join("y.jpg"), &data).unwrap();
        std::fs::create_dir(dir.path().join(".gemini")).unwrap();
        std::fs::write(dir.path().join(".gemini").join("w.jpg"), &data).unwrap();
        std::fs::create_dir(dir.path().join("Photos")).unwrap();
        std::fs::write(dir.path().join("Photos").join("z.jpg"), &data).unwrap();
        let groups = find(&[dir.path().to_path_buf()], Scope::Anywhere, &DupProgress::default());
        assert_eq!(groups.len(), 1);
        let names: Vec<String> = groups[0].files.iter().map(|f| f.path.rsplit('\\').next().unwrap().to_string()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.iter().all(|n| n.ends_with(".jpg")));
        assert!(groups[0].files.iter().all(|f| !f.path.contains("node_modules") && !f.path.contains(".gemini")));
    }
}
