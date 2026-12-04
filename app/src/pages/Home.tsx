import { useEffect, useState } from "react";
import { api } from "../api";
import type { Shared } from "../App";
import type { DriveView } from "../api";
import { CATEGORY_COLORS, count, longDate, photos, signed, size, when } from "../format";
import { CategoryBar, Icon, Notice, Toggle, UsageBar, Working } from "../ui";

const FEATURE_UPDATE_NEEDS = 11 * 1024 ** 3;

function ScanLine({ d, p }: { d: DriveView; p: Shared }) {
  const prog = p.progress[d.letter];
  if (!prog) return null;
  return (
    <div className="stack">
      <Working text={`Looking through ${d.letter}… ${count(prog.files, "file")} so far. Nothing is changed or sent anywhere.`} />
      <span className="muted small mono">{prog.current}</span>
    </div>
  );
}

function MainDrive({ d, p }: { d: DriveView; p: Shared }) {
  const used = d.total - d.free;
  const low = d.free < d.total * 0.1;
  const top = d.categories.filter((c) => c.id !== "other").slice(0, 7);
  const rest = d.categories.filter((c) => !top.includes(c)).reduce((a, c) => a + c.size, 0);
  const parts = rest > 0 ? [...top, { id: "other", label: "Other files", size: rest }] : top;
  const hidden = d.hidden ?? 0;
  return (
    <section className="card stack loose" aria-labelledby={`drive-${d.letter}`}>
      <div className="row spread wrap">
        <div className="stack" style={{ gap: "0.2rem" }}>
          <span className="label-caps" id={`drive-${d.letter}`}>{d.isSystem ? `Windows drive (${d.letter})` : `${d.label || "Drive"} (${d.letter})`}</span>
          <span className="big-number" style={{ color: low ? "var(--warn)" : undefined }}>{size(d.free)} free</span>
          <span className="muted">
            of {size(d.total)}
            {photos(d.free) && ` · ${photos(d.free)}`}
          </span>
        </div>
        <div className="row wrap">
          <button className="btn" onClick={() => p.go("explore", d.letter)}>
            <Icon name="folder" /> Explore {d.letter}
          </button>
          <button className="btn quiet" onClick={() => p.scan(d.letter)} disabled={!!p.progress[d.letter]}>
            {d.lastScan ? "Check again" : `Check ${d.letter}`}
          </button>
        </div>
      </div>
      {d.categories.length > 0 ? (
        <>
          <CategoryBar parts={[...parts, { id: "free-hidden", label: "Hidden by Windows", size: hidden }]} total={d.total} />
          <div className="legend">
            {parts.map((c) => (
              <div className="legend-item" key={c.id}>
                <span className="swatch" style={{ background: CATEGORY_COLORS[c.id] ?? CATEGORY_COLORS.other }} />
                <span>{c.label}</span>
                <span className="size">{size(c.size)}</span>
              </div>
            ))}
            <div className="legend-item">
              <span className="swatch" style={{ background: "var(--surface-2)", outline: "1px solid var(--border)" }} />
              <span>Free</span>
              <span className="size">{size(d.free)}</span>
            </div>
            {hidden > 256 * 1024 ** 2 && (
              <div className="legend-item">
                <span className="swatch" style={{ background: "var(--border)" }} />
                <span>Hidden by Windows</span>
                <span className="size">{size(hidden)}</span>
              </div>
            )}
          </div>
          {d.lastScan && <span className="muted small">From the check {when(d.lastScan.finished)}.</span>}
        </>
      ) : (
        <UsageBar used={used} total={d.total} warn={low} />
      )}
      <ScanLine d={d} p={p} />
    </section>
  );
}

function Welcome({ p }: { p: Shared }) {
  const o = p.overview!;
  const s = o.settings;
  const fixed = o.drives.filter((d) => d.kind === "fixed");
  const start = () => {
    p.saveSettings({ ...s, firstRunDone: true });
    const sys = fixed.find((d) => d.isSystem) ?? fixed[0];
    if (sys) p.scan(sys.letter);
  };
  return (
    <section className="card stack loose">
      <h1>Let's see what is using your space</h1>
      <p className="muted" style={{ maxWidth: "40rem" }}>
        I look through your drives and tell you, in plain words, what takes up the room and what has grown. Nothing is deleted
        unless you choose it, and nothing about your files leaves this PC.
      </p>
      <div className="stack" style={{ maxWidth: "36rem" }}>
        <Toggle
          label="Check my drives once a day"
          help="A quick, quiet look when you are not busy, so I can tell you what changed."
          checked={s.watch}
          onChange={(v) => p.saveSettings({ ...s, watch: v })}
        />
        <Toggle
          label="Show free space on my desktop"
          help="A small card with a bar for each drive. You can move it or hide it any time."
          checked={s.widget}
          onChange={(v) => p.saveSettings({ ...s, widget: v })}
        />
      </div>
      <div>
        <button className="btn primary large" onClick={start}>
          Check my drives
        </button>
      </div>
      <span className="muted small">It usually takes about a minute.</span>
    </section>
  );
}

