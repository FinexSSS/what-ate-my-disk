//! Small Win32 helpers for the agent.

use std::path::PathBuf;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub use wamd_core::util::wide;

pub fn single_instance() -> bool {
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = wide("Local\\WhatAteMyDiskAgent");
    // SAFETY: the mutex handle is kept open for the life of the process on purpose.
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    !h.is_null() && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS
}

pub fn find_agent() -> Option<HWND> {
    let class = wide(wamd_core::AGENT_WINDOW_CLASS);
    // SAFETY: NUL-terminated class name.
    let h = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    (!h.is_null()).then_some(h)
}

pub fn post(h: HWND, msg: u32) {
    // SAFETY: posting to a window handle; harmless if it no longer exists.
    unsafe { PostMessageW(h, msg, 0, 0) };
}

pub fn dpi_aware() {
    use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

pub fn dpi_of(h: HWND) -> u32 {
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    let d = unsafe { GetDpiForWindow(h) };
    if d == 0 { 96 } else { d }
}

pub fn scale(v: i32, dpi: u32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

/// The main app, next to this program.
pub fn app_exe() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let p = me.parent()?.join("what-ate-my-disk.exe");
    p.is_file().then_some(p)
}

/// Opens the app, optionally on a page ("whatgrew", "clean", "home").
pub fn open_app(page: Option<&str>) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let Some(exe) = app_exe() else { return };
    let file = wide(&exe);
    let verb = wide("open");
    let params = wide(page.map(|p| format!("--page {p}")).unwrap_or_default());
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), params.as_ptr(), std::ptr::null(), SW_SHOWNORMAL) };
}

/// Opens a Windows settings page or tool by command.
pub fn open_uri(uri: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let file = wide(uri);
    let verb = wide("open");
    unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
}

/// True when Windows apps use the light theme.
pub fn light_theme() -> bool {
    use wamd_core::reg::{HKEY_CURRENT_USER, Key};
    Key::open(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.dword("AppsUseLightTheme"))
        .is_none_or(|v| v != 0)
}

pub fn font(px: i32, weight: u32) -> HFONT {
    let face = wide("Segoe UI Variable Text");
    // SAFETY: plain GDI object creation; deleted by the caller.
    let f = unsafe {
        CreateFontW(-px, 0, 0, 0, weight as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr())
    };
    if !f.is_null() {
        return f;
    }
    let face = wide("Segoe UI");
    unsafe { CreateFontW(-px, 0, 0, 0, weight as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr()) }
}

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

/// Gives memory back to Windows after a scan.
pub fn trim_memory() {
    use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    unsafe { K32EmptyWorkingSet(GetCurrentProcess()) };
}

/// "42.1 GB", using 1024-based units like File Explorer.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} bytes")
    } else if v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

pub fn app_icon(px: i32) -> HICON {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    // SAFETY: icon resource 1 is embedded by build.rs; falls back to the stock icon.
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let h = LoadImageW(inst, 1 as _, IMAGE_ICON, px, px, LR_DEFAULTCOLOR);
        if !h.is_null() { h as HICON } else { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) }
    }
}
