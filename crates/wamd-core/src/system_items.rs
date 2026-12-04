//! Space Windows uses that people cannot normally see, explained in plain words, with the
//! official way to shrink each one (or a clear "leave this alone").

use serde::Serialize;

use crate::helper::Verb;
use crate::scan::{FLAG_DENIED, ScanTree};
use crate::util::{env_path, system_drive, system_root, wide};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemAction {
    /// Helper verb (see [`Verb::parse`]).
    pub verb: String,
    pub label: String,
    /// What the user gives up, shown in the confirmation.
    pub consequence: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemItem {
    pub id: String,
    pub title: String,
    pub what: String,
    /// Bytes on disk, when known.
    pub size: Option<u64>,
    /// Why the size is missing or approximate.
    pub size_note: String,
    /// "Is it safe to remove?"
    pub safety: String,
    /// "How do I get it back?"
    pub restore: String,
    /// "action" (can be shrunk with an official tool), "info" (Windows manages it) or "never"
    pub level: String,
    pub actions: Vec<SystemAction>,
    /// A Windows settings page that manages it (ms-settings: link or control panel tool).
    pub settings: Option<(String, String)>,
    /// Shown prominently because something looks wrong.
    pub warning: Option<String>,
}

/// Size of one file from its folder listing (the file itself is never opened).
pub fn file_size(path: &str) -> Option<u64> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};
    let w = wide(path);
    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    // SAFETY: NUL-terminated path; the find handle is closed.
    let h = unsafe { FindFirstFileW(w.as_ptr(), &mut data) };
    if h == INVALID_HANDLE_VALUE {
        return None;
    }
    unsafe { FindClose(h) };
    Some(((data.nFileSizeHigh as u64) << 32) | data.nFileSizeLow as u64)
}

/// Items in the Recycle Bin of one drive ("C:\") or, with None, of all drives: (bytes, items).
pub fn recycle_bin_size(root: Option<&str>) -> (u64, u64) {
    use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
    let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, i64Size: 0, i64NumItems: 0 };
    let w = root.map(wide);
    let ptr = w.as_ref().map_or(std::ptr::null(), |w| w.as_ptr());
    // SAFETY: NULL root means every drive; otherwise a NUL-terminated root path.
    let hr = unsafe { SHQueryRecycleBinW(ptr, &mut info) };
    if hr < 0 { (0, 0) } else { (info.i64Size.max(0) as u64, info.i64NumItems.max(0) as u64) }
}

/// Empties the Recycle Bin of one drive ("C:\") or, with None, of every drive.
pub fn empty_recycle_bin(root: Option<&str>) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW};
    let w = root.map(wide);
    let ptr = w.as_ref().map_or(std::ptr::null(), |w| w.as_ptr());
    // SAFETY: NULL window; NULL root (all drives) or a NUL-terminated root path.
    let hr = unsafe {
        SHEmptyRecycleBinW(std::ptr::null_mut(), ptr, SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND)
    };
    // E_UNEXPECTED is returned when it was already empty.
    if hr >= 0 || hr == 0x8000_FFFFu32 as i32 { Ok(()) } else { Err(format!("Windows could not empty it (0x{hr:08X}).")) }
}

/// Folder totals saved with the last check (path key -> (path, bytes, files)).
pub type Snapshot = std::collections::HashMap<String, (String, u64, u64)>;

struct Sizer<'a> {
    tree: Option<&'a ScanTree>,
    snapshot: Option<&'a Snapshot>,
}