/** A plain summary to paste to someone who helps you. No file or folder names are included. */
function summary(drives: DriveView[]): string {
  const lines = ["What Ate My Disk — summary", ""];
  for (const d of drives.filter((x) => x.kind === "fixed")) {
    lines.push(`${d.letter}${d.isSystem ? " (Windows)" : ""}: ${size(d.free)} free of ${size(d.total)}`);
    if (d.dayChange != null) lines.push(`  Change since yesterday: ${signed(d.dayChange)}`);
    if (d.weekChange != null) lines.push(`  Change over a week: ${signed(d.weekChange)}`);
    for (const c of d.categories.slice(0, 8)) lines.push(`  ${c.label}: ${size(c.size)}`);
    if (d.hidden != null) lines.push(`  Kept private by Windows: ${size(d.hidden)}`);
    if (d.lastScan) lines.push(`  Last checked: ${when(d.lastScan.finished)}`);
    lines.push("");
  }
  return lines.join("\r\n");
}

function CopySummary({ drives }: { drives: DriveView[] }) {
  const [done, setDone] = useState(false);
  return (
    <button
      className="btn quiet"
      onClick={async () => {
        await navigator.clipboard.writeText(summary(drives));
        setDone(true);
        setTimeout(() => setDone(false), 2500);
      }}
      title="Copies sizes only, no file names, so you can paste it to someone helping you"
    >
      <Icon name={done ? "check" : "copy"} size={18} /> {done ? "Copied" : "Copy a summary for a helper"}
    </button>
  );
}

