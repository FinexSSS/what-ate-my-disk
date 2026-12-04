// Calls into the Rust side. In a plain browser (for design work) it answers with sample data.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import * as mock from "./mock";

export const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export interface Settings {
  watch: boolean;
  widget: boolean;
  widgetOnTop: boolean;
  widgetPos: [number, number] | null;
  notifications: boolean;
  quietFrom: number;
  quietUntil: number;
  textSize: "normal" | "large" | "larger";
  theme: "system" | "light" | "dark";
  expert: boolean;
  skipDrives: string[];
  explorerMenu: boolean;
  autoClean: boolean;
  autoUpdateCheck: boolean;
  firstRunDone: boolean;
}

export interface ScanRow {
  id: number;
  drive: string;
  started: number;
  finished: number;
  total: number;
  free: number;
  scanned: number;
  files: number;
  denied: number;
  elevated: boolean;
  source: string;
}

export interface Forecast { fullAt: number; perDay: number; daysUsed: number; r2: number }

export interface DriveView {
  letter: string;
  root: string;
  label: string;
  fileSystem: string;
  total: number;
  free: number;
  kind: string;
  isSystem: boolean;
  lastScan: ScanRow | null;
  prevScan: ScanRow | null;
  categories: { id: string; label: string; size: number }[];
  dayChange: number | null;
  weekChange: number | null;
  forecast: Forecast | null;
  hidden: number | null;
  scannedNow: boolean;
  scanning: boolean;
}

export interface Overview {
  drives: DriveView[];
  settings: Settings;
  agentRunning: boolean;
  version: string;
  elevated: boolean;
  lastCheck: number | null;
}

export interface ScanProgress { drive: string; files: number; bytes: number; current: string; done: boolean }

export interface FileItem { name: string; alloc: number; size: number; modified: number; attrs: number }

export interface FolderView {
  id: number;
  path: string;
  label: string;
  hint: string;
  size: number;
  files: number;
  crumbs: [number, string][];
  children: { id: number; name: string; label: string; hint: string; size: number; files: number; kind: string }[];
  topFiles: FileItem[];
  ownSize: number;
  ownFiles: number;
  foldedSize: number;
  foldedCount: number;
  privateBelow: number;
  scannedAt: number;
}

export interface BigFile { path: string; size: number; modified: number; label: string; place: string }
export interface Change { path: string; label: string; hint: string; before: number; after: number; delta: number; kind: string }
export interface Comparison { drive: string; from: ScanRow; to: ScanRow; usedDelta: number; grew: Change[]; shrank: Change[] }
export interface Sample { at: number; total: number; free: number }
export interface Timeline { scans: ScanRow[]; comparisons: Comparison[]; samples: Sample[] }

export interface Entry { path: string; size: number; modified: number; selected: boolean }
export interface PlanItem {
  id: string;
  group: "safe" | "check";
  category: string;
  title: string;
  description: string;
  impact: string;
  restore: string;
  size: number;
  files: number;
  selected: boolean;
  method: "delete" | "recycle" | "empty-bin" | "delete-project" | "online-only";
  needsClose: string[];
  entries: Entry[];
  references: string[];
  drives: string[];
}
export interface SystemAction { verb: string; label: string; consequence: string }
export interface SystemItem {
  id: string;
  title: string;
  what: string;
  size: number | null;
  sizeNote: string;
  safety: string;
  restore: string;
  level: "action" | "info" | "never";
  actions: SystemAction[];
  settings: [string, string] | null;
  warning: string | null;
}
export interface CleanupPlan { items: PlanItem[]; system: SystemItem[]; systemScanned: boolean }
export interface Outcome { freed: number; files: number; dirs: number; skipped: number; failed: number; notes: string[]; stopped: string | null }
export interface RunResult { id: string; title: string; method: string; outcome: Outcome }
export interface ActionResult { ok: boolean; message: string; freed: number }
export interface DupFile { path: string; modified: number; suggested: boolean }
export interface DupGroup { size: number; alloc: number; files: DupFile[] }
export interface AppView {
  id: string;
  name: string;
  publisher: string;
  version: string;
  installLocation: string;
  reportedSize: number;
  source: "program" | "store";
  packageName: string;
  removableExtra: string | null;
  measured: number | null;
}
export interface UpdateInfo { current: string; available: boolean; version: string | null; notes: string | null }
export interface CleanupRecord { id: number; at: number; item: string; label: string; method: string; freed: number; files: number; failed: number; detail: string }

function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (inTauri) return invoke<T>(cmd, args);
  return mock.answer(cmd, args) as Promise<T>;
}

export const api = {
  initialPage: () => call<string | null>("initial_page"),
  overview: () => call<Overview>("overview"),
  startScan: (drive: string) => call<void>("start_scan", { drive }),
  cancelScan: (drive: string) => call<void>("cancel_scan", { drive }),
  folder: (drive: string, id?: number) => call<FolderView>("folder", { drive, id: id ?? null }),
  timeline: (drive: string) => call<Timeline>("timeline", { drive }),
  largestFiles: (drive: string, under?: string) => call<BigFile[]>("largest_files", { drive, under: under ?? null }),
  cleanupPlan: () => call<CleanupPlan>("cleanup_plan"),
  runCleanup: (requests: { id: string; paths: string[] }[]) => call<RunResult[]>("run_cleanup", { requests }),
  systemAction: (verb: string, title: string) => call<ActionResult>("system_action", { verb, title }),
  findDuplicates: (folders?: string[]) => call<DupGroup[]>("find_duplicates", { folders: folders ?? null }),
  cancelDuplicates: () => call<void>("cancel_duplicates"),
  removeDuplicates: (paths: string[]) => call<Outcome>("remove_duplicates", { paths }),
  apps: () => call<AppView[]>("apps"),
  removeExtraApp: (pkg: string) => call<void>("remove_extra_app", { package: pkg }),
  history: () => call<CleanupRecord[]>("history"),
  getSettings: () => call<Settings>("get_settings"),
  saveSettings: (settings: Settings) => call<void>("save_settings", { settings }),
  openPath: (path: string) => call<void>("open_path", { path }),
  openTool: (target: string) => call<void>("open_tool", { target }),
  forgetHistory: () => call<void>("forget_history"),
  checkUpdate: () => call<UpdateInfo>("check_update"),
  installUpdate: () => call<void>("install_update"),
};

export function on<T>(event: string, handler: (payload: T) => void): () => void {
  if (!inTauri) return mock.on(event, handler as (p: unknown) => void);
  let un: UnlistenFn | null = null;
  let stopped = false;
  listen<T>(event, (e) => handler(e.payload)).then((u) => {
    if (stopped) u();
    else un = u;
  });
  return () => {
    stopped = true;
    un?.();
  };
}
