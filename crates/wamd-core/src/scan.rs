//! Reads a whole drive (or folder) into a tree of folder totals.
//!
//! It lists each folder with GetFileInformationByHandleEx, which returns sizes, attributes and
//! file IDs without opening any file. Links and junctions are never followed, cloud-only files are
//! never opened (so nothing is downloaded), and hard links under the Windows folder are counted
//! once. No administrator rights are needed; folders Windows keeps private are reported as
//! "could not look inside".

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use rayon::prelude::*;
use serde::Serialize;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, ERROR_NOT_SUPPORTED,
    GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::*;

use crate::util::{filetime_to_unix, long_path, now_unix, path_key};

/// The folder could not be opened (usually a folder Windows keeps private).
pub const FLAG_DENIED: u8 = 1;
/// A link or junction to another place. Not followed and not counted.
pub const FLAG_LINK: u8 = 2;
/// Holds files that live only in the cloud (OneDrive and similar). Their size is not on this disk.
pub const FLAG_CLOUD: u8 = 4;

const CLOUD_ATTRS: u32 = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_OFFLINE;

#[derive(Clone, Debug)]
pub struct ScanOptions {
    /// Worker threads; 0 uses every core.
    pub threads: usize,
    /// Run the workers at background priority (low CPU and disk priority).
    pub background: bool,
    /// Folders smaller than this are folded into their parent (0 keeps every folder).
    pub keep_threshold: u64,
    /// Folders at this depth or shallower are always kept.
    pub keep_depth: u32,
    /// Largest files remembered per folder (only files of at least `min_top_file`).
    pub top_per_dir: usize,
    pub min_top_file: u64,
    /// Largest files remembered for the whole scan.
    pub top_global: usize,
}

impl ScanOptions {
    /// Everything, for the app's Explore view.
    pub fn interactive() -> Self {
        ScanOptions {
            threads: 0,
            background: false,
            keep_threshold: 0,
            keep_depth: u32::MAX,
            top_per_dir: 6,
            min_top_file: 1 << 20,
            top_global: 600,
        }
    }

    /// Only what the history needs, at low priority, for the daily background check.
    pub fn background() -> Self {
        ScanOptions {
            threads: 2,
            background: true,
            keep_threshold: crate::store::SNAPSHOT_MIN_FOLDER,
            keep_depth: crate::store::SNAPSHOT_KEEP_DEPTH,
            top_per_dir: 0,
            min_top_file: u64::MAX,
            top_global: 300,
        }
    }
}

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    pub cancel: AtomicBool,
    pub current: Mutex<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileItem {
    pub name: String,
    /// Space used on disk.
    pub alloc: u64,
    /// Length of the file.
    pub size: u64,
    /// Last change, Unix seconds.
    pub modified: i64,
    pub attrs: u32,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub parent: u32,
    pub children: Vec<u32>,
    pub alloc: u64,
    pub size: u64,
    pub files: u64,
    pub flags: u8,
    /// Space used by files directly in this folder (not in subfolders).
    pub own_alloc: u64,
    pub own_files: u64,
    /// Largest files directly in this folder.
    pub top: Vec<FileItem>,
    /// Small subfolders that were folded into this one.
    pub folded_alloc: u64,
    pub folded_dirs: u32,
    /// Subfolders inside, including folded and deeper ones, that could not be opened.
    pub denied_below: u32,
}

pub const NO_PARENT: u32 = u32::MAX;

#[derive(Debug)]
pub struct ScanTree {
    /// "C:\" or a folder path.
    pub root: String,
    pub nodes: Vec<Node>,
    pub started: i64,
    pub finished: i64,
    pub cancelled: bool,
    /// The largest files found anywhere, as full paths, largest first.
    pub top_files: Vec<(String, FileItem)>,
}

impl ScanTree {
    pub fn total_alloc(&self) -> u64 {
        self.nodes.first().map_or(0, |n| n.alloc)
    }

    pub fn total_files(&self) -> u64 {
        self.nodes.first().map_or(0, |n| n.files)
    }

