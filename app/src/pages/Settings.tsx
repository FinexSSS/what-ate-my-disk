import { useEffect, useState } from "react";
import type { Shared } from "../App";
import { api, on, type Settings, type UpdateInfo } from "../api";
import { Modal, Notice, Toggle, Working } from "../ui";

function Updates({ auto, setAuto, version }: { auto: boolean; setAuto: (v: boolean) => void; version: string }) {
  const [state, setState] = useState<"idle" | "checking" | "installing">("idle");
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [progress, setProgress] = useState<[number, number | null] | null>(null);
  useEffect(() => on<[number, number | null]>("update-progress", setProgress), []);

  const check = async () => {
    setState("checking");
    setError(null);
    try {
      setInfo(await api.checkUpdate());
    } catch (e) {
      setError(String(e));
    }
    setState("idle");
  };
  const install = async () => {
    setState("installing");
    setError(null);
    try {
      await api.installUpdate();
    } catch (e) {
      setError(String(e));
      setState("idle");
    }
  };
  const pct = progress && progress[1] ? Math.round((progress[0] / progress[1]) * 100) : null;

  return (
    <section className="card stack">
      <h2>Updates</h2>
      <div className="row spread wrap">
        <span>
          You have version <strong>{info?.current ?? version}</strong>.
          {info && !info.available && " It is the newest version."}
        </span>
        <button className="btn" onClick={check} disabled={state !== "idle"}>Check for updates</button>
      </div>
      {state === "checking" && <Working text="Asking GitHub for the newest version…" />}
      {info?.available && state !== "installing" && (
        <Notice kind="good" icon="sparkle">
          <strong>Version {info.version} is ready to install.</strong>
          {info.notes && <span>{info.notes}</span>}
          <span className="muted small">The app closes while the installer runs and opens again by itself. Your settings and history are kept.</span>
          <div><button className="btn primary" onClick={install}>Install and restart</button></div>
        </Notice>
      )}
      {state === "installing" && <Working text={pct != null ? `Downloading the update… ${pct}%` : "Downloading the update…"} />}
      {error && <Notice kind="warn"><span>{error}</span></Notice>}
      <Toggle
        label="Check for updates when the app opens"
        help="At most once a day. Only the version number is asked from GitHub; nothing about your PC is sent."
        checked={auto}
        onChange={setAuto}
      />
    </section>
  );
}

const HOURS = Array.from({ length: 24 }, (_, h) => h);
const hourText = (h: number) => new Date(2000, 0, 1, h).toLocaleTimeString(undefined, { hour: "numeric" });

