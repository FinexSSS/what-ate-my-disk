//! Commands the window calls. Heavy work runs on background threads; progress arrives as events.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use wamd_core::categories::category_label;
use wamd_core::cleanup::{self, PlanItem};
use wamd_core::delete::Outcome;
use wamd_core::drives::{DriveInfo, drive_info, list_drives};
use wamd_core::duplicates::{self, DupGroup, DupProgress};
use wamd_core::explain::{Comparison, Labeler, compare};
use wamd_core::forecast::{Forecast, forecast};
use wamd_core::helper::{self, Verb};
use wamd_core::inventory::{Facts, InstalledApp, REMOVABLE_STORE_EXTRAS};
use wamd_core::scan::{FLAG_CLOUD, FLAG_DENIED, FLAG_LINK, FileItem, Progress, ScanOptions, ScanTree, scan};
use wamd_core::settings::{Settings, set_autostart};
use wamd_core::store::{CleanupRecord, Sample, ScanRow, Store};
use wamd_core::system_items::{SystemItem, system_items};
use wamd_core::util::{is_elevated, now_unix, system_drive};

#[derive(Default)]
pub struct Inner {
    trees: Mutex<HashMap<String, Arc<ScanTree>>>,
    scans: Mutex<HashMap<String, Arc<Progress>>>,
    plan: Mutex<Vec<PlanItem>>,
    dups: Mutex<Vec<DupGroup>>,
    dup_progress: Mutex<Option<Arc<DupProgress>>>,
    facts: Mutex<Option<Arc<Facts>>>,
    cancel: AtomicBool,
    page: Mutex<Option<String>>,
}

type AppState = Arc<Inner>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

/// The page to open: "--page clean", or "--explore <folder>" from File Explorer's right-click menu
/// (returned as "explore|<folder>").
fn page_arg(args: &[String]) -> Option<String> {
    if let Some(i) = args.iter().position(|a| a == "--explore") {
        return args.get(i + 1).map(|p| format!("explore|{}", p.trim_end_matches('"')));
    }
    args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)).cloned()
}

pub fn run(args: &[String]) {
    let state: AppState = Arc::new(Inner::default());
    *state.page.lock().unwrap() = page_arg(args);
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
            if let Some(p) = page_arg(&argv.iter().skip(1).cloned().collect::<Vec<_>>()) {
                let _ = app.emit("navigate", p);
            }
        }))
        .on_window_event(|window, event| {
            // Closing the window ends the program, so nothing heavy stays in memory; the small
            // background agent is a separate process.
            if let tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed = event {
                window.app_handle().exit(0);
            }
        })
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|_| {
            // After an update (or a restart) bring back the background helper the user turned on.
            let s = Settings::load();
            if (s.watch || s.widget) && agent_window().is_none()
                && let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).arg("--agent").spawn();
                }
            Ok(())
        })
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            initial_page,
            overview,
            start_scan,
            cancel_scan,
            folder,
            largest_files,
            timeline,
            cleanup_plan,
            run_cleanup,
            system_action,
            find_duplicates,
            cancel_duplicates,
            remove_duplicates,
            apps,
            remove_extra_app,
            history,
            get_settings,
            save_settings,
            open_path,
            open_tool,
            forget_history,
            check_update,
            install_update,
        ])
        .run(tauri::generate_context!())
        .expect("the window could not start");
}

#[tauri::command]
fn initial_page(state: State<'_, AppState>) -> Option<String> {
    state.page.lock().ok().and_then(|mut p| p.take())
}