    pub fn denied_dirs(&self) -> u32 {
        self.nodes.first().map_or(0, |n| n.denied_below)
    }

    /// Full path of a node, without a trailing backslash except for a drive root.
    pub fn path_of(&self, id: u32) -> String {
        let mut parts = Vec::new();
        let mut cur = id;
        while cur != NO_PARENT && cur != 0 {
            let n = &self.nodes[cur as usize];
            parts.push(n.name.as_str());
            cur = n.parent;
        }
        let mut s = self.root.clone();
        for p in parts.iter().rev() {
            if !s.ends_with('\\') {
                s.push('\\');
            }
            s.push_str(p);
        }
        s
    }

    /// Depth of a node; the root is 0.
    pub fn depth_of(&self, id: u32) -> u32 {
        let mut d = 0;
        let mut cur = id;
        while cur != 0 && cur != NO_PARENT {
            d += 1;
            cur = self.nodes[cur as usize].parent;
        }
        d
    }

    /// Finds the node for a path inside this tree.
    pub fn find(&self, path: &str) -> Option<u32> {
        let key = path_key(path);
        let root = path_key(&self.root);
        if key == root {
            return Some(0);
        }
        let rest = key.strip_prefix(&root)?;
        let rest = rest.trim_start_matches('\\');
        let mut cur = 0u32;
        for part in rest.split('\\').filter(|p| !p.is_empty()) {
            let node = &self.nodes[cur as usize];
            cur = *node.children.iter().find(|&&c| self.nodes[c as usize].name.to_lowercase() == part)?;
        }
        Some(cur)
    }

    /// Every kept folder as (path, space used, files), shallow first.
    pub fn folders(&self) -> Vec<(String, u64, u64)> {
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack = vec![(0u32, self.root.clone())];
        while let Some((id, path)) = stack.pop() {
            let n = &self.nodes[id as usize];
            if n.flags & FLAG_LINK == 0 {
                out.push((path.clone(), n.alloc, n.files));
            }
            for &c in &n.children {
                let child = &self.nodes[c as usize];
                let p = if path.ends_with('\\') { format!("{path}{}", child.name) } else { format!("{path}\\{}", child.name) };
                stack.push((c, p));
            }
        }
        out
    }
}

/// Reads `root` (a drive like "C:\" or any folder).
pub fn scan(root: &Path, opts: &ScanOptions, progress: &Progress) -> ScanTree {
    let started = now_unix();
    let root_str = {
        let s = root.to_string_lossy().to_string();
        if s.len() == 2 && s.ends_with(':') { format!("{s}\\") } else { s }
    };
    let windows_key = path_key(&crate::util::system_root().to_string_lossy());
    let ctx = Ctx {
        opts: opts.clone(),
        progress,
        seen: (0..16).map(|_| Mutex::new(HashSet::new())).collect(),
        top: Mutex::new(BinaryHeap::new()),
        top_floor: AtomicU64::new(0),
        windows_key,
    };
    let background = opts.background;
    let mut builder = rayon::ThreadPoolBuilder::new().num_threads(opts.threads);
    if background {
        builder = builder.start_handler(|_| set_background_priority());
    }
    let built = match builder.build() {
        Ok(pool) => pool.install(|| build(&ctx, root_str.clone(), String::new(), 0, false)),
        Err(_) => build(&ctx, root_str.clone(), String::new(), 0, false),
    };
    let mut nodes = Vec::new();
    flatten(built, NO_PARENT, &mut nodes);
    let mut top: Vec<(String, FileItem)> =
        ctx.top.into_inner().unwrap_or_default().into_iter().map(|Reverse(t)| (t.path, t.item)).collect();
    top.sort_by(|a, b| b.1.alloc.cmp(&a.1.alloc));
    ScanTree {
        root: root_str,
        nodes,
        started,
        finished: now_unix(),
        cancelled: progress.cancel.load(Ordering::Relaxed),
        top_files: top,
    }
}

fn set_background_priority() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    // SAFETY: lowers this worker thread's CPU, disk and memory priority.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
}