export default function SettingsPage(p: Shared) {
  const s = p.overview?.settings;
  const [forget, setForget] = useState(false);
  if (!s) return null;
  const set = (patch: Partial<Settings>) => p.saveSettings({ ...s, ...patch });
  const fixed = p.overview?.drives.filter((d) => d.kind === "fixed") ?? [];

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>Settings</h1>
          <p>Everything stays on this PC. The app only contacts GitHub when it checks for updates.</p>
        </div>
      </div>

      <section className="card">
        <h2>Watching your drives</h2>
        <Toggle label="Check my drives once a day" help="A quiet look when you are not using the PC, on mains power. Starts with Windows." checked={s.watch} onChange={(v) => set({ watch: v })} />
        <Toggle
          label="Clean safe caches automatically once a week"
          help={s.watch ? "Only the caches that rebuild themselves, the same ones ticked for you on Make space. Apps that are open are skipped. Everything is listed in History." : "Turn on the daily check first."}
          checked={s.autoClean && s.watch}
          onChange={(v) => s.watch && set({ autoClean: v })}
        />
        <Toggle label="Notifications" help="At most one a day: when a drive grows fast, a file grows out of control, or a drive is nearly full." checked={s.notifications} onChange={(v) => set({ notifications: v })} />
        <div className="toggle">
          <span className="stack" style={{ gap: "0.15rem" }}>
            <span style={{ fontWeight: 600 }}>Quiet hours</span>
            <span className="muted small">No notifications between these times.</span>
          </span>
          <span className="row">
            <select value={s.quietFrom} onChange={(e) => set({ quietFrom: Number(e.target.value) })} aria-label="Quiet from">
              {HOURS.map((h) => <option key={h} value={h}>{hourText(h)}</option>)}
            </select>
            <span className="muted">to</span>
            <select value={s.quietUntil} onChange={(e) => set({ quietUntil: Number(e.target.value) })} aria-label="Quiet until">
              {HOURS.map((h) => <option key={h} value={h}>{hourText(h)}</option>)}
            </select>
          </span>
        </div>
        {fixed.length > 1 && (
          <div className="toggle" style={{ alignItems: "flex-start" }}>
            <span className="stack" style={{ gap: "0.15rem" }}>
              <span style={{ fontWeight: 600 }}>Drives to check</span>
              <span className="muted small">Untick a drive to leave it out of the daily check and the widget.</span>
            </span>
            <span className="stack">
              {fixed.map((d) => (
                <label key={d.letter} className="row">
                  <input
                    type="checkbox"
                    checked={!s.skipDrives.includes(d.letter)}
                    onChange={(e) => set({ skipDrives: e.target.checked ? s.skipDrives.filter((x) => x !== d.letter) : [...s.skipDrives, d.letter] })}
                  />
                  {d.label ? `${d.label} (${d.letter})` : d.letter}
                </label>
              ))}
            </span>
          </div>
        )}
      </section>

      <section className="card">
        <h2>Desktop widget</h2>
        <Toggle label="Show free space on my desktop" help="A small card with a bar for each drive. Drag it anywhere; double-click it to open this app." checked={s.widget} onChange={(v) => set({ widget: v })} />
        <Toggle label="Keep it on top of other windows" checked={s.widgetOnTop} onChange={(v) => set({ widgetOnTop: v })} />
      </section>

      <section className="card">
        <h2>File Explorer</h2>
        <Toggle
          label={`Add "What's taking space here?" to the right-click menu`}
          help={'Right-click any folder or drive to see what fills it. On Windows 11 it is under "Show more options".'}
          checked={s.explorerMenu}
          onChange={(v) => set({ explorerMenu: v })}
        />
      </section>

      <section className="card">
        <h2>Look and feel</h2>
        <div className="toggle">
          <span style={{ fontWeight: 600 }}>Text size</span>
          <span className="chips" role="group" aria-label="Text size">
            {(["normal", "large", "larger"] as const).map((t) => (
              <button key={t} className="chip" aria-pressed={s.textSize === t} onClick={() => set({ textSize: t })}>
                {t === "normal" ? "Normal" : t === "large" ? "Large" : "Larger"}
              </button>
            ))}
          </span>
        </div>
        <div className="toggle">
          <span style={{ fontWeight: 600 }}>Colours</span>
          <span className="chips" role="group" aria-label="Colours">
            {(["system", "light", "dark"] as const).map((t) => (
              <button key={t} className="chip" aria-pressed={s.theme === t} onClick={() => set({ theme: t })}>
                {t === "system" ? "Same as Windows" : t === "light" ? "Light" : "Dark"}
              </button>
            ))}
          </span>
        </div>
        <Toggle label="Show technical details" help="File paths and sources for experienced users." checked={s.expert} onChange={(v) => set({ expert: v })} />
      </section>

      <Updates auto={s.autoUpdateCheck} setAuto={(v) => set({ autoUpdateCheck: v })} version={p.overview?.version ?? ""} />

      <section className="card stack">
        <h2>Your data</h2>
        <p className="muted">
          The history of your drives (folder sizes and the largest file names) is kept in a small database in your user folder, so that
          the app can show what changed. It never leaves this PC.
        </p>
        <div><button className="btn" onClick={() => setForget(true)}>Forget all history</button></div>
      </section>

      <section className="card stack">
        <h2>About</h2>
        <p className="muted small">
          What Ate My Disk {p.overview?.version} · Free software under the GNU GPL version 3. Cleanup rules and their descriptions come from MangoDisk
          (github.com/harry0703/MangoDisk), also GPL-3.0.
        </p>
      </section>

      {forget && (
        <Modal title="Forget all history?" onClose={() => setForget(false)}
          actions={<><button className="btn" onClick={() => setForget(false)}>Keep it</button><button className="btn primary" onClick={async () => { await api.forgetHistory(); setForget(false); p.reload(); }}>Forget history</button></>}>
          <p>The app forgets every past check, so "What grew" starts again from the next check. Your files are not touched.</p>
        </Modal>
      )}
    </div>
  );
}