fn facts(state: &AppState) -> Arc<Facts> {
    let mut slot = state.facts.lock().unwrap();
    if let Some(f) = slot.as_ref() {
        return f.clone();
    }
    let f = Arc::new(Facts::gather());
    *slot = Some(f.clone());
    f
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CategoryView {
    id: String,
    label: String,
    size: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DriveView {
    #[serde(flatten)]
    info: DriveInfo,
    last_scan: Option<ScanRow>,
    /// The check before the last one (at least five minutes older).
    prev_scan: Option<ScanRow>,
    categories: Vec<CategoryView>,
    day_change: Option<i64>,
    week_change: Option<i64>,
    forecast: Option<Forecast>,
    /// Used space the scan could not see (restore points, file system records, private folders).
    hidden: Option<u64>,
    scanned_now: bool,
    scanning: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Overview {
    drives: Vec<DriveView>,
    settings: Settings,
    agent_running: bool,
    version: String,
    elevated: bool,
    last_check: Option<i64>,
}

fn change_since(samples: &[Sample], used_now: u64, min_age: i64) -> Option<i64> {
    let now = now_unix();
    let first = samples.iter().find(|s| now - s.at >= min_age)?;
    Some(used_now as i64 - first.total.saturating_sub(first.free) as i64)
}

#[tauri::command]
async fn overview(state: State<'_, AppState>) -> Result<Overview, String> {
    let state = state.inner().clone();
    blocking(move || {
        let store = Store::open().map_err(err)?;
        let trees = state.trees.lock().unwrap().clone();
        let running = state.scans.lock().unwrap().clone();
        let now = now_unix();
        let mut drives = Vec::new();
        for d in list_drives() {
            let _ = store.add_sample(&d.letter, d.total, d.free);
            let recent = store.scans(&d.letter, 10).map_err(err)?;
            let last = recent.first().cloned();
            let prev = last.as_ref().and_then(|l| recent.iter().find(|s| l.finished - s.finished >= 300).cloned());
            let categories = last
                .as_ref()
                .and_then(|s| store.categories(s.id).ok())
                .unwrap_or_default()
                .into_iter()
                .map(|(id, size)| CategoryView { label: category_label(&id).into(), id, size })
                .collect();
            let day = store.samples(&d.letter, now - 30 * 3600).unwrap_or_default();
            let week = store.samples(&d.letter, now - 8 * 86_400).unwrap_or_default();
            let all = store.samples(&d.letter, now - 90 * 86_400).unwrap_or_default();
            let hidden = last.as_ref().map(|s| s.used().saturating_sub(s.scanned));
            drives.push(DriveView {
                day_change: change_since(&day, d.used(), 18 * 3600),
                week_change: change_since(&week, d.used(), 6 * 86_400),
                forecast: forecast(&all),
                hidden,
                scanned_now: trees.contains_key(&d.letter),
                scanning: running.contains_key(&d.letter),
                categories,
                prev_scan: prev,
                last_scan: last,
                info: d,
            });
        }
        Ok(Overview {
            drives,
            settings: Settings::load(),
            agent_running: agent_window().is_some(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            elevated: is_elevated(),
            last_check: store.last_scan_time().map_err(err)?,
        })
    })
    .await
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanProgressEvent {
    drive: String,
    files: u64,
    bytes: u64,
    current: String,
    done: bool,
}

/// Looks through a drive ("C:") or, from the Explorer menu, any folder. Only drives are kept in
/// the history.
#[tauri::command]
fn start_scan(app: AppHandle, state: State<'_, AppState>, drive: String) -> Result<(), String> {
    let state = state.inner().clone();
    let is_drive = drive.len() == 2 && drive.ends_with(':');
    let info = if is_drive {
        drive_info(&drive, &system_drive()).ok_or("That drive is not available.")?
    } else {
        let p = PathBuf::from(&drive);
        if !p.is_absolute() || !p.is_dir() {
            return Err("That folder is not available.".into());
        }
        DriveInfo {
            letter: drive.clone(),
            root: drive.clone(),
            label: String::new(),
            file_system: String::new(),
            total: 0,
            free: 0,
            kind: "folder".into(),
            is_system: false,
        }
    };
    let progress = Arc::new(Progress::default());
    {
        let mut scans = state.scans.lock().unwrap();
        if scans.contains_key(&drive) {
            return Ok(());
        }
        scans.insert(drive.clone(), progress.clone());
    }
    let done = Arc::new(AtomicBool::new(false));
    {
        let (app, progress, done, drive) = (app.clone(), progress.clone(), done.clone(), drive.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                let current = progress.current.lock().map(|c| c.clone()).unwrap_or_default();
                let _ = app.emit(
                    "scan-progress",
                    ScanProgressEvent {
                        drive: drive.clone(),
                        files: progress.files.load(Ordering::Relaxed),
                        bytes: progress.bytes.load(Ordering::Relaxed),
                        current,
                        done: false,
                    },
                );
                std::thread::sleep(Duration::from_millis(250));
            }
        });
    }
    std::thread::spawn(move || {
        let tree = scan(Path::new(&info.root), &ScanOptions::interactive(), &progress);
        let cancelled = tree.cancelled;
        if !cancelled {
            if let (true, Ok(mut store)) = (is_drive, Store::open()) {
                let _ = store.save_scan(&info.letter, info.total, info.free, &tree, "app", is_elevated());
            }
            state.trees.lock().unwrap().insert(info.letter.clone(), Arc::new(tree));
        }
        state.scans.lock().unwrap().remove(&info.letter);
        done.store(true, Ordering::Relaxed);
        let _ = app.emit(
            "scan-progress",
            ScanProgressEvent {
                drive: info.letter.clone(),
                files: progress.files.load(Ordering::Relaxed),
                bytes: progress.bytes.load(Ordering::Relaxed),
                current: String::new(),
                done: true,
            },
        );
    });
    Ok(())
}

#[tauri::command]
fn cancel_scan(state: State<'_, AppState>, drive: String) {
    if let Some(p) = state.scans.lock().unwrap().get(&drive) {
        p.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChildView {
    id: u32,
    name: String,
    label: String,
    hint: String,
    size: u64,
    files: u64,
    /// "folder", "link", "private" or "cloud"
    kind: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderView {
    id: u32,
    path: String,
    label: String,
    hint: String,
    size: u64,
    files: u64,
    crumbs: Vec<(u32, String)>,
    children: Vec<ChildView>,
    top_files: Vec<FileItem>,
    own_size: u64,
    own_files: u64,
    folded_size: u64,
    folded_count: u32,
    private_below: u32,
    scanned_at: i64,
}

#[tauri::command]
async fn folder(state: State<'_, AppState>, drive: String, id: Option<u32>) -> Result<FolderView, String> {
    let tree = state.trees.lock().unwrap().get(&drive).cloned().ok_or("Check this drive first.")?;
    let labels = Labeler::new(&facts(state.inner()).apps);
    let id = id.unwrap_or(0).min(tree.nodes.len().saturating_sub(1) as u32);
    let n = &tree.nodes[id as usize];
    let path = tree.path_of(id);
    let (label, hint) = labels.describe(&path);
    let mut crumbs = Vec::new();
    let mut cur = id;
    loop {
        let node = &tree.nodes[cur as usize];
        crumbs.push((cur, if cur == 0 { tree.root.trim_end_matches('\\').to_string() } else { node.name.clone() }));
        if cur == 0 || node.parent == wamd_core::scan::NO_PARENT {
            break;
        }
        cur = node.parent;
    }
    crumbs.reverse();
    let children = n
        .children
        .iter()
        .take(500)
        .map(|&c| {
            let child = &tree.nodes[c as usize];
            let cpath = tree.path_of(c);
            let (label, hint) = labels.describe(&cpath);
            let kind = if child.flags & FLAG_LINK != 0 {
                "link"
            } else if child.flags & FLAG_DENIED != 0 {
                "private"
            } else if child.flags & FLAG_CLOUD != 0 && child.alloc == 0 {
                "cloud"
            } else {
                "folder"
            };
            ChildView { id: c, name: child.name.clone(), label, hint, size: child.alloc, files: child.files, kind: kind.into() }
        })
        .collect();
    Ok(FolderView {
        id,
        label,
        hint,
        size: n.alloc,
        files: n.files,
        crumbs,
        children,
        top_files: n.top.clone(),
        own_size: n.own_alloc,
        own_files: n.own_files,
        folded_size: n.folded_alloc,
        folded_count: n.folded_dirs,
        private_below: n.denied_below,
        scanned_at: tree.finished,
        path,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BigFile {
    path: String,
    size: u64,
    modified: i64,
    label: String,
    place: String,
}

/// The largest files found on a drive in this session.
#[tauri::command]
fn largest_files(state: State<'_, AppState>, drive: String, under: Option<String>) -> Result<Vec<BigFile>, String> {
    let tree = state.trees.lock().unwrap().get(&drive).cloned().ok_or("Check this drive first.")?;
    let labels = Labeler::new(&facts(state.inner()).apps);
    Ok(tree
        .top_files
        .iter()
        .filter(|(path, _)| under.as_deref().is_none_or(|u| wamd_core::util::is_strictly_inside(path, u)))
        .take(150)
        .map(|(path, f)| BigFile {
            path: path.clone(),
            size: f.alloc,
            modified: f.modified,
            label: labels.describe_file(path).0,
            place: labels.place_of(path),
        })
        .collect())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Timeline {
    scans: Vec<ScanRow>,
    comparisons: Vec<Comparison>,
    samples: Vec<Sample>,
}

#[tauri::command]
async fn timeline(state: State<'_, AppState>, drive: String) -> Result<Timeline, String> {
    let state = state.inner().clone();
    blocking(move || {
        let store = Store::open().map_err(err)?;
        let scans = store.scans(&drive, 40).map_err(err)?;
        let labels = Labeler::new(&facts(&state).apps);
        let mut comparisons = Vec::new();
        let mut newer: Option<&ScanRow> = None;
        for s in &scans {
            if let Some(n) = newer {
                // Checks a few minutes apart are compared too, so a cleanup shows up right away.
                if n.finished - s.finished >= 300 {
                    if let Ok(c) = compare(&store, s, n, &labels) {
                        comparisons.push(c);
                    }
                    newer = Some(s);
                }
            } else {
                newer = Some(s);
            }
            if comparisons.len() >= 10 {
                break;
            }
        }
        let samples = store.samples(&drive, now_unix() - 90 * 86_400).map_err(err)?;
        Ok(Timeline { scans, comparisons, samples })
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanupPlan {
    items: Vec<PlanItem>,
    system: Vec<SystemItem>,
    system_scanned: bool,
}

#[tauri::command]
async fn cleanup_plan(state: State<'_, AppState>) -> Result<CleanupPlan, String> {
    let state = state.inner().clone();
    blocking(move || {
        let trees: Vec<Arc<ScanTree>> = state.trees.lock().unwrap().values().cloned().collect();
        let sys = state.trees.lock().unwrap().get(&system_drive()).cloned();
        let fresh = Facts { apps: facts(&state).apps.clone(), running: wamd_core::inventory::running_processes() };
        let refs: Vec<&ScanTree> = trees.iter().map(|t| t.as_ref()).collect();
        let items = cleanup::plan(&fresh, &refs);
        *state.plan.lock().unwrap() = items.clone();
        // Without a scan in this session, use the folder totals saved with the last check.
        let snapshot = if sys.is_none() {
            Store::open().ok().and_then(|s| {
                let last = s.scans(&system_drive(), 1).ok()?.into_iter().next()?;
                s.folders(last.id).ok()
            })
        } else {
            None
        };
        Ok(CleanupPlan { items, system: system_items(sys.as_deref(), snapshot.as_ref()), system_scanned: sys.is_some() })
    })
    .await
}

#[derive(Deserialize)]
struct RunRequest {
    id: String,
    #[serde(default)]
    paths: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunResult {
    id: String,
    title: String,
    method: String,
    outcome: Outcome,
}

fn log(store: &Store, item: &str, label: &str, method: &str, out: &Outcome) {
    // A plain summary for History; the full notes are in cleanup-log.jsonl.
    let detail = out.stopped.clone().unwrap_or_else(|| match (out.skipped, out.failed) {
        (0, 0) => String::new(),
        (s, 0) => format!("{s} files were in use or protected and were left alone."),
        (s, f) => format!("{s} files were left alone and {f} could not be changed."),
    });
    let _ = store.log_cleanup(&CleanupRecord {
        id: 0,
        at: now_unix(),
        item: item.into(),
        label: label.into(),
        method: method.into(),
        freed: out.freed,
        files: out.files,
        failed: out.failed,
        detail,
    });
}

#[tauri::command]
async fn run_cleanup(app: AppHandle, state: State<'_, AppState>, requests: Vec<RunRequest>) -> Result<Vec<RunResult>, String> {
    let state = state.inner().clone();
    blocking(move || {
        state.cancel.store(false, Ordering::Relaxed);
        let plan = state.plan.lock().unwrap().clone();
        let store = Store::open().map_err(err)?;
        let mut results = Vec::new();
        for (i, req) in requests.iter().enumerate() {
            let Some(item) = plan.iter().find(|p| p.id == req.id) else { continue };
            let _ = app.emit("cleanup-progress", (i, requests.len(), item.title.clone()));
            let out = cleanup::run(item, &req.paths, &state.cancel);
            cleanup::audit(item, &out);
            log(&store, &item.id, &item.title, &item.method, &out);
            results.push(RunResult { id: item.id.clone(), title: item.title.clone(), method: item.method.clone(), outcome: out });
        }
        state.plan.lock().unwrap().clear();
        Ok(results)
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActionResult {
    ok: bool,
    message: String,
    freed: i64,
}

#[tauri::command]
async fn system_action(state: State<'_, AppState>, verb: String, title: String) -> Result<ActionResult, String> {
    let state = state.inner().clone();
    let verb = Verb::parse(&verb).ok_or("Unknown action.")?;
    blocking(move || {
        let sys = system_drive();
        let before = drive_info(&sys, &sys).map_or(0, |d| d.free);
        let exe = std::env::current_exe().map_err(err)?;
        let code = helper::launch_elevated(&exe, &verb);
        let after = drive_info(&sys, &sys).map_or(0, |d| d.free);
        let freed = after as i64 - before as i64;
        let (ok, message) = match code {
            Err(m) => (false, m),
            Ok(helper::EXIT_OK) => (true, "Done. A restore point was made first.".to_string()),
            Ok(helper::EXIT_OK_NO_RESTORE_POINT) => (
                true,
                "Done. Windows did not make a restore point first (System Protection may be off, or one was made today).".to_string(),
            ),
            Ok(c) => (false, format!("Windows' tool did not finish (code {c}). Nothing else was changed.")),
        };
        if ok {
            if let Ok(store) = Store::open() {
                let out = Outcome { freed: freed.max(0) as u64, ..Default::default() };
                log(&store, &format!("system:{}", verb.as_arg()), &title, "windows", &out);
            }
            state.trees.lock().unwrap().remove(&sys);
        }
        Ok(ActionResult { ok, message, freed })
    })
    .await
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DupProgressEvent {
    files: u64,
    hashed: u64,
}

#[tauri::command]
async fn find_duplicates(app: AppHandle, state: State<'_, AppState>, folders: Option<Vec<String>>) -> Result<Vec<DupGroup>, String> {
    // Without folders: the user's personal folders, every kind of file. With folders (a drive or
    // a folder chosen in Explore): only photos, videos, music, documents and archives.
    let (roots, scope) = match folders {
        Some(list) if !list.is_empty() => {
            let mut roots = Vec::new();
            for f in list {
                let p = PathBuf::from(if f.len() == 2 && f.ends_with(':') { format!("{f}\\") } else { f });
                if !p.is_absolute() || !p.is_dir() {
                    return Err("That folder is not available.".into());
                }
                roots.push(p);
            }
            (roots, duplicates::Scope::Anywhere)
        }
        _ => (duplicates::default_folders(), duplicates::Scope::Personal),
    };
    let state = state.inner().clone();
    let progress = Arc::new(DupProgress::default());
    *state.dup_progress.lock().unwrap() = Some(progress.clone());
    let done = Arc::new(AtomicBool::new(false));
    {
        let (app, progress, done) = (app.clone(), progress.clone(), done.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                let _ = app.emit(
                    "dup-progress",
                    DupProgressEvent { files: progress.files.load(Ordering::Relaxed), hashed: progress.hashed.load(Ordering::Relaxed) },
                );
                std::thread::sleep(Duration::from_millis(300));
            }
        });
    }
    let result = blocking(move || {
        let groups = duplicates::find(&roots, scope, &progress);
        *state.dups.lock().unwrap() = groups.clone();
        Ok(groups.into_iter().take(400).collect())
    })
    .await;
    done.store(true, Ordering::Relaxed);
    result
}

#[tauri::command]
fn cancel_duplicates(state: State<'_, AppState>) {
    if let Some(p) = state.dup_progress.lock().unwrap().as_ref() {
        p.cancel.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
async fn remove_duplicates(state: State<'_, AppState>, paths: Vec<String>) -> Result<Outcome, String> {
    let state = state.inner().clone();
    blocking(move || {
        let groups = state.dups.lock().unwrap().clone();
        let chosen = duplicates::validate_removal(&groups, &paths)?;
        let size: u64 = groups
            .iter()
            .flat_map(|g| g.files.iter().filter(|f| paths.contains(&f.path)).map(move |_| g.alloc))
            .sum();
        wamd_core::delete::recycle(&chosen)?;
        let out = Outcome { freed: size, files: chosen.len() as u64, ..Default::default() };
        if let Ok(store) = Store::open() {
            log(&store, "duplicates", "Duplicate files", "recycle", &out);
        }
        state.dups.lock().unwrap().clear();
        Ok(out)
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppView {
    #[serde(flatten)]
    app: InstalledApp,
    /// Size of its install folder in the latest scan of this session.
    measured: Option<u64>,
}

#[tauri::command]
async fn apps(state: State<'_, AppState>) -> Result<Vec<AppView>, String> {
    let state = state.inner().clone();
    blocking(move || {
        *state.facts.lock().unwrap() = None;
        let f = facts(&state);
        let trees = state.trees.lock().unwrap().clone();
        // A folder shared by several apps (Edge's runtime, for example) is not one app's size.
        let mut shared: HashMap<String, usize> = HashMap::new();
        for a in f.apps.iter().filter(|a| !a.install_location.is_empty()) {
            *shared.entry(a.install_location.to_lowercase()).or_default() += 1;
        }
        Ok(f.apps
            .iter()
            .map(|a| {
                let measured = (!a.install_location.is_empty() && shared.get(&a.install_location.to_lowercase()) == Some(&1))
                    .then(|| {
                        let letter = a.install_location.get(..2)?.to_uppercase();
                        let t = trees.get(&letter)?;
                        let id = t.find(&a.install_location)?;
                        Some(t.nodes[id as usize].alloc)
                    })
                    .flatten();
                AppView { app: a.clone(), measured }
            })
            .collect())
    })
    .await
}

#[tauri::command]
async fn remove_extra_app(state: State<'_, AppState>, package: String) -> Result<(), String> {
    let state = state.inner().clone();
    blocking(move || {
        let (name, friendly) = REMOVABLE_STORE_EXTRAS
            .iter()
            .find(|(p, _)| p.eq_ignore_ascii_case(&package))
            .copied()
            .ok_or("This app is not on the list of extras that are safe to remove.")?;
        // `name` comes from the fixed list above, never from the window.
        let ps = wamd_core::util::system_root().join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let status = {
            use std::os::windows::process::CommandExt;
            std::process::Command::new(ps)
                .args(["-NoProfile", "-NonInteractive", "-Command", &format!("Get-AppxPackage -Name '{name}' | Remove-AppxPackage -ErrorAction Stop")])
                .creation_flags(0x0800_0000)
                .status()
                .map_err(err)?
        };
        if !status.success() {
            return Err(format!("Windows could not remove {friendly}."));
        }
        if let Ok(store) = Store::open() {
            log(&store, &format!("app:{name}"), friendly, "app", &Outcome::default());
        }
        *state.facts.lock().unwrap() = None;
        Ok(())
    })
    .await
}

#[tauri::command]
async fn history() -> Result<Vec<CleanupRecord>, String> {
    blocking(|| Store::open().and_then(|s| s.cleanups(300)).map_err(err)).await
}

#[tauri::command]
fn get_settings() -> Settings {
    Settings::load()
}

fn agent_window() -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let class = wamd_core::util::wide(wamd_core::AGENT_WINDOW_CLASS);
    let h = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    (!h.is_null()).then_some(h)
}

#[tauri::command]
fn save_settings(settings: Settings) -> Result<(), String> {
    settings.save().map_err(err)?;
    let exe = std::env::current_exe().map_err(err)?;
    set_autostart(if settings.watch { Some(&exe) } else { None });
    wamd_core::settings::set_explorer_menu(if settings.explorer_menu { Some(&exe) } else { None });
    match agent_window() {
        Some(h) => unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(h, wamd_core::MSG_RELOAD_SETTINGS, 0, 0);
        },
        None if settings.watch || settings.widget => {
            std::process::Command::new(&exe).arg("--agent").spawn().map_err(err)?;
        }
        None => {}
    }
    Ok(())
}

#[tauri::command]
fn open_path(path: String) -> Result<(), String> {
    let p = PathBuf::from(&path);
    if !p.is_absolute() || std::fs::symlink_metadata(&p).is_err() {
        return Err("That file or folder no longer exists.".into());
    }
    if wamd_core::util::show_in_explorer(&p).is_ok() {
        return Ok(());
    }
    // Fallback (very long paths): Explorer only understands /select,"C:\a b\c.mp4" with the
    // quotes around the path alone; a normal argument would quote the whole thing.
    use std::os::windows::process::CommandExt;
    let explorer = wamd_core::util::system_root().join("explorer.exe");
    std::process::Command::new(explorer).raw_arg(format!("/select,\"{}\"", p.display())).spawn().map_err(err)?;
    Ok(())
}

/// Opens one of the Windows settings pages or tools the app refers to.
#[tauri::command]
fn open_tool(target: String) -> Result<(), String> {
    const ALLOWED: &[&str] = &[
        "SystemPropertiesProtection.exe",
        "control.exe srchadmin.dll",
        "ms-settings:windowsupdate",
        "ms-settings:troubleshoot",
        "ms-settings:appsfeatures",
        "ms-settings:storagesense",
        "shell:RecycleBinFolder",
    ];
    if !ALLOWED.contains(&target.as_str()) {
        return Err("Not allowed.".into());
    }
    let root = wamd_core::util::system_root();
    let mut cmd = if let Some(rest) = target.strip_prefix("control.exe ") {
        let mut c = std::process::Command::new(root.join("System32").join("control.exe"));
        c.arg(rest);
        c
    } else if target.ends_with(".exe") {
        std::process::Command::new(root.join("System32").join(&target))
    } else {
        let mut c = std::process::Command::new(root.join("explorer.exe"));
        c.arg(&target);
        c
    };
    cmd.spawn().map_err(err)?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateInfo {
    current: String,
    available: bool,
    version: Option<String>,
    notes: Option<String>,
}

fn update_error(e: tauri_plugin_updater::Error) -> String {
    let text = e.to_string();
    if text.to_lowercase().contains("network") || text.to_lowercase().contains("request") || text.contains("dns") {
        "Could not reach GitHub. Check your internet connection and try again.".into()
    } else {
        format!("Could not check for updates: {text}")
    }
}

/// Asks GitHub whether a newer version has been released. Only runs when the user asks (or turned
/// on the daily check); nothing about the PC is sent.
#[tauri::command]
async fn check_update(app: AppHandle) -> Result<UpdateInfo, String> {
    use tauri_plugin_updater::UpdaterExt;
    let current = app.package_info().version.to_string();
    let update = app.updater().map_err(update_error)?.check().await.map_err(update_error)?;
    Ok(match update {
        Some(u) => UpdateInfo { current, available: true, version: Some(u.version.clone()), notes: u.body.clone() },
        None => UpdateInfo { current, available: false, version: None, notes: None },
    })
}

/// Downloads the new version, checks its signature, and runs the installer. On Windows the app
/// closes while the installer runs and opens again afterwards.
#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    let Some(update) = app.updater().map_err(update_error)?.check().await.map_err(update_error)? else {
        return Err("You already have the newest version.".into());
    };
    let progress = app.clone();
    let mut done: u64 = 0;
    update
        .download_and_install(
            move |chunk, total| {
                done += chunk as u64;
                let _ = progress.emit("update-progress", (done, total));
            },
            || {},
        )
        .await
        .map_err(update_error)?;
    app.restart();
}

#[tauri::command]
async fn forget_history(state: State<'_, AppState>) -> Result<(), String> {
    state.trees.lock().unwrap().clear();
    blocking(|| Store::open().and_then(|s| s.forget_history()).map_err(err)).await
}
