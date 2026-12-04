//! Safe removal. Two ways only:
//!
//! * Caches that rebuild themselves are deleted permanently, but only inside a checked
//!   [`Boundary`]. Each file is opened without following links, its real location is read back
//!   from the open handle and must still be inside the boundary, and it is deleted through that
//!   same handle, so a folder swapped for a link in the meantime cannot redirect the delete.
//!   Read-only, system, cloud-only and linked files are left alone.
//! * Personal files (old downloads, large files, duplicates) go to the Recycle Bin, where they can
//!   be restored.
//!
//! Windows' own folders, Program Files, the user's personal folders and cloud-synced folders can
//! never be a cleanup boundary.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::*;

use crate::scan::read_dir;
use crate::util::{
    all_personal_folders, cloud_roots, env_path, from_wide, is_same_or_inside, is_strictly_inside, long_path, path_key,
    system_root, user_temp,
};

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub freed: u64,
    pub files: u64,
    pub dirs: u64,
    /// Files left alone on purpose (in use, read-only, links, cloud-only).
    pub skipped: u64,
    pub failed: u64,
    /// A few example problems, for the log.
    pub notes: Vec<String>,
    /// Set when the run stopped early (cancelled or more than expected).
    pub stopped: Option<String>,
}

impl Outcome {
    fn note(&mut self, s: String) {
        if self.notes.len() < 8 {
            self.notes.push(s);
        }
    }

    pub fn add(&mut self, o: &Outcome) {
        self.freed += o.freed;
        self.files += o.files;
        self.dirs += o.dirs;
        self.skipped += o.skipped;
        self.failed += o.failed;
        for n in &o.notes {
            self.note(n.clone());
        }
        if self.stopped.is_none() {
            self.stopped.clone_from(&o.stopped);
        }
    }
}

/// Why a path may not be cleaned, or None when it may.
pub fn protected_reason(path: &str) -> Option<&'static str> {
    let key = path_key(path);
    if key.len() <= 3 {
        return Some("a whole drive");
    }
    if is_same_or_inside(&key, &system_root().to_string_lossy()) {
        return Some("the Windows folder");
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(p) = env_path(var) {
            if is_same_or_inside(&key, &p.to_string_lossy()) {
                return Some("the Program Files folder");
            }
        }
    }
    for c in cloud_roots() {
        if is_same_or_inside(&key, &c.to_string_lossy()) {
            return Some("a cloud-synced folder (deleting there deletes it everywhere)");
        }
    }
    for p in all_personal_folders() {
        if key == path_key(&p.to_string_lossy()) {
            return Some("one of your personal folders");
        }
    }
    for var in ["USERPROFILE", "LOCALAPPDATA", "APPDATA", "ProgramData", "PUBLIC"] {
        if let Some(p) = env_path(var) {
            if key == path_key(&p.to_string_lossy()) {
                return Some("a main user or app folder");
            }
        }
    }
    if key.ends_with("\\users") {
        return Some("the Users folder");
    }
    None
}

/// A folder inside which a cache rule may delete. Created only for folders below the user's app
/// data, temporary folder or home folder, and never for a protected place.
#[derive(Clone, Debug)]
pub struct Boundary {
    pub root: PathBuf,
    key: String,
}

