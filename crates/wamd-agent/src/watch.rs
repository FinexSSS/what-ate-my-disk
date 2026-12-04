//! The daily check: when to scan, the scan itself (at background priority), and which calm,
//! rare notifications to send.
//!
//! Rules for notifications: never during quiet hours or while the user is busy; at most one a
//! day (a nearly full system drive may repeat once a day); each kind repeats only after a few
//! days. A notification only opens the app; it never changes anything.

use std::path::Path;

use wamd_core::drives::{DriveInfo, list_drives};
use wamd_core::explain::{Labeler, compare};
use wamd_core::forecast::forecast;
use wamd_core::scan::{Progress, ScanOptions, scan};
use wamd_core::settings::Settings;
use wamd_core::store::Store;
use wamd_core::util::{idle_seconds, is_elevated, now_unix, on_battery, user_busy};

use crate::win::size;

#[derive(Clone, Debug)]
pub struct Notice {
    pub kind: &'static str,
    pub drive: String,
    pub title: String,
    pub body: String,
    /// The app page a click opens.
    pub page: &'static str,
    /// Allowed even when another notice went out today.
    pub urgent: bool,
}

const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

/// True when the daily check should start now.
pub fn scan_due(store: &Store, forced: bool) -> bool {
    if forced {
        return true;
    }
    let last = store.last_scan_time().ok().flatten().unwrap_or(0);
    let age = now_unix() - last;
    if age < 20 * HOUR || user_busy() {
        return false;
    }
    // Wait for a quiet moment on mains power; after three days, any moment will do.
    age > 3 * DAY || (idle_seconds() >= 120 && !on_battery())
}

/// Scans every fixed drive the user did not exclude and returns notices worth sending.
pub fn daily_check(settings: &Settings) -> Vec<Notice> {
    let Ok(mut store) = Store::open() else { return Vec::new() };
    let labeler = Labeler::new(&wamd_core::inventory::installed_apps());
    let elevated = is_elevated();
    let mut notices = Vec::new();
    for d in list_drives() {
        if d.kind != "fixed" || settings.skip_drives.iter().any(|s| s.eq_ignore_ascii_case(&d.letter)) {
            continue;
        }
        let progress = Progress::default();
        let tree = scan(Path::new(&d.root), &ScanOptions::background(), &progress);
        if tree.cancelled || store.save_scan(&d.letter, d.total, d.free, &tree, "daily", elevated).is_err() {
            continue;
        }
        drop(tree);
        notices.extend(growth_notices(&store, &d, &labeler));
    }
    let _ = store.prune();
    notices
}

fn growth_notices(store: &Store, d: &DriveInfo, labeler: &Labeler) -> Vec<Notice> {
    let mut out = Vec::new();
    let Ok(scans) = store.scans(&d.letter, 10) else { return out };
    let Some(latest) = scans.first() else { return out };
    // Compare with the newest scan at least 12 hours older.
    let Some(prev) = scans.iter().find(|s| latest.finished - s.finished >= 12 * HOUR) else { return out };
    let Ok(cmp) = compare(store, prev, latest, labeler) else { return out };
    let hours = ((latest.finished - prev.finished) / HOUR).max(1);
    let threshold = (5i64 << 30).max((d.total / 20) as i64);
    if hours <= 36 && cmp.used_delta >= threshold {
        let main = cmp.grew.first().map(|c| format!(" Mostly: {} (+{}).", c.label, size(c.delta as u64))).unwrap_or_default();
        out.push(Notice {
            kind: "growth",
            drive: d.letter.clone(),
            title: format!("{} grew by {} since yesterday", d.letter, size(cmp.used_delta as u64)),
            body: format!("{main} Open to see what changed."),
            page: "whatgrew",
            urgent: false,
        });
    }
    let runaway = cmp.grew.iter().find(|c| {
        let p = c.path.to_lowercase();
        c.kind != "folder"
            && c.delta >= 2 << 30
            && [".log", ".dmp", ".etl", ".db-wal", ".tmp", ".txt"].iter().any(|e| p.ends_with(e))
    });
    if let Some(c) = runaway {
        let name = c.path.rsplit('\\').next().unwrap_or(&c.path);
        out.push(Notice {
            kind: "runaway",
            drive: d.letter.clone(),
            title: "A file is growing very fast".into(),
            body: format!("{name} grew by {}. An app may have a problem. Open to see where it is.", size(c.delta as u64)),
            page: "whatgrew",
            urgent: false,
        });
    }
    if let Ok(samples) = store.samples(&d.letter, now_unix() - 90 * DAY)
        && let Some(f) = forecast(&samples) {
            let days = (f.full_at - now_unix()) / DAY;
            if (0..=30).contains(&days) {
                out.push(Notice {
                    kind: "forecast",
                    drive: d.letter.clone(),
                    title: format!("{} could be full in about {days} days", d.letter),
                    body: format!("It has been filling up by about {} a day. Open to see what is growing.", size(f.per_day as u64)),
                    page: "whatgrew",
                    urgent: false,
                });
            }
        }
    out
}