export default function Home(p: Shared) {
  const o = p.overview;
  const hasScan = !!o?.drives.some((d) => d.lastScan);
  useEffect(() => {
    // Work out once, quietly, how much the safe caches would free.
    if (hasScan && p.safeTotal == null) {
      api.cleanupPlan().then((pl) =>
        p.setSafeTotal(pl.items.filter((i) => i.group === "safe" && i.selected && i.needsClose.length === 0).reduce((a, i) => a + i.size, 0)),
      );
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hasScan]);
  if (!o) return <div className="page"><Working text="Opening…" /></div>;
  const fixed = o.drives.filter((d) => d.kind === "fixed");
  const sys = fixed.find((d) => d.isSystem) ?? fixed[0];
  const others = o.drives.filter((d) => d !== sys);
  const neverChecked = !fixed.some((d) => d.lastScan) && !Object.keys(p.progress).length;

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>Your drives</h1>
          <p>{o.lastCheck ? `Last checked ${when(o.lastCheck)}.` : "Not checked yet."}</p>
        </div>
        {o.lastCheck && <CopySummary drives={o.drives} />}
      </div>

      {p.update && (
        <Notice kind="good" icon="sparkle">
          <strong>Version {p.update.version} of What Ate My Disk is ready.</strong>
          {p.update.notes && <span className="muted">{p.update.notes}</span>}
          <div><button className="btn small primary" onClick={() => p.go("settings")}>See the update</button></div>
        </Notice>
      )}

      {neverChecked && !o.settings.firstRunDone ? <Welcome p={p} /> : sys && <MainDrive d={sys} p={p} />}

      {sys && sys.lastScan && (
        <div className="grid-3">
          <section className="card stack">
            <span className="label-caps">Since the last check</span>
            {(() => {
              const prev = sys.prevScan;
              const last = sys.lastScan!;
              if (!prev) {
                return (
                  <>
                    <span className="mid-number">First check</span>
                    <span className="muted small">After the next check I can show what changed.</span>
                  </>
                );
              }
              const delta = last.total - last.free - (prev.total - prev.free);
              return (
                <>
                  <span className="mid-number" style={{ color: delta < -64 * 1024 ** 2 ? "var(--good)" : undefined }}>
                    {Math.abs(delta) < 64 * 1024 ** 2 ? "About the same" : delta < 0 ? `${size(-delta)} freed` : `${size(delta)} more used`}
                  </span>
                  <span className="muted small">
                    Compared with the check {when(prev.finished)}.
                    {sys.weekChange != null && Math.abs(sys.weekChange) >= 1024 ** 3 && ` ${signed(sys.weekChange)} over the last week.`}
                  </span>
                </>
              );
            })()}
            <div><button className="btn quiet small" onClick={() => p.go("whatgrew", sys.letter)}>See what changed <Icon name="chevron" size={16} /></button></div>
          </section>
          <section className="card stack accent">
            <span className="label-caps">Make space safely</span>
            <span className="mid-number">{p.safeTotal == null ? "Working it out…" : p.safeTotal < 64 * 1024 ** 2 ? "Already tidy" : `About ${size(p.safeTotal)}`}</span>
            <span className="small">
              {p.safeTotal != null && p.safeTotal >= 64 * 1024 ** 2
                ? "of caches and temporary files can go without losing anything. More is listed for you to look at."
                : "See what can go on this PC. Nothing is removed until you choose."}
            </span>
            <div><button className="btn primary small" onClick={() => p.go("clean")}>See what can go</button></div>
          </section>
          <section className="card stack">
            <span className="label-caps">Space Windows keeps out of sight</span>
            {sys.hidden != null && sys.hidden < 512 * 1024 ** 2 ? (
              <>
                <span className="mid-number">Nothing hidden</span>
                <span className="muted small">The last check could see the whole drive. Windows' own space is explained on Make space.</span>
              </>
            ) : (
              <>
                <span className="mid-number">{sys.hidden != null ? size(sys.hidden) : "—"}</span>
                <span className="muted small">Restore points, system records and private folders. Some of it can be shrunk with Windows' own tools.</span>
              </>
            )}
            <div><button className="btn quiet small" onClick={() => p.go("clean")}>Explain it <Icon name="chevron" size={16} /></button></div>
          </section>
        </div>
      )}

      {sys?.forecast && (
        <Notice icon="trend">
          <strong>At this rate, {sys.letter} will be full around {longDate(sys.forecast.fullAt)}.</strong>
          <span className="muted">It has been filling up by about {size(sys.forecast.perDay)} a day.</span>
        </Notice>
      )}

      {sys && sys.free < 20 * 1024 ** 3 && (
        <Notice kind={sys.free < FEATURE_UPDATE_NEEDS ? "warn" : undefined} icon="windows">
          <strong>
            {sys.free < FEATURE_UPDATE_NEEDS
              ? `The next big Windows update needs about ${size(FEATURE_UPDATE_NEEDS)} free. ${sys.letter} has ${size(sys.free)}.`
              : `${sys.letter} has enough room for the next Windows update, but not much more.`}
          </strong>
          <span className="muted">
            Small drives fill up quickly. Make space safely first; if that is not enough, Windows can use a USB drive of 16 GB or more during big updates.
          </span>
          <div><button className="btn small" onClick={() => p.go("clean")}>Make space</button></div>
        </Notice>
      )}

      {others.length > 0 && (
        <section className="card">
          <h2 style={{ marginBottom: "0.5rem" }}>Other drives</h2>
          <div className="list">
            {others.map((d) => (
              <div className="list-row" key={d.letter}>
                <div className="stack" style={{ gap: "0.35rem" }}>
                  <div className="row wrap">
                    <Icon name="drive" />
                    <strong>{d.label ? `${d.label} (${d.letter})` : d.letter}</strong>
                    {d.kind === "removable" && <span className="tag">USB</span>}
                    <span className="muted small">{size(d.free)} free of {size(d.total)}</span>
                  </div>
                  <UsageBar used={d.total - d.free} total={d.total} warn={d.free < d.total * 0.05} />
                  <ScanLine d={d} p={p} />
                </div>
                <div className="row">
                  {d.scannedNow && <button className="btn small" onClick={() => p.go("explore", d.letter)}>Explore</button>}
                  <button className="btn small quiet" onClick={() => p.scan(d.letter)} disabled={!!p.progress[d.letter]}>
                    {d.lastScan ? "Check again" : "Check"}
                  </button>
                </div>
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
