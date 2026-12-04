//! Small helpers shared by every module: wide strings, paths, folders and time.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// A NUL-terminated UTF-16 copy of `s`, for Win32 calls.
pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// Reads a UTF-16 buffer up to its first NUL.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// The path with a `\\?\` prefix so that paths longer than 260 characters work.
pub fn long_path(p: &Path) -> Vec<u16> {
    let s = p.as_os_str().to_string_lossy();
    if s.starts_with(r"\\?\") {
        wide(&*s)
    } else if let Some(unc) = s.strip_prefix(r"\\") {
        wide(format!(r"\\?\UNC\{unc}"))
    } else {
        wide(format!(r"\\?\{s}"))
    }
}

/// Removes a `\\?\` or `\\?\UNC\` prefix, as returned by GetFinalPathNameByHandleW.
pub fn strip_verbatim(s: &str) -> String {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.to_string()
    }
}

/// Case-insensitive comparison key for a Windows path: lower case, backslashes,
/// no trailing separator.
pub fn path_key(p: &str) -> String {
    let mut s = strip_verbatim(p).replace('/', "\\").to_lowercase();
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

/// True when `child` is strictly inside `parent` (both compared with [`path_key`]).
pub fn is_strictly_inside(child: &str, parent: &str) -> bool {
    let c = path_key(child);
    let p = path_key(parent);
    if p.ends_with('\\') {
        c.len() > p.len() && c.starts_with(&p)
    } else {
        c.len() > p.len() + 1 && c.starts_with(&p) && c.as_bytes()[p.len()] == b'\\'
    }
}

/// True when `child` equals `parent` or is inside it.
pub fn is_same_or_inside(child: &str, parent: &str) -> bool {
    path_key(child) == path_key(parent) || is_strictly_inside(child, parent)
}

pub fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Converts a FILETIME (100 ns ticks since 1601) to Unix seconds.
pub fn filetime_to_unix(ft: i64) -> i64 {
    const EPOCH_DIFF: i64 = 116_444_736_000_000_000;
    if ft <= EPOCH_DIFF { 0 } else { (ft - EPOCH_DIFF) / 10_000_000 }
}

pub fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The user's personal folders that Windows can move (Downloads, Pictures and so on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnownFolder {
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Videos,
    Music,
}

pub fn known_folder(kind: KnownFolder) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::*;
    let id = match kind {
        KnownFolder::Desktop => FOLDERID_Desktop,
        KnownFolder::Documents => FOLDERID_Documents,
        KnownFolder::Downloads => FOLDERID_Downloads,
        KnownFolder::Pictures => FOLDERID_Pictures,
        KnownFolder::Videos => FOLDERID_Videos,
        KnownFolder::Music => FOLDERID_Music,
    };
    let mut out: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: `out` receives a CoTaskMem string that is freed below.
    let hr = unsafe { SHGetKnownFolderPath(&id, 0, std::ptr::null_mut(), &mut out) };
    if hr < 0 || out.is_null() {
        if !out.is_null() {
            unsafe { CoTaskMemFree(out as *const _) };
        }
        return None;
    }
    let mut len = 0usize;
    // SAFETY: SHGetKnownFolderPath returns a NUL-terminated string.
    while unsafe { *out.add(len) } != 0 {
        len += 1;
    }
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(out, len) });
    unsafe { CoTaskMemFree(out as *const _) };
    Some(PathBuf::from(s))
}

pub fn all_personal_folders() -> Vec<PathBuf> {
    [
        KnownFolder::Desktop,
        KnownFolder::Documents,
        KnownFolder::Downloads,
        KnownFolder::Pictures,
        KnownFolder::Videos,
        KnownFolder::Music,
    ]
    .into_iter()
    .filter_map(known_folder)
    .collect()
}