impl Sizer<'_> {
    /// (size, note). Uses the latest scan; folders Windows keeps private have no size.
    fn folder(&self, path: &str) -> (Option<u64>, String) {
        let Some(tree) = self.tree else {
            return match self.snapshot.and_then(|s| s.get(&crate::util::path_key(path))) {
                Some((_, bytes, _)) => (Some(*bytes), "From the last check.".into()),
                None if self.snapshot.is_some() => (None, "Less than 32 MB, or private to Windows.".into()),
                None => (None, "Check your drives first to see this size.".into()),
            };
        };
        match tree.find(path) {
            Some(id) => {
                let n = &tree.nodes[id as usize];
                if n.flags & FLAG_DENIED != 0 {
                    (None, "Windows keeps this folder private, so its size cannot be read without administrator rights.".into())
                } else if n.denied_below > 0 {
                    (Some(n.alloc), "At least this much; some parts are private.".into())
                } else {
                    (Some(n.alloc), String::new())
                }
            }
            None => (Some(0), String::new()),
        }
    }

    fn folders(&self, paths: &[String]) -> (Option<u64>, String) {
        let mut total = 0u64;
        let mut known = false;
        let mut note = String::new();
        for p in paths {
            let (s, n) = self.folder(p);
            if let Some(s) = s {
                total += s;
                known = true;
            }
            if note.is_empty() {
                note = n;
            }
        }
        (known.then_some(total), note)
    }
}

fn action(verb: Verb, label: &str, consequence: &str) -> SystemAction {
    SystemAction { verb: verb.as_arg(), label: label.into(), consequence: consequence.into() }
}