/// Once a week, when the user turned it on: removes the safe, preselected caches (the same ones
/// "Make space safely" ticks by itself). Apps that are open are skipped. Everything is logged.
pub fn auto_clean(settings: &Settings) -> Option<Notice> {
    use wamd_core::cleanup::{audit, plan, run};
    use wamd_core::store::CleanupRecord;
    if !settings.auto_clean || user_busy() {
        return None;
    }
    let store = Store::open().ok()?;
    if store.last_cleanup("auto").ok().flatten().is_some_and(|t| now_unix() - t < 7 * DAY) {
        return None;
    }
    let facts = wamd_core::inventory::Facts::gather();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut freed = 0u64;
    for item in plan(&facts, &[]).into_iter().filter(|i| i.group == "safe" && i.selected && i.needs_close.is_empty()) {
        let out = run(&item, &[], &cancel);
        audit(&item, &out);
        let detail = out.stopped.clone().unwrap_or_else(|| {
            if out.skipped > 0 { format!("{} files in use or protected were left alone.", out.skipped) } else { String::new() }
        });
        let _ = store.log_cleanup(&CleanupRecord {
            id: 0,
            at: now_unix(),
            item: item.id.clone(),
            label: item.title.clone(),
            method: "auto".into(),
            freed: out.freed,
            files: out.files,
            failed: out.failed,
            detail,
        });
        freed += out.freed;
    }
    (freed >= 100 << 20).then(|| Notice {
        kind: "autoclean",
        drive: String::new(),
        title: format!("Cleaned {} of caches", size(freed)),
        body: "Temporary files and app caches that rebuild themselves. See History for details.".into(),
        page: "history",
        urgent: false,
    })
}

/// A notice when a drive is nearly full (checked every few minutes; cheap).
pub fn low_space(d: &DriveInfo) -> Option<Notice> {
    let free = d.free;
    let pct = free as f64 / d.total.max(1) as f64;
    let critical = free < 3 << 30;
    let low = if d.is_system { pct < 0.10 && free < 15 << 30 } else { pct < 0.05 };
    if !(critical || low) {
        return None;
    }
    Some(Notice {
        kind: if critical { "critical" } else { "low" },
        drive: d.letter.clone(),
        title: format!("{} is almost full", d.letter),
        body: format!("{} left. Open to see what can be cleared safely.", size(free)),
        page: "clean",
        urgent: critical && d.is_system,
    })
}

/// Whether a notice may go out now, given quiet hours, focus and what was sent recently.
pub fn allowed(store: &Store, settings: &Settings, n: &Notice) -> bool {
    if !settings.notifications || settings.is_quiet_now() || user_busy() {
        return false;
    }
    let now = now_unix();
    let repeat_after = match n.kind {
        "critical" => DAY,
        "runaway" => DAY,
        "forecast" => 14 * DAY,
        _ => 3 * DAY,
    };
    if store.last_notice(n.kind, &n.drive).ok().flatten().is_some_and(|t| now - t < repeat_after) {
        return false;
    }
    if !n.urgent && store.last_any_notice().ok().flatten().is_some_and(|t| now - t < DAY) {
        return false;
    }
    true
}

/// Keeps notification text within Windows' limits.
pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}