/// Folders kept in sync with a cloud service. Deleting a file here deletes it everywhere.
pub fn cloud_roots() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
        .iter()
        .filter_map(|v| env_path(v))
        .collect();
    if let Some(home) = env_path("USERPROFILE") {
        for name in ["Google Drive", "My Drive", "Dropbox", "iCloudDrive", "Box", "MEGA"] {
            let p = home.join(name);
            if p.is_dir() {
                out.push(p);
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Where the app keeps its history database, settings and log.
pub fn data_dir() -> PathBuf {
    let base = env_path("LOCALAPPDATA").unwrap_or_else(std::env::temp_dir);
    let dir = base.join("WhatAteMyDisk");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// A shared folder only administrators can write, used for results of the elevated helper.
pub fn helper_dir() -> PathBuf {
    env_path("ProgramData").unwrap_or_else(|| PathBuf::from(r"C:\ProgramData")).join("WhatAteMyDisk")
}

pub fn system_root() -> PathBuf {
    env_path("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

/// "C:" for the drive Windows runs from.
pub fn system_drive() -> String {
    std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_uppercase()
}

/// The user's temporary folder (GetTempPath2W), without a trailing backslash.
pub fn user_temp() -> PathBuf {
    use windows_sys::Win32::Storage::FileSystem::GetTempPath2W;
    let mut buf = [0u16; 512];
    // SAFETY: the buffer length is passed correctly.
    let n = unsafe { GetTempPath2W(buf.len() as u32, buf.as_mut_ptr()) } as usize;
    if n == 0 || n >= buf.len() {
        return std::env::temp_dir();
    }
    let s = from_wide(&buf[..n]);
    PathBuf::from(s.trim_end_matches('\\'))
}

/// Seconds since the user last touched the keyboard or mouse.
pub fn idle_seconds() -> u64 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: plain out-parameter.
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return 0;
    }
    let now = unsafe { GetTickCount() };
    (now.wrapping_sub(info.dwTime) / 1000) as u64
}

/// True when the PC runs on battery.
pub fn on_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    // SAFETY: plain out-parameter.
    if unsafe { GetSystemPowerStatus(&mut s) } == 0 {
        return false;
    }
    s.ACLineStatus == 0
}

/// True when a full-screen app, a presentation or Focus asks not to be disturbed.
pub fn user_busy() -> bool {
    use windows_sys::Win32::UI::Shell::SHQueryUserNotificationState;
    let mut state = 0;
    // SAFETY: plain out-parameter.
    if unsafe { SHQueryUserNotificationState(&mut state) } < 0 {
        return false;
    }
    // QUNS_ACCEPTS_NOTIFICATIONS = 5, QUNS_APP = 7 (an app asked for quiet but notifications pass).
    !(state == 5 || state == 7)
}

/// Opens File Explorer at the folder that holds `path`, with that file or folder selected.
///
/// Uses the shell directly rather than "explorer.exe /select,...": Explorer's command line
/// replaces anything that looks like %NAME% with a variable, so a folder literally named
/// "%LOCALAPPDATA%" (which some apps create by mistake) would send it to the wrong place.
pub fn show_in_explorer(path: &Path) -> Result<(), String> {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
        use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
        let w = wide(&path);
        // SAFETY: COM is initialised for this thread only; the item list is freed below.
        unsafe {
            let hr = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let pidl = ILCreateFromPathW(w.as_ptr());
            let result = if pidl.is_null() {
                Err("Windows could not find that location.".to_string())
            } else {
                let r = SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0);
                ILFree(pidl);
                if r >= 0 { Ok(()) } else { Err(format!("File Explorer could not open it (0x{r:08X}).")) }
            };
            if hr >= 0 {
                CoUninitialize();
            }
            result
        }
    })
    .join()
    .map_err(|_| "File Explorer could not be opened.".to_string())?
}

/// Lowers the current thread's CPU, disk and memory priority (for background work).
pub fn background_thread() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    // SAFETY: changes only this thread's priority.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
}

/// Whether this process runs with administrator rights.
pub fn is_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the token handle is closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            &mut elev as *mut _ as *mut _,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    unsafe { CloseHandle(token) };
    ok != 0 && elev.TokenIsElevated != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_checks() {
        assert!(is_strictly_inside(r"C:\Users\a\AppData\Local\Temp\x", r"c:\users\a\appdata\local\temp"));
        assert!(!is_strictly_inside(r"C:\Users\a\AppData\Local\Temp", r"C:\Users\a\AppData\Local\Temp"));
        assert!(!is_strictly_inside(r"C:\Users\a\AppData\Local\Temporary", r"C:\Users\a\AppData\Local\Temp"));
        assert!(is_strictly_inside(r"C:\x", r"C:\"));
        assert!(is_same_or_inside(r"\\?\C:\Users\a\", r"C:\Users\a"));
    }

    #[test]
    fn filetime() {
        assert_eq!(filetime_to_unix(116_444_736_000_000_000 + 10_000_000), 1);
        assert_eq!(filetime_to_unix(5), 0);
    }
}