/// Windows' hidden space on the system drive. `tree` is the latest scan of that drive, if any.
pub fn system_items(tree: Option<&ScanTree>, snapshot: Option<&Snapshot>) -> Vec<SystemItem> {
    let sys = system_drive();
    let win = system_root().to_string_lossy().to_string();
    let pd = env_path("ProgramData").map_or_else(|| format!(r"{sys}\ProgramData"), |p| p.to_string_lossy().to_string());
    let sizer = Sizer { tree, snapshot };
    let mut out = Vec::new();

    let hiber = file_size(&format!(r"{sys}\hiberfil.sys"));
    if let Some(size) = hiber {
        out.push(SystemItem {
            id: "hibernation".into(),
            title: "Hibernation file".into(),
            what: "Windows copies your open work here so the PC can hibernate, and uses it to start up faster.".into(),
            size: Some(size),
            size_note: String::new(),
            safety: "Safe to shrink. Making it smaller keeps fast start-up but turns off Hibernate. Turning it off also turns off fast start-up, so the PC starts a little slower.".into(),
            restore: "You can turn it back on here at any time.".into(),
            level: "action".into(),
            actions: vec![
                action(Verb::HibernateReduced, "Make it smaller", "Hibernate will no longer be available. Fast start-up keeps working."),
                action(Verb::HibernateOff, "Turn it off", "Hibernate and fast start-up are turned off. The PC may start a little slower."),
            ],
            settings: None,
            warning: None,
        });
    } else if tree.is_some() || snapshot.is_some() {
        out.push(SystemItem {
            id: "hibernation-off".into(),
            title: "Hibernation is off".into(),
            what: "There is no hibernation file on this PC, so it takes no space.".into(),
            size: Some(0),
            size_note: String::new(),
            safety: String::new(),
            restore: "Turn it back on if you want Hibernate and fast start-up.".into(),
            level: "info".into(),
            actions: vec![action(Verb::HibernateOn, "Turn hibernation back on", "Windows creates the hibernation file again.")],
            settings: None,
            warning: None,
        });
    }

    let page: u64 = ["pagefile.sys", "swapfile.sys"].iter().filter_map(|f| file_size(&format!(r"{sys}\{f}"))).sum();
    if page > 0 {
        out.push(SystemItem {
            id: "pagefile".into(),
            title: "Page file".into(),
            what: "Windows uses this as extra memory when apps need more than the PC has.".into(),
            size: Some(page),
            size_note: String::new(),
            safety: "Leave this to Windows. Making it smaller by hand can make apps crash when memory runs low.".into(),
            restore: String::new(),
            level: "never".into(),
            actions: Vec::new(),
            settings: None,
            warning: None,
        });
    }

    let old: Vec<String> =
        ["Windows.old", "$Windows.~BT", "$Windows.~WS", "$WinREAgent"].iter().map(|n| format!(r"{sys}\{n}")).collect();
    let (old_size, old_note) = sizer.folders(&old);
    if old_size.is_some_and(|s| s > 0) || std::path::Path::new(&old[0]).exists() {
        out.push(SystemItem {
            id: "old-windows".into(),
            title: "Previous version of Windows".into(),
            what: "After a big Windows update, Windows keeps the old version for about 10 days so you can go back.".into(),
            size: old_size,
            size_note: old_note,
            safety: "Safe to remove once the new version works well for you, and you have copied anything you need from the old one.".into(),
            restore: "Cannot be undone: you will no longer be able to go back to the previous version of Windows.".into(),
            level: "action".into(),
            actions: vec![action(
                Verb::cleanmgr(&["Previous Installations", "Temporary Setup Files", "Windows Upgrade Log Files"]).unwrap(),
                "Remove with Disk Cleanup",
                "You can no longer go back to the previous version of Windows.",
            )],
            settings: None,
            warning: None,
        });
    }

    let (upd_size, upd_note) = sizer.folders(&[format!(r"{win}\SoftwareDistribution\Download")]);
    out.push(SystemItem {
        id: "update-leftovers".into(),
        title: "Windows Update leftovers".into(),
        what: "Update files Windows downloaded and older copies of updated system parts it keeps just in case.".into(),
        size: upd_size,
        size_note: if upd_note.is_empty() {
            "Only the download folder is counted; Disk Cleanup works out the rest itself.".into()
        } else {
            upd_note
        },
        safety: "Safe. Disk Cleanup and DISM are Microsoft's own tools and only remove what Windows no longer needs.".into(),
        restore: "After this you cannot uninstall updates that are already installed.".into(),
        level: "action".into(),
        actions: vec![
            action(
                Verb::cleanmgr(&["Update Cleanup", "Delivery Optimization Files"]).unwrap(),
                "Clean with Disk Cleanup",
                "Installed updates can no longer be uninstalled.",
            ),
            action(
                Verb::DismComponentCleanup,
                "Deep clean of update components (10-30 minutes)",
                "Installed updates can no longer be uninstalled. This takes a while; keep the PC on.",
            ),
        ],
        settings: None,
        warning: None,
    });

    let mut dump_paths = vec![format!(r"{win}\Minidump"), format!(r"{win}\LiveKernelReports"), format!(r"{pd}\Microsoft\Windows\WER")];
    let (mut dump_size, dump_note) = sizer.folders(&dump_paths);
    if let Some(m) = file_size(&format!(r"{win}\MEMORY.DMP")) {
        dump_size = Some(dump_size.unwrap_or(0) + m);
        dump_paths.push(format!(r"{win}\MEMORY.DMP"));
    }
    out.push(SystemItem {
        id: "crash-reports".into(),
        title: "Crash reports and dumps".into(),
        what: "Files Windows writes when an app or Windows itself crashes, in case someone investigates the crash.".into(),
        size: dump_size,
        size_note: dump_note,
        safety: "Safe unless a technician asked you to keep them.".into(),
        restore: "Cannot be undone, but they are only needed to investigate old crashes.".into(),
        level: "action".into(),
        actions: vec![action(
            Verb::cleanmgr(&["Windows Error Reporting Files", "System error memory dump files", "System error minidump files"]).unwrap(),
            "Remove with Disk Cleanup",
            "Old crash reports can no longer be sent to Microsoft or a technician.",
        )],
        settings: None,
        warning: None,
    });

    let (wt_size, wt_note) = sizer.folders(&[format!(r"{win}\Temp")]);
    out.push(SystemItem {
        id: "windows-temp".into(),
        title: "Windows temporary files".into(),
        what: "Temporary files left by Windows and by installers.".into(),
        size: wt_size,
        size_note: wt_note,
        safety: "Safe. Disk Cleanup only removes files that are no longer in use.".into(),
        restore: "Not needed: Windows recreates temporary files when it needs them.".into(),
        level: "action".into(),
        actions: vec![action(Verb::cleanmgr(&["Temporary Files"]).unwrap(), "Clean with Disk Cleanup", "Nothing you use is lost.")],
        settings: None,
        warning: None,
    });

    let (drv_size, drv_note) = sizer.folders(&[format!(r"{win}\System32\DriverStore\FileRepository")]);
    out.push(SystemItem {
        id: "driver-store".into(),
        title: "Device driver copies".into(),
        what: "Copies of drivers for your devices, including older versions of graphics drivers.".into(),
        size: drv_size,
        size_note: drv_note,
        safety: "Disk Cleanup only removes old driver packages that are no longer used.".into(),
        restore: "You cannot roll back to the removed driver versions.".into(),
        level: "action".into(),
        actions: vec![action(
            Verb::cleanmgr(&["Device Driver Packages"]).unwrap(),
            "Remove old drivers with Disk Cleanup",
            "Removed driver versions cannot be rolled back to.",
        )],
        settings: None,
        warning: None,
    });

    out.push(SystemItem {
        id: "restore-points".into(),
        title: "Restore points".into(),
        what: "Snapshots Windows takes so you can undo system changes. They live in a private folder apps cannot measure.".into(),
        size: None,
        size_note: "Windows keeps this private. It is part of the hidden space shown on the drive.".into(),
        safety: "Keep them. If they take too much space, lower the limit in System Protection instead of deleting them.".into(),
        restore: String::new(),
        level: "info".into(),
        actions: Vec::new(),
        settings: Some(("Open System Protection".into(), "SystemPropertiesProtection.exe".into())),
        warning: None,
    });

    let edb = file_size(&format!(r"{pd}\Microsoft\Search\Data\Applications\Windows\Windows.edb"));
    let big_edb = edb.is_some_and(|s| s > 4 << 30);
    out.push(SystemItem {
        id: "search-index".into(),
        title: "Windows Search index".into(),
        what: "The list Windows keeps so searching your files is fast.".into(),
        size: edb,
        size_note: if edb.is_none() { "Windows keeps this private.".into() } else { String::new() },
        safety: "Do not delete it by hand. If it is huge, rebuilding it in Indexing Options makes it small again.".into(),
        restore: "Windows rebuilds the index by itself.".into(),
        level: "info".into(),
        actions: Vec::new(),
        settings: Some(("Open Indexing Options".into(), "control.exe srchadmin.dll".into())),
        warning: big_edb.then(|| "The search index is unusually large. Rebuilding it usually fixes this.".into()),
    });

    let cam = file_size(&format!(r"{pd}\Microsoft\Windows\CapabilityAccessManager\CapabilityAccessManager.db-wal"));
    if cam.is_some_and(|s| s > 1 << 30) {
        out.push(SystemItem {
            id: "capability-bug".into(),
            title: "A known Windows bug is filling the disk".into(),
            what: "In 2025-2026 a Windows bug made the file CapabilityAccessManager.db-wal grow to hundreds of gigabytes.".into(),
            size: cam,
            size_note: String::new(),
            safety: "Do not delete it by hand. Install the latest Windows updates (the July 2026 update fixed it) and restart.".into(),
            restore: String::new(),
            level: "info".into(),
            actions: Vec::new(),
            settings: Some(("Open Windows Update".into(), "ms-settings:windowsupdate".into())),
            warning: Some("This file is far larger than normal.".into()),
        });
    }

    let (cbs_size, _) = sizer.folders(&[format!(r"{win}\Logs\CBS")]);
    if cbs_size.is_some_and(|s| s > 2 << 30) {
        out.push(SystemItem {
            id: "cbs-logs".into(),
            title: "Very large Windows update logs".into(),
            what: "Windows writes these logs while installing updates. Gigabytes of them usually mean an update keeps failing.".into(),
            size: cbs_size,
            size_note: String::new(),
            safety: "Run Windows Update and its troubleshooter first; the logs stop growing once the update succeeds.".into(),
            restore: String::new(),
            level: "info".into(),
            actions: Vec::new(),
            settings: Some(("Open troubleshooters".into(), "ms-settings:troubleshoot".into())),
            warning: Some("These logs are much larger than normal.".into()),
        });
    }

    let disks = virtual_disks();
    if !disks.is_empty() {
        let total: u64 = disks.iter().map(|d| d.1).sum();
        let names: Vec<String> = disks.iter().map(|d| d.0.clone()).collect();
        out.push(SystemItem {
            id: "virtual-disks".into(),
            title: "Linux (WSL) and Docker virtual disks".into(),
            what: format!("Virtual disks of Linux or Docker: {}. They grow as you use them but never shrink by themselves.", names.join(", ")),
            size: Some(total),
            size_note: String::new(),
            safety: "Do not delete them: everything inside Linux or Docker is stored there. To shrink one, first remove what you no longer need inside it (for Docker: Troubleshoot > Clean / Purge data), then run \"wsl --shutdown\" and compact the disk with Optimize-VHD or diskpart.".into(),
            restore: String::new(),
            level: "info".into(),
            actions: Vec::new(),
            settings: None,
            warning: None,
        });
    }

    let (inst_size, inst_note) = sizer.folders(&[format!(r"{win}\Installer")]);
    out.push(SystemItem {
        id: "installer-cache".into(),
        title: "Program installer cache".into(),
        what: "Programs need these files to update, repair or uninstall themselves.".into(),
        size: inst_size,
        size_note: inst_note,
        safety: "Never delete these by hand. Missing files can stop programs from updating or uninstalling.".into(),
        restore: String::new(),
        level: "never".into(),
        actions: Vec::new(),
        settings: None,
        warning: None,
    });

    let (sxs_size, _) = sizer.folders(&[format!(r"{win}\WinSxS")]);
    out.push(SystemItem {
        id: "component-store".into(),
        title: "Windows component store (WinSxS)".into(),
        what: "Parts of Windows kept for updates and repairs. File Explorer shows it much bigger than it is, because most files are shared with the rest of Windows.".into(),
        size: sxs_size,
        size_note: "Shared files are counted only once here.".into(),
        safety: "Never delete anything here by hand: Windows can stop starting. Use \"Windows Update leftovers\" above instead.".into(),
        restore: String::new(),
        level: "never".into(),
        actions: Vec::new(),
        settings: None,
        warning: None,
    });

    out.push(SystemItem {
        id: "reserved-storage".into(),
        title: "Reserved storage".into(),
        what: "Windows keeps about 7 GB aside so updates can always install. It is part of the space Windows uses.".into(),
        size: None,
        size_note: "Windows manages this amount itself.".into(),
        safety: "Leave it alone. It stops updates from failing when the disk is nearly full.".into(),
        restore: String::new(),
        level: "info".into(),
        actions: Vec::new(),
        settings: None,
        warning: None,
    });
    out
}

