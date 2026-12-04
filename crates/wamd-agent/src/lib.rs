//! What Ate My Disk background agent.
//!
//! Runs inside the app's own program when it is started with `--agent`, without creating any
//! web view, so it stays small: it lives in the notification area, shows free space in its
//! tooltip and in an optional desktop widget, runs the daily check at a quiet moment, and sends
//! rare, calm notifications. With `--helper <verb>` the same program is instead the elevated
//! helper that runs one of Windows' own cleanup tools.

mod watch;
mod widget;
mod win;

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use wamd_core::drives::list_drives;
use wamd_core::settings::Settings;
use wamd_core::store::Store;
use wamd_core::util::now_unix;
use wamd_core::{AGENT_WINDOW_CLASS, MSG_RELOAD_SETTINGS, MSG_SCAN_FINISHED, MSG_SCAN_NOW, helper};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::watch::Notice;
use crate::widget::DriveRow;
use crate::win::{wide, dpi_of, scale};

const TRAY_MSG: u32 = WM_APP + 10;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const TIMER_TICK: usize = 1;
const TIMER_SCHEDULE: usize = 2;
const WIDGET_CLASS: &str = "WhatAteMyDiskWidget";

const CMD_OPEN: usize = 1;
const CMD_WIDGET: usize = 2;
const CMD_SCAN: usize = 3;
const CMD_QUIT: usize = 4;
const CMD_ON_TOP: usize = 5;
const CMD_HIDE_WIDGET: usize = 6;

struct App {
    main: HWND,
    widget: HWND,
    settings: Settings,
    settings_stamp: Option<std::time::SystemTime>,
    store: Option<Store>,
    rows: Vec<DriveRow>,
    scanning: bool,
    finished: Arc<Mutex<Option<Vec<Notice>>>>,
    taskbar_created: u32,
    last_notice_page: &'static str,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

/// Runs the elevated helper (`--helper <verb>`) and returns its exit code.
pub fn helper_main(args: &[String]) -> i32 {
    args.get(1).and_then(|v| helper::Verb::parse(v)).map_or(helper::EXIT_BAD_VERB, |v| helper::run(&v))
}

/// Runs the agent until the user stops it. `args` are the program arguments; `--scan-now` starts
/// a check right away.
pub fn run_agent(args: &[String]) {
    let scan_now = args.iter().any(|a| a == "--scan-now");
    if !win::single_instance() {
        if let Some(h) = win::find_agent() {
            win::post(h, MSG_RELOAD_SETTINGS);
            if scan_now {
                win::post(h, MSG_SCAN_NOW);
            }
        }
        return;
    }
    win::dpi_aware();
    unsafe { run(scan_now) };
}

unsafe fn register(class: &str, proc_: WNDPROC, shadow: bool) {
    let name = wide(class);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: if shadow { CS_DROPSHADOW | CS_DBLCLKS } else { 0 },
        lpfnWndProc: proc_,
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
        hIcon: win::app_icon(32),
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: name.as_ptr(),
        hIconSm: win::app_icon(16),
    };
    unsafe { RegisterClassExW(&wc) };
    std::mem::forget(name);
}

unsafe fn run(scan_now: bool) {
    unsafe {
        register(AGENT_WINDOW_CLASS, Some(main_proc), false);
        register(WIDGET_CLASS, Some(widget_proc), true);
        let class = wide(AGENT_WINDOW_CLASS);
        let title = wide("What Ate My Disk background");
        let main = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        );
        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let settings = Settings::load();
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                main,
                widget: std::ptr::null_mut(),
                settings,
                settings_stamp: Settings::modified(),
                store: Store::open().ok(),
                rows: Vec::new(),
                scanning: false,
                finished: Arc::new(Mutex::new(None)),
                taskbar_created,
                last_notice_page: "home",
            })
        });
        refresh();
        add_tray(main);
        apply_widget();
        SetTimer(main, TIMER_TICK, 60_000, None);
        SetTimer(main, TIMER_SCHEDULE, if scan_now { 1_000 } else { 120_000 }, None);
        if scan_now {
            win::post(main, MSG_SCAN_NOW);
        }
        win::trim_memory();
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn tray_data(main: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = main;
    nid.uID = 1;
    nid
}