struct TopEntry {
    path: String,
    item: FileItem,
}

impl PartialEq for TopEntry {
    fn eq(&self, o: &Self) -> bool {
        self.item.alloc == o.item.alloc && self.path == o.path
    }
}
impl Eq for TopEntry {}
impl PartialOrd for TopEntry {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for TopEntry {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.item.alloc.cmp(&o.item.alloc).then_with(|| self.path.cmp(&o.path))
    }
}

struct Ctx<'a> {
    opts: ScanOptions,
    progress: &'a Progress,
    seen: Vec<Mutex<HashSet<u128>>>,
    top: Mutex<BinaryHeap<Reverse<TopEntry>>>,
    top_floor: AtomicU64,
    windows_key: String,
}

impl Ctx<'_> {
    /// False when this hard link was already counted.
    fn first_sighting(&self, id: u128) -> bool {
        let shard = (id as usize ^ (id >> 64) as usize) % self.seen.len();
        self.seen[shard].lock().map(|mut s| s.insert(id)).unwrap_or(true)
    }

    fn offer_top(&self, dir: &str, item: &FileItem) {
        if self.opts.top_global == 0 || item.alloc <= self.top_floor.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut heap) = self.top.lock() else { return };
        let path = if dir.ends_with('\\') { format!("{dir}{}", item.name) } else { format!("{dir}\\{}", item.name) };
        heap.push(Reverse(TopEntry { path, item: item.clone() }));
        if heap.len() > self.opts.top_global {
            heap.pop();
            if let Some(Reverse(min)) = heap.peek() {
                self.top_floor.store(min.item.alloc, Ordering::Relaxed);
            }
        }
    }
}

struct Built {
    name: String,
    alloc: u64,
    size: u64,
    files: u64,
    flags: u8,
    own_alloc: u64,
    own_files: u64,
    top: Vec<FileItem>,
    children: Vec<Built>,
    folded_alloc: u64,
    folded_dirs: u32,
    denied_below: u32,
}

impl Built {
    fn new(name: String, flags: u8) -> Self {
        Built {
            name,
            alloc: 0,
            size: 0,
            files: 0,
            flags,
            own_alloc: 0,
            own_files: 0,
            top: Vec::new(),
            children: Vec::new(),
            folded_alloc: 0,
            folded_dirs: 0,
            denied_below: 0,
        }
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('\\') { format!("{dir}{name}") } else { format!("{dir}\\{name}") }
}

fn build(ctx: &Ctx, path: String, name: String, depth: u32, dedupe_parent: bool) -> Built {
    if ctx.progress.cancel.load(Ordering::Relaxed) {
        return Built::new(name, 0);
    }
    let dedupe = dedupe_parent || path_key(&path) == ctx.windows_key;
    let entries = match read_dir(Path::new(&path)) {
        Ok(e) => e,
        Err(_) => {
            let mut b = Built::new(name, FLAG_DENIED);
            b.denied_below = 1;
            return b;
        }
    };
    let dirs_done = ctx.progress.dirs.fetch_add(1, Ordering::Relaxed);
    if dirs_done % 256 == 0 {
        if let Ok(mut cur) = ctx.progress.current.lock() {
            cur.clone_from(&path);
        }
    }

    let mut b = Built::new(name, 0);
    let mut subdirs = Vec::new();
    let (mut files, mut bytes) = (0u64, 0u64);
    for e in entries {
        if e.attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
            if e.attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                b.children.push(Built::new(e.name, FLAG_LINK));
            } else if e.attrs & FILE_ATTRIBUTE_RECALL_ON_OPEN != 0 {
                // A cloud folder whose contents are not on this PC; opening it would fetch them.
                b.children.push(Built::new(e.name, FLAG_CLOUD));
            } else {
                subdirs.push(e.name);
            }
            continue;
        }
        let (mut alloc, mut size) = (e.alloc, e.size);
        if dedupe {
            if let Some(id) = e.id {
                if !ctx.first_sighting(id) {
                    alloc = 0;
                    size = 0;
                }
            }
        }
        if e.attrs & CLOUD_ATTRS != 0 {
            b.flags |= FLAG_CLOUD;
        }
        b.own_alloc += alloc;
        b.own_files += 1;
        b.size += size;
        files += 1;
        bytes += alloc;
        let item = FileItem { name: e.name, alloc, size, modified: e.modified, attrs: e.attrs };
        ctx.offer_top(&path, &item);
        if ctx.opts.top_per_dir > 0 && alloc >= ctx.opts.min_top_file {
            b.top.push(item);
            if b.top.len() > ctx.opts.top_per_dir * 4 {
                trim_top(&mut b.top, ctx.opts.top_per_dir);
            }
        }
    }
    trim_top(&mut b.top, ctx.opts.top_per_dir);
    b.alloc = b.own_alloc;
    b.files = b.own_files;
    ctx.progress.files.fetch_add(files, Ordering::Relaxed);
    ctx.progress.bytes.fetch_add(bytes, Ordering::Relaxed);

    let kids: Vec<Built> =
        subdirs.into_par_iter().map(|n| build(ctx, join(&path, &n), n, depth + 1, dedupe)).collect();
    for k in kids {
        b.alloc += k.alloc;
        b.size += k.size;
        b.files += k.files;
        b.denied_below += k.denied_below;
        if k.flags & FLAG_CLOUD != 0 {
            b.flags |= FLAG_CLOUD;
        }
        let keep = depth < ctx.opts.keep_depth || k.alloc >= ctx.opts.keep_threshold || k.flags & FLAG_DENIED != 0;
        if keep {
            b.children.push(k);
        } else {
            b.folded_alloc += k.alloc;
            b.folded_dirs += 1 + k.folded_dirs;
        }
    }
    b
}

