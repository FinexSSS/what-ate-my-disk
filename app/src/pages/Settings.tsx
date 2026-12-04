import { useState } from "react";
import type { Shared } from "../App";
import { api, type Settings } from "../api";
import { Modal, Toggle } from "../ui";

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
          <p>Everything stays on this PC. The app sends nothing anywhere.</p>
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
          What Ate My Disk 0.1.2 · Free software under the GNU GPL version 3. Cleanup rules and their descriptions come from MangoDisk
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