impl Boundary {
    /// `allow_personal` lets a rule work inside one personal folder (only the partial-downloads
    /// rule uses it, and only for unfinished-download file types).
    pub fn new(root: &Path, allow_personal: bool) -> Result<Boundary, String> {
        let h = open(root, true).map_err(|e| format!("cannot open {}: {e}", root.display()))?;
        let attrs = attribute_tag(h.0).map(|a| a.0).unwrap_or(0);
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(format!("{} is a link to another place", root.display()));
        }
        if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(format!("{} is not a folder", root.display()));
        }
        let real = final_path(h.0).ok_or_else(|| format!("cannot resolve {}", root.display()))?;
        drop(h);
        let personal = all_personal_folders().iter().any(|p| is_same_or_inside(&real, &p.to_string_lossy()));
        if personal && !allow_personal {
            return Err(format!("{real} is inside your personal folders"));
        }
        if let Some(reason) = protected_reason(&real) {
            if !(allow_personal && reason == "one of your personal folders") {
                return Err(format!("{real} is {reason}"));
            }
        }
        let bases: Vec<PathBuf> = ["LOCALAPPDATA", "APPDATA", "USERPROFILE", "ProgramData"]
            .iter()
            .filter_map(|v| env_path(v))
            .chain(std::iter::once(user_temp()))
            .map(|b| std::fs::canonicalize(&b).map_or(b, |c| PathBuf::from(crate::util::strip_verbatim(&c.to_string_lossy()))))
            .collect();
        if !bases.iter().any(|b| is_strictly_inside(&real, &b.to_string_lossy())) {
            return Err(format!("{real} is outside the user's app data and home folders"));
        }
        Ok(Boundary { root: root.to_path_buf(), key: path_key(&real) })
    }

    /// A rebuildable folder inside a code project: `node_modules` next to package.json, or a
    /// Rust `target` folder next to Cargo.toml. Allowed anywhere except protected places.
    pub fn new_project(root: &Path) -> Result<Boundary, String> {
        let h = open(root, true).map_err(|e| format!("cannot open {}: {e}", root.display()))?;
        let attrs = attribute_tag(h.0).map(|a| a.0).unwrap_or(0);
        if attrs & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != FILE_ATTRIBUTE_DIRECTORY {
            return Err(format!("{} is not a plain folder", root.display()));
        }
        let real = final_path(h.0).ok_or_else(|| format!("cannot resolve {}", root.display()))?;
        drop(h);
        let real_path = PathBuf::from(&real);
        let name = real_path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let parent = real_path.parent().ok_or("no parent folder")?;
        let marker = match name.as_str() {
            "node_modules" => "package.json",
            "target" => "Cargo.toml",
            _ => return Err(format!("{real} is not a project build folder")),
        };
        if !parent.join(marker).is_file() {
            return Err(format!("{real} has no {marker} next to it"));
        }
        if let Some(reason) = protected_reason(&real) {
            return Err(format!("{real} is {reason}"));
        }
        if let Some(reason) = protected_reason(&parent.to_string_lossy()) {
            if reason != "one of your personal folders" {
                return Err(format!("{real} is inside {reason}"));
            }
        }
        Ok(Boundary { root: root.to_path_buf(), key: path_key(&real) })
    }

    fn contains(&self, real: &str) -> bool {
        is_strictly_inside(real, &self.key)
    }
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: opened by CreateFileW, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

fn open(path: &Path, dir: bool) -> std::io::Result<Handle> {
    let w = long_path(path);
    let flags = FILE_FLAG_OPEN_REPARSE_POINT | if dir { FILE_FLAG_BACKUP_SEMANTICS } else { 0 };
    // SAFETY: NUL-terminated path; closed by Handle.
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE { Err(std::io::Error::last_os_error()) } else { Ok(Handle(h)) }
}

fn attribute_tag(h: HANDLE) -> Option<(u32, u32)> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO { FileAttributes: 0, ReparseTag: 0 };
    // SAFETY: buffer size matches the class.
    let ok = unsafe {
        GetFileInformationByHandleEx(h, FileAttributeTagInfo, &mut info as *mut _ as *mut _, std::mem::size_of_val(&info) as u32)
    };
    (ok != 0).then_some((info.FileAttributes, info.ReparseTag))
}

fn standard_info(h: HANDLE) -> Option<FILE_STANDARD_INFO> {
    let mut info: FILE_STANDARD_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: buffer size matches the class.
    let ok = unsafe {
        GetFileInformationByHandleEx(h, FileStandardInfo, &mut info as *mut _ as *mut _, std::mem::size_of_val(&info) as u32)
    };
    (ok != 0).then_some(info)
}

/// The real location of an open file, after every link and junction on the way.
fn final_path(h: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    loop {
        // SAFETY: buffer length in characters.
        let n = unsafe { GetFinalPathNameByHandleW(h, buf.as_mut_ptr(), buf.len() as u32, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS) } as usize;
        if n == 0 {
            return None;
        }
        if n < buf.len() {
            return Some(crate::util::strip_verbatim(&from_wide(&buf[..n])));
        }
        if n > 32_768 {
            return None;
        }
        buf.resize(n + 1, 0);
    }
}