fn trim_top(top: &mut Vec<FileItem>, keep: usize) {
    top.sort_by(|a, c| c.alloc.cmp(&a.alloc));
    top.truncate(keep);
}

fn flatten(b: Built, parent: u32, out: &mut Vec<Node>) -> u32 {
    let id = out.len() as u32;
    out.push(Node {
        name: b.name,
        parent,
        children: Vec::new(),
        alloc: b.alloc,
        size: b.size,
        files: b.files,
        flags: b.flags,
        own_alloc: b.own_alloc,
        own_files: b.own_files,
        top: b.top,
        folded_alloc: b.folded_alloc,
        folded_dirs: b.folded_dirs,
        denied_below: b.denied_below,
    });
    let mut kids = b.children;
    kids.sort_by(|a, c| c.alloc.cmp(&a.alloc).then_with(|| a.name.cmp(&c.name)));
    let ids: Vec<u32> = kids.into_iter().map(|k| flatten(k, id, out)).collect();
    out[id as usize].children = ids;
    id
}

/// One entry of a folder listing.
pub struct RawEntry {
    pub name: String,
    pub attrs: u32,
    pub alloc: u64,
    pub size: u64,
    pub modified: i64,
    /// 128-bit file ID when the file system reports one.
    pub id: Option<u128>,
}

