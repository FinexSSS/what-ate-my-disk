import { useCallback, useEffect, useState } from "react";
import { api, on, type Overview, type ScanProgress, type Settings, type UpdateInfo } from "./api";
import { size, when } from "./format";
import { Icon, Logo, UsageBar } from "./ui";
import Home from "./pages/Home";
import WhatGrew from "./pages/WhatGrew";
import Clean from "./pages/Clean";
import Explore from "./pages/Explore";
import Apps from "./pages/Apps";
import History from "./pages/History";
import SettingsPage from "./pages/Settings";

export type Page = "home" | "whatgrew" | "clean" | "explore" | "apps" | "history" | "settings";

const NAV: { id: Page; label: string; icon: Parameters<typeof Icon>[0]["name"] }[] = [
  { id: "home", label: "Home", icon: "home" },
  { id: "whatgrew", label: "What grew", icon: "trend" },
  { id: "clean", label: "Make space", icon: "sparkle" },
  { id: "explore", label: "Explore", icon: "folder" },
  { id: "apps", label: "Apps", icon: "apps" },
  { id: "history", label: "History", icon: "clock" },
  { id: "settings", label: "Settings", icon: "gear" },
];

export interface Shared {
  overview: Overview | null;
  reload: () => void;
  go: (page: Page, drive?: string) => void;
  progress: Record<string, ScanProgress>;
  scan: (drive: string) => void;
  drive: string | null;
  setDrive: (d: string) => void;
  saveSettings: (s: Settings) => Promise<void>;
  /** Space the safe, preselected caches would free (null until it has been worked out). */
  safeTotal: number | null;
  setSafeTotal: (n: number) => void;
  /** Drive the Make space page is limited to (null = all drives). */
  cleanScope: string | null;
  setCleanScope: (d: string | null) => void;
  /** A newer version found by the automatic check, if any. */
  update: UpdateInfo | null;
}

function applyLook(s: Settings | undefined) {
  const root = document.documentElement;
  root.dataset.text = s?.textSize ?? "normal";
  const dark = s?.theme === "dark" || ((s?.theme ?? "system") === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
  root.dataset.theme = dark ? "dark" : "light";
}

export default function App() {
  const [page, setPage] = useState<Page>("home");
  const [overview, setOverview] = useState<Overview | null>(null);
  const [progress, setProgress] = useState<Record<string, ScanProgress>>({});
  const [drive, setDrive] = useState<string | null>(null);
  const [safeTotal, setSafeTotal] = useState<number | null>(null);
  const [cleanScope, setCleanScope] = useState<string | null>(null);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const autoCheck = overview?.settings.autoUpdateCheck ?? false;
  useEffect(() => {
    // At most once a day, and only when the user turned it on.
    if (!autoCheck) return;
    const last = Number(localStorage.getItem("lastUpdateCheck") ?? 0);
    if (Date.now() - last < 86400000) return;
    localStorage.setItem("lastUpdateCheck", String(Date.now()));
    api.checkUpdate().then((u) => u.available && setUpdate(u)).catch(() => {});
  }, [autoCheck]);

  const reload = useCallback(() => {
    api.overview().then((o) => {
      setOverview(o);
      applyLook(o.settings);
      setDrive((d) => d ?? o.drives.find((x) => x.isSystem)?.letter ?? o.drives[0]?.letter ?? null);
    });
  }, []);

  useEffect(() => {
    reload();
    const navigate = (p: string) => {
      if (p.startsWith("explore|")) {
        const target = p.slice("explore|".length);
        setDrive(target);
        setPage("explore");
        setProgress((all) => ({ ...all, [target]: { drive: target, files: 0, bytes: 0, current: "", done: false } }));
        api.startScan(target);
      } else setPage(p as Page);
    };
    api.initialPage().then((p) => p && navigate(p));
    const offNav = on<string>("navigate", navigate);
    const offScan = on<ScanProgress>("scan-progress", (p) => {
      setProgress((all) => {
        const next = { ...all };
        if (p.done) delete next[p.drive];
        else next[p.drive] = p;
        return next;
      });
      if (p.done) reload();
    });
    const mq = matchMedia("(prefers-color-scheme: dark)");
    const onScheme = () => applyLook(overview?.settings);
    mq.addEventListener("change", onScheme);
    return () => {
      offNav();
      offScan();
      mq.removeEventListener("change", onScheme);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reload]);

  const scan = useCallback((d: string) => {
    setProgress((all) => ({ ...all, [d]: { drive: d, files: 0, bytes: 0, current: "", done: false } }));
    api.startScan(d);
  }, []);

  const go = useCallback((p: Page, d?: string) => {
    if (p === "clean") setCleanScope(d ?? null);
    else if (d) setDrive(d);
    setPage(p);
    document.querySelector("main")?.scrollTo({ top: 0 });
  }, []);

  const saveSettings = useCallback(async (s: Settings) => {
    applyLook(s);
    setOverview((o) => (o ? { ...o, settings: s } : o));
    await api.saveSettings(s);
  }, []);

  const shared: Shared = { overview, reload, go, progress, scan, drive, setDrive, saveSettings, safeTotal, setSafeTotal, cleanScope, setCleanScope, update };
  const scanning = Object.keys(progress).length > 0;
  const sysDrive = overview?.drives.find((d) => d.isSystem);

  return (
    <div className="layout">
      <nav className="sidebar" aria-label="Main">
        <div className="brand">
          <Logo />
          <span>What Ate My Disk</span>
        </div>
        {NAV.map((n) => (
          <button key={n.id} className="nav-item" aria-current={page === n.id ? "page" : undefined} onClick={() => go(n.id)}>
            <Icon name={n.icon} />
            <span>{n.label}</span>
          </button>
        ))}
        {sysDrive && (
          <div className="side-drive" aria-label={`${sysDrive.letter} ${size(sysDrive.free)} free of ${size(sysDrive.total)}`}>
            <span><strong>{sysDrive.letter}</strong> {size(sysDrive.free)} free</span>
            <UsageBar used={sysDrive.total - sysDrive.free} total={sysDrive.total} warn={sysDrive.free < sysDrive.total * 0.1} />
          </div>
        )}
        <div className="sidebar-foot">
          {scanning ? "Looking through your drives…" : overview?.lastCheck ? `Last checked ${when(overview.lastCheck)}` : "Not checked yet"}
        </div>
      </nav>
      <main>
        {page === "home" && <Home {...shared} />}
        {page === "whatgrew" && <WhatGrew {...shared} />}
        {page === "clean" && <Clean {...shared} />}
        {page === "explore" && <Explore {...shared} />}
        {page === "apps" && <Apps {...shared} />}
        {page === "history" && <History {...shared} />}
        {page === "settings" && <SettingsPage {...shared} />}
      </main>
    </div>
  );
}
