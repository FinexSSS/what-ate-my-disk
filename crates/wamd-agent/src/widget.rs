//! The desktop widget: one small card with a bar per drive, its free space, and how much it
//! changed since yesterday. Drawn with plain GDI so it costs almost no memory.

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::win::{font, rgb, scale, size, wide};

#[derive(Clone, Debug)]
pub struct DriveRow {
    pub letter: String,
    pub label: String,
    pub total: u64,
    pub free: u64,
    /// Change in used space over about the last day.
    pub day_change: Option<i64>,
    pub is_system: bool,
}

pub const WIDTH: i32 = 300;
const HEADER: i32 = 40;
const ROW: i32 = 62;
const PAD: i32 = 14;
const BUTTON: i32 = 26;

pub fn height(rows: usize) -> i32 {
    HEADER + ROW * rows.max(1) as i32 + 8
}

/// Areas of the header buttons in client pixels: (open, close).
pub fn buttons(dpi: u32) -> (RECT, RECT) {
    let w = scale(WIDTH, dpi);
    let b = scale(BUTTON, dpi);
    let top = scale((HEADER - BUTTON) / 2, dpi);
    let close = RECT { left: w - scale(PAD - 4, dpi) - b, top, right: w - scale(PAD - 4, dpi), bottom: top + b };
    let open = RECT { left: close.left - b - scale(2, dpi), top, right: close.left - scale(2, dpi), bottom: top + b };
    (open, close)
}

pub fn hit(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

struct Palette {
    bg: u32,
    text: u32,
    muted: u32,
    track: u32,
    fill: u32,
    warn: u32,
    border: u32,
}

fn palette(light: bool) -> Palette {
    if light {
        Palette {
            bg: rgb(250, 250, 248),
            text: rgb(28, 30, 33),
            muted: rgb(96, 102, 110),
            track: rgb(226, 228, 230),
            fill: rgb(15, 118, 110),
            warn: rgb(180, 95, 6),
            border: rgb(214, 216, 220),
        }
    } else {
        Palette {
            bg: rgb(32, 33, 36),
            text: rgb(236, 237, 238),
            muted: rgb(160, 166, 174),
            track: rgb(62, 64, 68),
            fill: rgb(45, 180, 165),
            warn: rgb(240, 160, 60),
            border: rgb(70, 72, 76),
        }
    }
}

fn text(dc: HDC, s: &str, mut r: RECT, color: u32, f: HFONT, align: u32) {
    let w = wide(s);
    unsafe {
        SelectObject(dc, f as _);
        SetTextColor(dc, color);
        DrawTextW(dc, w.as_ptr(), (w.len() - 1) as i32, &mut r, align | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
    }
}

fn rounded(dc: HDC, r: RECT, radius: i32, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let old_b = SelectObject(dc, brush as _);
        let old_p = SelectObject(dc, GetStockObject(NULL_PEN));
        RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, radius, radius);
        SelectObject(dc, old_p);
        SelectObject(dc, old_b);
        DeleteObject(brush as _);
    }
}