fn mark_for_delete(h: HANDLE) -> std::io::Result<()> {
    let ex = FILE_DISPOSITION_INFO_EX { Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS };
    // SAFETY: buffer size matches the class.
    let ok = unsafe {
        SetFileInformationByHandle(h, FileDispositionInfoEx, &ex as *const _ as *const _, std::mem::size_of_val(&ex) as u32)
    };
    if ok != 0 {
        return Ok(());
    }
    let err = unsafe { GetLastError() };
    if err != ERROR_INVALID_PARAMETER && err != ERROR_NOT_SUPPORTED {
        return Err(std::io::Error::from_raw_os_error(err as i32));
    }
    // Older Windows or FAT drives: classic delete-on-close.
    let old = FILE_DISPOSITION_INFO { DeleteFile: true };
    let ok = unsafe {
        SetFileInformationByHandle(h, FileDispositionInfo, &old as *const _ as *const _, std::mem::size_of_val(&old) as u32)
    };
    if ok != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

const LEAVE_ALONE: u32 = FILE_ATTRIBUTE_READONLY
    | FILE_ATTRIBUTE_SYSTEM
    | FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_OFFLINE;

enum FileResult {
    Deleted(u64),
    Skipped(String),
}

/// Deletes one file inside `b`. Never follows links; checks the real location first.
fn delete_file(b: &Boundary, path: &Path) -> std::io::Result<FileResult> {
    let h = open(path, false)?;
    let Some((attrs, _tag)) = attribute_tag(h.0) else { return Ok(FileResult::Skipped("no attributes".into())) };
    if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return Ok(FileResult::Skipped("became a folder".into()));
    }
    if attrs & LEAVE_ALONE != 0 {
        return Ok(FileResult::Skipped("read-only, system, link or cloud-only".into()));
    }
    let Some(real) = final_path(h.0) else { return Ok(FileResult::Skipped("location unknown".into())) };
    if !b.contains(&real) {
        return Ok(FileResult::Skipped(format!("moved outside the cleanup folder: {real}")));
    }
    let freed = match standard_info(h.0) {
        Some(i) if i.NumberOfLinks <= 1 => i.AllocationSize.max(0) as u64,
        _ => 0,
    };
    mark_for_delete(h.0)?;
    Ok(FileResult::Deleted(freed))
}

/// Removes an empty folder inside `b`. Fails quietly when it is not empty.
fn remove_empty_dir(b: &Boundary, path: &Path) -> bool {
    let Ok(h) = open(path, true) else { return false };
    let Some((attrs, _)) = attribute_tag(h.0) else { return false };
    if attrs & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_SYSTEM) != 0 {
        return false;
    }
    match final_path(h.0) {
        Some(real) if b.contains(&real) => mark_for_delete(h.0).is_ok(),
        _ => false,
    }
}

/// What a matcher sees about a file.
pub struct EntryInfo<'a> {
    pub name: &'a str,
    /// Folder names between the boundary root and the file.
    pub dirs: &'a [String],
    pub size: u64,
    pub alloc: u64,
    pub modified: i64,
}

/// Walks the boundary, calling `visit` for every regular file that can be considered. Links and
/// cloud-only entries are never entered.
pub fn walk_files(root: &Path, mut visit: impl FnMut(&Path, &EntryInfo) -> bool) {
    fn go(dir: &Path, rel: &mut Vec<String>, visit: &mut dyn FnMut(&Path, &EntryInfo) -> bool) -> bool {
        let Ok(entries) = read_dir(dir) else { return true };
        for e in entries {
            if e.attrs & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_OPEN) != 0 {
                continue;
            }
            let p = dir.join(&e.name);
            if e.attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
                rel.push(e.name.clone());
                let go_on = go(&p, rel, visit);
                rel.pop();
                if !go_on {
                    return false;
                }
            } else {
                let info = EntryInfo { name: &e.name, dirs: rel, size: e.size, alloc: e.alloc, modified: e.modified };
                if !visit(&p, &info) {
                    return false;
                }
            }
        }
        true
    }
    go(root, &mut Vec::new(), &mut visit);
}

/// Deletes every file inside the boundary that `matches` accepts, then (when `prune_dirs`)
/// folders left empty. Stops when more than `limit` bytes would go, which means the folder
/// changed a lot since it was measured.
pub fn delete_matching(
    b: &Boundary,
    matches: &dyn Fn(&EntryInfo) -> bool,
    prune_dirs: bool,
    limit: u64,
    cancel: &AtomicBool,
) -> Outcome {
    let mut out = Outcome::default();
    let mut dirs_seen: Vec<PathBuf> = Vec::new();
    walk_files(&b.root, |path, info| {
        if cancel.load(Ordering::Relaxed) {
            out.stopped = Some("Stopped.".into());
            return false;
        }
        if !matches(info) {
            return true;
        }
        if out.freed.saturating_add(info.alloc) > limit {
            out.stopped = Some("Stopped: there was much more here than when it was checked. Please check again.".into());
            return false;
        }
        match delete_file(b, path) {
            Ok(FileResult::Deleted(freed)) => {
                out.freed += freed;
                out.files += 1;
                if prune_dirs {
                    if let Some(parent) = path.parent() {
                        if parent != b.root && dirs_seen.last().is_none_or(|d| d != parent) {
                            dirs_seen.push(parent.to_path_buf());
                        }
                    }
                }
            }
            Ok(FileResult::Skipped(why)) => {
                out.skipped += 1;
                out.note(format!("{}: {why}", path.display()));
            }
            Err(e) => {
                // In use by a running app, or no permission. Left in place.
                out.skipped += 1;
                out.note(format!("{}: {e}", path.display()));
            }
        }
        true
    });
    if prune_dirs {
        // Deepest first so parents can become empty too.
        let mut all: Vec<PathBuf> = Vec::new();
        for d in dirs_seen {
            let mut cur = d.as_path();
            while cur != b.root && cur.starts_with(&b.root) {
                all.push(cur.to_path_buf());
                match cur.parent() {
                    Some(p) => cur = p,
                    None => break,
                }
            }
        }
        all.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        all.dedup();
        for d in all {
            if remove_empty_dir(b, &d) {
                out.dirs += 1;
            }
        }
    }
    out
}