/// WSL and Docker virtual disk files of this user: (short name, bytes on disk).
pub fn virtual_disks() -> Vec<(String, u64)> {
    let Some(local) = env_path("LOCALAPPDATA") else { return Vec::new() };
    let mut out = Vec::new();
    let mut add = |name: String, path: std::path::PathBuf| {
        if let Some(size) = file_size(&path.to_string_lossy())
            && size > 0 {
                out.push((name, size));
            }
    };
    for (name, rel) in [("Docker", r"Docker\wsl\disk\docker_data.vhdx"), ("Docker", r"Docker\wsl\data\ext4.vhdx")] {
        add(name.to_string(), local.join(rel));
    }
    for base in [local.join("Packages"), local.join("wsl")] {
        let Ok(entries) = std::fs::read_dir(&base) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let disk = if base.ends_with("Packages") { e.path().join("LocalState").join("ext4.vhdx") } else { e.path().join("ext4.vhdx") };
            if disk.is_file() {
                let short = name.split('_').next().unwrap_or(&name).rsplit('.').next().unwrap_or(&name).to_string();
                add(format!("Linux ({short})"), disk);
            }
        }
    }
    out
}

/// How much free space the next Windows feature update needs, in bytes (Microsoft's guidance:
/// about 6-11 GB for feature updates, 2-3 GB for monthly updates).
pub const FEATURE_UPDATE_NEEDS: u64 = 11 << 30;
pub const MONTHLY_UPDATE_NEEDS: u64 = 3 << 30;