/// Paints the widget into `hwnd` (called from WM_PAINT).
pub fn paint(hwnd: HWND, rows: &[DriveRow], scanning: bool) {
    let dpi = crate::win::dpi_of(hwnd);
    let light = crate::win::light_theme();
    let p = palette(light);
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let screen = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, rc.right, rc.bottom);
        let old_bmp = SelectObject(dc, bmp as _);
        SetBkMode(dc, TRANSPARENT as _);

        let bg = CreateSolidBrush(p.bg);
        FillRect(dc, &rc, bg);
        DeleteObject(bg as _);
        // 1-pixel border, visible on both light and dark wallpapers.
        let pen = CreatePen(PS_SOLID, 1, p.border);
        let old_pen = SelectObject(dc, pen as _);
        let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        let radius = scale(16, dpi);
        RoundRect(dc, 0, 0, rc.right, rc.bottom, radius, radius);
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        DeleteObject(pen as _);

        let f_title = font(scale(14, dpi), FW_SEMIBOLD);
        let f_body = font(scale(13, dpi), FW_NORMAL);
        let f_small = font(scale(12, dpi), FW_NORMAL);
        let f_icon = {
            let face = wide("Segoe Fluent Icons");
            let f = CreateFontW(-scale(12, dpi), 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
            if f.is_null() { font(scale(13, dpi), FW_NORMAL) } else { f }
        };

        let pad = scale(PAD, dpi);
        let title = if scanning { "Disk space · checking…" } else { "Disk space" };
        text(dc, title, RECT { left: pad, top: 0, right: rc.right - scale(70, dpi), bottom: scale(HEADER, dpi) }, p.text, f_title, DT_LEFT);
        let (open, close) = buttons(dpi);
        // Segoe Fluent Icons: E8A7 = open in new window, E711 = close.
        text(dc, "\u{E8A7}", open, p.muted, f_icon, DT_CENTER);
        text(dc, "\u{E711}", close, p.muted, f_icon, DT_CENTER);

        for (i, d) in rows.iter().enumerate() {
            let top = scale(HEADER + ROW * i as i32, dpi);
            let name = if d.label.is_empty() { d.letter.clone() } else { format!("{} {}", d.letter, d.label) };
            let line1 = RECT { left: pad, top, right: rc.right - pad, bottom: top + scale(20, dpi) };
            text(dc, &name, RECT { right: line1.right - scale(110, dpi), ..line1 }, p.text, f_body, DT_LEFT);
            let low = d.free < d.total / 10;
            text(dc, &format!("{} free", size(d.free)), line1, if low { p.warn } else { p.text }, f_body, DT_RIGHT);

            let bar_top = top + scale(25, dpi);
            let bar = RECT { left: pad, top: bar_top, right: rc.right - pad, bottom: bar_top + scale(8, dpi) };
            rounded(dc, bar, scale(8, dpi), p.track);
            let used = d.total.saturating_sub(d.free) as f64 / d.total.max(1) as f64;
            let fill_w = ((bar.right - bar.left) as f64 * used.clamp(0.0, 1.0)) as i32;
            if fill_w > 0 {
                rounded(dc, RECT { right: bar.left + fill_w.max(scale(8, dpi)), ..bar }, scale(8, dpi), if low { p.warn } else { p.fill });
            }

            let change = match d.day_change {
                Some(c) if c >= 64 << 20 => format!("Grew {} since yesterday", size(c as u64)),
                Some(c) if c <= -(64 << 20) => format!("{} freed since yesterday", size((-c) as u64)),
                Some(_) => "About the same as yesterday".to_string(),
                None => format!("{} of {} used", size(d.total.saturating_sub(d.free)), size(d.total)),
            };
            let l3 = RECT { left: pad, top: bar_top + scale(12, dpi), right: rc.right - pad, bottom: bar_top + scale(30, dpi) };
            text(dc, &change, l3, p.muted, f_small, DT_LEFT);
        }

        BitBlt(screen, 0, 0, rc.right, rc.bottom, dc, 0, 0, SRCCOPY);
        for f in [f_title, f_body, f_small, f_icon] {
            DeleteObject(f as _);
        }
        SelectObject(dc, old_bmp);
        DeleteObject(bmp as _);
        DeleteDC(dc);
        EndPaint(hwnd, &ps);
    }
}

/// Default place: top right of the primary screen's work area.
pub fn default_position(width: i32) -> (i32, i32) {
    unsafe {
        let mon = MonitorFromPoint(windows_sys::Win32::Foundation::POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut info) == 0 {
            return (100, 100);
        }
        (info.rcWork.right - width - 24, info.rcWork.top + 24)
    }
}

/// True when the point is on some screen (so a saved position is still visible).
pub fn on_screen(x: i32, y: i32) -> bool {
    unsafe { !MonitorFromPoint(windows_sys::Win32::Foundation::POINT { x: x + 20, y: y + 20 }, MONITOR_DEFAULTTONULL).is_null() }
}
