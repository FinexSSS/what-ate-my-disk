//! The drives on this PC, with their size and free space.

use serde::Serialize;
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};

use crate::util::{from_wide, system_drive, wide};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveInfo {
    /// "C:"
    pub letter: String,
    /// "C:\"
    pub root: String,
    pub label: String,
    pub file_system: String,
    pub total: u64,
    pub free: u64,
    /// "fixed" or "removable"
    pub kind: String,
    pub is_system: bool,
}

impl DriveInfo {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }
}

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;

/// Fixed and removable drives that are ready. Network, CD and RAM drives are left out.
pub fn list_drives() -> Vec<DriveInfo> {
    let _quiet = QuietErrors::new();
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    let sys = system_drive();
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = format!("{}:", (b'A' + i as u8) as char);
        if let Some(d) = drive_info(&letter, &sys) {
            out.push(d);
        }
    }
    out
}

pub fn drive_info(letter: &str, system: &str) -> Option<DriveInfo> {
    let root = format!("{letter}\\");
    let root_w = wide(&root);
    // SAFETY: NUL-terminated root path.
    let kind = match unsafe { GetDriveTypeW(root_w.as_ptr()) } {
        DRIVE_FIXED => "fixed",
        DRIVE_REMOVABLE => "removable",
        _ => return None,
    };
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: plain out-parameters.
    if unsafe { GetDiskFreeSpaceExW(root_w.as_ptr(), &mut avail, &mut total, &mut free) } == 0 || total == 0 {
        return None;
    }
    let mut label = [0u16; 261];
    let mut fs = [0u16; 261];
    let (mut serial, mut maxlen, mut flags) = (0u32, 0u32, 0u32);
    // SAFETY: buffers and their lengths match.
    unsafe {
        GetVolumeInformationW(
            root_w.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            &mut serial,
            &mut maxlen,
            &mut flags,
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    };
    Some(DriveInfo {
        letter: letter.to_string(),
        root,
        label: from_wide(&label),
        file_system: from_wide(&fs),
        total,
        free,
        kind: kind.into(),
        is_system: letter.eq_ignore_ascii_case(system),
    })
}

/// Stops Windows from showing "There is no disk in the drive" dialogs while we look.
struct QuietErrors(u32);

impl QuietErrors {
    fn new() -> Self {
        use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetThreadErrorMode};
        let mut old = 0;
        // SAFETY: plain out-parameter.
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut old) };
        QuietErrors(old)
    }
}

impl Drop for QuietErrors {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Diagnostics::Debug::SetThreadErrorMode;
        unsafe { SetThreadErrorMode(self.0, std::ptr::null_mut()) };
    }
}
