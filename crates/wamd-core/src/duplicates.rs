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
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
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

fn collect(dir: &Path, clouds: &[String], out: &mut Vec<Candidate>, progress: &DupProgress) {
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
            collect(&p, clouds, out, progress);
        } else if e.size >= MIN_SIZE {
            progress.files.fetch_add(1, Ordering::Relaxed);
            out.push(Candidate { path: p, size: e.size, alloc: e.alloc, modified: e.modified });
        }
    }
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
pub fn find(folders: &[PathBuf], progress: &DupProgress) -> Vec<DupGroup> {
    let clouds: Vec<String> = cloud_roots().iter().map(|c| c.to_string_lossy().to_string()).collect();
    let mut all = Vec::new();
    let mut roots: Vec<&PathBuf> = folders.iter().collect();
    roots.sort();
    roots.dedup_by(|a, b| a.starts_with(&**b));
    for f in roots {
        collect(f, &clouds, &mut all, progress);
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
        let groups = find(&[dir.path().to_path_buf()], &DupProgress::default());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].files.len(), 2);
        assert_eq!(groups[0].files.iter().filter(|f| f.suggested).count(), 1);
        let all: Vec<String> = groups[0].files.iter().map(|f| f.path.clone()).collect();
        assert!(validate_removal(&groups, &all).is_err());
        assert!(validate_removal(&groups, &all[1..]).is_ok());
        assert!(validate_removal(&groups, &[r"C:\Windows\notepad.exe".to_string()]).is_err());
    }
}