thread_local! {
    static BUF: RefCell<Vec<u64>> = RefCell::new(vec![0u64; 8 * 1024]);
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateFileW and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Lists one folder without opening any of its files.
pub fn read_dir(path: &Path) -> std::io::Result<Vec<RawEntry>> {
    let w = long_path(path);
    // SAFETY: NUL-terminated path; the handle is closed by `Handle`.
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            FILE_LIST_DIRECTORY | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    let h = Handle(h);
    BUF.with(|buf| {
        let mut buf = buf.borrow_mut();
        let bytes = (buf.len() * 8) as u32;
        let mut out = Vec::new();
        let mut extended = true;
        let mut class = FileIdExtdDirectoryRestartInfo;
        loop {
            // SAFETY: the buffer is 8-byte aligned and `bytes` long.
            let ok = unsafe { GetFileInformationByHandleEx(h.0, class, buf.as_mut_ptr() as *mut _, bytes) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_NO_MORE_FILES {
                    break;
                }
                if extended
                    && class == FileIdExtdDirectoryRestartInfo
                    && matches!(err, ERROR_INVALID_PARAMETER | ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED)
                {
                    // FAT, exFAT and some network drives: no file IDs, plain listing instead.
                    extended = false;
                    class = FileFullDirectoryRestartInfo;
                    continue;
                }
                return Err(std::io::Error::from_raw_os_error(err as i32));
            }
            class = if extended { FileIdExtdDirectoryInfo } else { FileFullDirectoryInfo };
            // SAFETY: the system filled the buffer with a chain of entries of the requested class.
            unsafe { parse_entries(buf.as_ptr() as *const u8, extended, &mut out) };
        }
        Ok(out)
    })
}

unsafe fn parse_entries(base: *const u8, extended: bool, out: &mut Vec<RawEntry>) {
    let mut off = 0usize;
    loop {
        let p = unsafe { base.add(off) };
        let (next, attrs, alloc, size, written, name, id) = if extended {
            let info = unsafe { &*(p as *const FILE_ID_EXTD_DIR_INFO) };
            let name_ptr = unsafe { p.add(std::mem::offset_of!(FILE_ID_EXTD_DIR_INFO, FileName)) as *const u16 };
            let name = unsafe { std::slice::from_raw_parts(name_ptr, info.FileNameLength as usize / 2) };
            (
                info.NextEntryOffset,
                info.FileAttributes,
                info.AllocationSize,
                info.EndOfFile,
                info.LastWriteTime,
                name,
                Some(u128::from_le_bytes(info.FileId.Identifier)),
            )
        } else {
            let info = unsafe { &*(p as *const FILE_FULL_DIR_INFO) };
            let name_ptr = unsafe { p.add(std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName)) as *const u16 };
            let name = unsafe { std::slice::from_raw_parts(name_ptr, info.FileNameLength as usize / 2) };
            (info.NextEntryOffset, info.FileAttributes, info.AllocationSize, info.EndOfFile, info.LastWriteTime, name, None)
        };
        let is_dot = name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16];
        if !is_dot {
            out.push(RawEntry {
                name: String::from_utf16_lossy(name),
                attrs,
                alloc: alloc.max(0) as u64,
                size: size.max(0) as u64,
                modified: filetime_to_unix(written),
                id: id.filter(|&v| v != 0),
            });
        }
        if next == 0 {
            break;
        }
        off += next as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_a_folder_and_counts_hard_links_once_only_under_windows() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        std::fs::create_dir(&a).unwrap();
        std::fs::write(a.join("one.bin"), vec![1u8; 300_000]).unwrap();
        std::fs::write(dir.path().join("two.bin"), vec![2u8; 100_000]).unwrap();
        std::fs::hard_link(a.join("one.bin"), dir.path().join("link.bin")).unwrap();
        let progress = Progress::default();
        let tree = scan(dir.path(), &ScanOptions::interactive(), &progress);
        assert_eq!(tree.total_files(), 3);
        // Outside the Windows folder every link is counted, like Explorer does.
        assert!(tree.nodes[0].size >= 700_000);
        let a_id = tree.find(&a.to_string_lossy()).unwrap();
        assert_eq!(tree.nodes[a_id as usize].files, 1);
        assert_eq!(tree.path_of(a_id).to_lowercase(), a.to_string_lossy().to_lowercase());
        assert_eq!(tree.top_files.first().map(|t| t.1.size), Some(300_000));
    }

    #[test]
    fn does_not_follow_junction_like_links() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("x.bin"), vec![0u8; 50_000]).unwrap();
        // A directory symlink needs Developer Mode or admin; skip quietly when not allowed.
        if std::os::windows::fs::symlink_dir(&real, dir.path().join("link")).is_err() {
            return;
        }
        let tree = scan(dir.path(), &ScanOptions::interactive(), &Progress::default());
        assert_eq!(tree.total_files(), 1);
        let link = tree.find(&dir.path().join("link").to_string_lossy()).unwrap();
        assert_eq!(tree.nodes[link as usize].flags & FLAG_LINK, FLAG_LINK);
    }
}