/// Moves files or folders to the Recycle Bin. Refuses protected places. Windows asks before
/// deleting anything too big for the Recycle Bin instead of silently deleting it.
pub fn recycle(paths: &[PathBuf]) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::*;
    if paths.is_empty() {
        return Ok(());
    }
    let mut from: Vec<u16> = Vec::new();
    for p in paths {
        let s = p.to_string_lossy();
        if !p.is_absolute() || s.starts_with(r"\\") {
            return Err(format!("{s} is not a local path"));
        }
        if let Some(reason) = protected_reason(&s) {
            return Err(format!("{s} is {reason}"));
        }
        let meta = std::fs::symlink_metadata(p).map_err(|e| format!("{s}: {e}"))?;
        if meta.file_type().is_symlink() {
            return Err(format!("{s} is a link"));
        }
        from.extend(s.encode_utf16());
        from.push(0);
    }
    from.push(0);
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING) as u16;
    // SAFETY: double-NUL-terminated list that outlives the call.
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 {
        return Err(format!("Windows could not move the files to the Recycle Bin (code {rc})."));
    }
    if op.fAnyOperationsAborted != 0 {
        return Err("Cancelled.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_boundary() -> (tempfile::TempDir, Boundary) {
        // tempdir() lives under the user's temporary folder, an allowed base.
        let dir = tempfile::tempdir().unwrap();
        let b = Boundary::new(dir.path(), false).unwrap();
        (dir, b)
    }

    #[test]
    fn deletes_only_matching_files_and_prunes_empty_folders() {
        let (dir, b) = temp_boundary();
        let sub = dir.path().join("cache").join("deep");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("a.tmp"), b"x").unwrap();
        std::fs::write(dir.path().join("keep.txt"), b"y").unwrap();
        let cancel = AtomicBool::new(false);
        let out = delete_matching(&b, &|e: &EntryInfo| e.name.ends_with(".tmp"), true, u64::MAX, &cancel);
        assert_eq!(out.files, 1);
        assert!(!sub.join("a.tmp").exists());
        assert!(!dir.path().join("cache").exists());
        assert!(dir.path().join("keep.txt").exists());
        assert!(dir.path().exists());
    }

    #[test]
    fn leaves_read_only_files_and_respects_the_limit() {
        let (dir, b) = temp_boundary();
        let ro = dir.path().join("ro.bin");
        std::fs::write(&ro, vec![0u8; 10]).unwrap();
        let mut perm = std::fs::metadata(&ro).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&ro, perm).unwrap();
        for i in 0..5 {
            std::fs::write(dir.path().join(format!("{i}.bin")), vec![0u8; 8192]).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let out = delete_matching(&b, &|_| true, false, 8192 * 2, &cancel);
        assert!(ro.exists());
        assert!(out.stopped.is_some());
        assert!(out.files <= 2);
        let mut perm = std::fs::metadata(&ro).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&ro, perm).unwrap();
    }

    #[test]
    fn refuses_protected_roots() {
        assert!(Boundary::new(&system_root(), false).is_err());
        assert!(Boundary::new(Path::new("C:\\"), false).is_err());
        if let Some(home) = env_path("USERPROFILE") {
            assert!(Boundary::new(&home, false).is_err());
        }
        if let Some(d) = crate::util::known_folder(crate::util::KnownFolder::Documents) {
            assert!(Boundary::new(&d, false).is_err());
        }
        assert!(protected_reason(r"C:\Windows\WinSxS").is_some());
    }

    #[test]
    fn does_not_delete_through_a_junction() {
        let (dir, b) = temp_boundary();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("precious.txt"), b"keep me").unwrap();
        let link = dir.path().join("link");
        // A directory symlink needs Developer Mode or admin; skip quietly when not allowed.
        if std::os::windows::fs::symlink_dir(outside.path(), &link).is_err() {
            return;
        }
        let cancel = AtomicBool::new(false);
        let _ = delete_matching(&b, &|_| true, true, u64::MAX, &cancel);
        assert!(outside.path().join("precious.txt").exists());
    }
}