fn copy_into(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

fn add_tray(main: HWND) {
    let mut nid = tray_data(main);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    nid.uCallbackMessage = TRAY_MSG;
    nid.hIcon = win::app_icon(unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi_of(main)) });
    copy_into(&mut nid.szTip, &tooltip());
    unsafe {
        Shell_NotifyIconW(NIM_ADD, &nid);
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &nid);
    }
}

use windows_sys::Win32::UI::HiDpi::GetSystemMetricsForDpi;

fn tooltip() -> String {
    with_app(|a| {
        let parts: Vec<String> = a.rows.iter().map(|d| format!("{} {} free", d.letter, win::size(d.free))).collect();
        let state = if a.scanning { " (checking…)" } else { "" };
        format!("What Ate My Disk{state}\n{}", parts.join("\n"))
    })
    .unwrap_or_else(|| "What Ate My Disk".into())
}

fn update_tray_tip() {
    let Some(main) = with_app(|a| a.main) else { return };
    let mut nid = tray_data(main);
    nid.uFlags = NIF_TIP | NIF_SHOWTIP;
    copy_into(&mut nid.szTip, &tooltip());
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

fn notify(n: &Notice) {
    let Some(main) = with_app(|a| {
        a.last_notice_page = n.page;
        a.main
    }) else {
        return;
    };
    let mut nid = tray_data(main);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
    copy_into(&mut nid.szInfoTitle, &watch::clip(&n.title, 48));
    copy_into(&mut nid.szInfo, &watch::clip(&n.body, 200));
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    with_app(|a| {
        if let Some(s) = &a.store {
            let _ = s.add_notice(n.kind, &n.drive, &n.title, &n.body);
        }
    });
}

/// Re-reads free space, the change since yesterday, and settings changed by the app.
fn refresh() {
    let drives = list_drives();
    with_app(|a| {
        let stamp = Settings::modified();
        if stamp != a.settings_stamp {
            a.settings = Settings::load();
            a.settings_stamp = stamp;
        }
        let now = now_unix();
        a.rows = drives
            .iter()
            .filter(|d| d.kind == "fixed" && !a.settings.skip_drives.iter().any(|s| s.eq_ignore_ascii_case(&d.letter)))
            .map(|d| {
                let day_change = a.store.as_ref().and_then(|s| {
                    let _ = s.add_sample(&d.letter, d.total, d.free);
                    let samples = s.samples(&d.letter, now - 30 * 3600).ok()?;
                    let first = samples.first().filter(|x| now - x.at >= 18 * 3600)?;
                    Some(d.used() as i64 - first.total.saturating_sub(first.free) as i64)
                });
                DriveRow {
                    letter: d.letter.clone(),
                    label: if d.is_system { "Windows".into() } else { d.label.clone() },
                    total: d.total,
                    free: d.free,
                    day_change,
                }
            })
            .collect();
    });
    // Nearly full drives are checked every minute; the notice itself is rate limited.
    let lows: Vec<Notice> = drives.iter().filter_map(watch::low_space).collect();
    for n in lows {
        let ok = with_app(|a| a.store.as_ref().is_some_and(|s| watch::allowed(s, &a.settings, &n))).unwrap_or(false);
        if ok {
            notify(&n);
        }
    }
    update_tray_tip();
    if let Some(w) = with_app(|a| a.widget)
        && !w.is_null() {
            resize_widget(w);
            unsafe { InvalidateRect(w, std::ptr::null(), 0) };
        }
}

fn start_scan(forced: bool) {
    let go = with_app(|a| {
        if a.scanning || !(a.settings.watch || forced) {
            return None;
        }
        let due = a.store.as_ref().is_some_and(|s| watch::scan_due(s, forced));
        if !due {
            return None;
        }
        a.scanning = true;
        Some((a.main as usize, a.settings.clone(), a.finished.clone()))
    })
    .flatten();
    let Some((main, settings, slot)) = go else { return };
    update_tray_tip();
    std::thread::spawn(move || {
        wamd_core::util::background_thread();
        let mut notices = watch::daily_check(&settings);
        notices.extend(watch::auto_clean(&settings));
        if let Ok(mut s) = slot.lock() {
            *s = Some(notices);
        }
        win::post(main as HWND, MSG_SCAN_FINISHED);
    });
}

fn scan_finished() {
    let notices = with_app(|a| {
        a.scanning = false;
        a.finished.lock().ok().and_then(|mut s| s.take()).unwrap_or_default()
    })
    .unwrap_or_default();
    refresh();
    // One notice at most; the most useful first.
    let order = ["runaway", "growth", "forecast", "autoclean"];
    let best = order.iter().find_map(|k| notices.iter().find(|n| n.kind == *k));
    if let Some(n) = best {
        let ok = with_app(|a| a.store.as_ref().is_some_and(|s| watch::allowed(s, &a.settings, n))).unwrap_or(false);
        if ok {
            notify(n);
        }
    }
    win::trim_memory();
}

fn apply_widget() {
    let (want, on_top, pos, main, existing, rows) =
        match with_app(|a| (a.settings.widget, a.settings.widget_on_top, a.settings.widget_pos, a.main, a.widget, a.rows.len())) {
            Some(v) => v,
            None => return,
        };
    unsafe {
        if !want {
            if !existing.is_null() {
                with_app(|a| a.widget = std::ptr::null_mut());
                DestroyWindow(existing);
            }
            return;
        }
        let w = if existing.is_null() {
            let dpi = dpi_of(main);
            let width = scale(widget::WIDTH, dpi);
            let (mut x, mut y) = pos.unwrap_or_else(|| widget::default_position(width));
            if !widget::on_screen(x, y) {
                (x, y) = widget::default_position(width);
            }
            let class = wide(WIDGET_CLASS);
            let title = wide("What Ate My Disk widget");
            let w = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                x,
                y,
                width,
                scale(widget::height(rows), dpi),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            );
            let round: u32 = 2; // DWMWCP_ROUND
            DwmSetWindowAttribute(w, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &round as *const u32 as *const _, 4);
            with_app(|a| a.widget = w);
            resize_widget(w);
            ShowWindow(w, SW_SHOWNOACTIVATE);
            w
        } else {
            existing
        };
        let z = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        SetWindowPos(w, z, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

fn resize_widget(w: HWND) {
    let rows = with_app(|a| a.rows.len()).unwrap_or(1);
    let dpi = dpi_of(w);
    unsafe {
        SetWindowPos(
            w,
            std::ptr::null_mut(),
            0,
            0,
            scale(widget::WIDTH, dpi),
            scale(widget::height(rows), dpi),
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn save_settings(change: impl FnOnce(&mut Settings)) {
    with_app(|a| {
        let mut s = Settings::load();
        change(&mut s);
        let _ = s.save();
        a.settings = s;
        a.settings_stamp = Settings::modified();
    });
}

fn menu(owner: HWND, for_widget: bool) {
    let (widget_on, on_top, scanning) =
        with_app(|a| (a.settings.widget, a.settings.widget_on_top, a.scanning)).unwrap_or((false, false, false));
    unsafe {
        let m = CreatePopupMenu();
        let item = |id: usize, text: &str, flags: u32| {
            let t = wide(text);
            AppendMenuW(m, MF_STRING | flags, id, t.as_ptr());
        };
        item(CMD_OPEN, "Open What Ate My Disk", MF_DEFAULT);
        item(CMD_SCAN, if scanning { "Checking drives…" } else { "Check my drives now" }, if scanning { MF_GRAYED } else { 0 });
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        if for_widget {
            item(CMD_ON_TOP, "Keep on top of other windows", if on_top { MF_CHECKED } else { 0 });
            item(CMD_HIDE_WIDGET, "Hide widget", 0);
        } else {
            item(CMD_WIDGET, "Show desktop widget", if widget_on { MF_CHECKED } else { 0 });
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            item(CMD_QUIT, "Stop watching until next sign-in", 0);
        }
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, owner, std::ptr::null()) as usize;
        DestroyMenu(m);
        command(cmd);
    }
}

fn command(cmd: usize) {
    match cmd {
        CMD_OPEN => win::open_app(None),
        CMD_SCAN => start_scan(true),
        CMD_WIDGET => {
            save_settings(|s| s.widget = !s.widget);
            apply_widget();
        }
        CMD_HIDE_WIDGET => {
            save_settings(|s| s.widget = false);
            apply_widget();
        }
        CMD_ON_TOP => {
            save_settings(|s| s.widget_on_top = !s.widget_on_top);
            apply_widget();
        }
        CMD_QUIT => {
            if let Some(main) = with_app(|a| a.main) {
                unsafe { DestroyWindow(main) };
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let taskbar_created = with_app(|a| a.taskbar_created).unwrap_or(0);
    match msg {
        WM_TIMER => {
            match wp {
                TIMER_TICK => refresh(),
                TIMER_SCHEDULE => {
                    unsafe { SetTimer(hwnd, TIMER_SCHEDULE, 30 * 60_000, None) };
                    start_scan(false);
                }
                _ => {}
            }
            0
        }
        TRAY_MSG => {
            match (lp as u32) & 0xFFFF {
                NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP => win::open_app(None),
                WM_CONTEXTMENU | WM_RBUTTONUP => menu(hwnd, false),
                NIN_BALLOONUSERCLICK => {
                    let page = with_app(|a| a.last_notice_page).unwrap_or("home");
                    win::open_app(Some(page));
                }
                _ => {}
            }
            0
        }
        MSG_RELOAD_SETTINGS => {
            with_app(|a| {
                a.settings = Settings::load();
                a.settings_stamp = Settings::modified();
            });
            if !with_app(|a| a.settings.watch || a.settings.widget).unwrap_or(true) {
                // Watching and the widget were both turned off in the app: nothing left to do.
                unsafe { DestroyWindow(hwnd) };
                return 0;
            }
            apply_widget();
            refresh();
            0
        }
        MSG_SCAN_NOW => {
            start_scan(true);
            0
        }
        MSG_SCAN_FINISHED => {
            scan_finished();
            0
        }
        WM_DESTROY => {
            let nid = tray_data(hwnd);
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &nid);
                PostQuitMessage(0);
            }
            0
        }
        m if m == taskbar_created && m != 0 => {
            add_tray(hwnd);
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn client_point(lp: LPARAM) -> (i32, i32) {
    ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32)
}

unsafe extern "system" fn widget_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let (rows, scanning) = with_app(|a| (a.rows.clone(), a.scanning)).unwrap_or_default();
            widget::paint(hwnd, &rows, scanning);
            0
        }
        WM_NCHITTEST => {
            let (sx, sy) = client_point(lp);
            let mut pt = POINT { x: sx, y: sy };
            unsafe { windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt) };
            let (open, close) = widget::buttons(dpi_of(hwnd));
            if widget::hit(&open, pt.x, pt.y) || widget::hit(&close, pt.x, pt.y) { HTCLIENT as LRESULT } else { HTCAPTION as LRESULT }
        }
        WM_LBUTTONUP => {
            let (x, y) = client_point(lp);
            let (open, close) = widget::buttons(dpi_of(hwnd));
            if widget::hit(&close, x, y) {
                command(CMD_HIDE_WIDGET);
            } else if widget::hit(&open, x, y) {
                win::open_app(None);
            }
            0
        }
        WM_NCLBUTTONDBLCLK => {
            win::open_app(None);
            0
        }
        WM_NCRBUTTONUP | WM_RBUTTONUP => {
            menu(hwnd, true);
            0
        }
        WM_EXITSIZEMOVE => {
            let mut r: RECT = unsafe { std::mem::zeroed() };
            unsafe { GetWindowRect(hwnd, &mut r) };
            save_settings(|s| s.widget_pos = Some((r.left, r.top)));
            0
        }
        WM_DPICHANGED => {
            let r = unsafe { &*(lp as *const RECT) };
            unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            0
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
