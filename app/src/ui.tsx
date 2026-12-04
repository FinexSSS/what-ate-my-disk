// Small shared pieces: icons, bars, toggles, dialogs.

import { useEffect, useRef, type ReactNode } from "react";
import { CATEGORY_COLORS, size } from "./format";

type IconName =
  | "home" | "trend" | "sparkle" | "folder" | "apps" | "clock" | "gear" | "drive" | "check" | "info"
  | "warn" | "open" | "chevron" | "back" | "shield" | "copy" | "windows";

const PATHS: Record<IconName, string> = {
  home: "M3 10.5 12 3l9 7.5M5 9v11h5v-6h4v6h5V9",
  trend: "M3 17l6-6 4 4 8-8M15 7h6v6",
  sparkle: "M12 3v4M12 17v4M3 12h4M17 12h4M6 6l2.5 2.5M15.5 15.5 18 18M6 18l2.5-2.5M15.5 8.5 18 6",
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  apps: "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z",
  clock: "M12 7v5l3 2M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0z",
  gear: "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.9.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.9V9c.3.6.9 1 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z",
  drive: "M3 8a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM7 12h6M17 12h.01",
  check: "M5 12.5 10 17l9-10",
  info: "M12 16v-5M12 8h.01M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0z",
  warn: "M12 9v4M12 17h.01M10.3 3.9 2 18a2 2 0 0 0 1.7 3h16.6a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z",
  open: "M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5",
  chevron: "M9 6l6 6-6 6",
  back: "M15 6l-6 6 6 6",
  shield: "M12 3l8 3v6c0 4.5-3.4 8.3-8 9-4.6-.7-8-4.5-8-9V6z",
  copy: "M8 8h11v11H8zM5 16V5h11",
  windows: "M3 5.5 10 4.5v7H3zM12 4.2 21 3v8.5h-9zM3 13h7v6.5L3 18.5zM12 13h9V21l-9-1.2z",
};

export function Icon({ name, size: s = 20 }: { name: IconName; size?: number }) {
  return (
    <svg width={s} height={s} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d={PATHS[name]} />
    </svg>
  );
}

export function Logo({ size: s = 28 }: { size?: number }) {
  return (
    <svg width={s} height={s} viewBox="0 0 64 64" aria-hidden="true">
      <rect x="2.5" y="2.5" width="59" height="59" rx="14" fill="#0f766e" />
      <path d="M17.5 20.6h22.6a6 6 0 0 0 9.2 6.9V37.6a5.6 5.6 0 0 1-5.6 5.6H17.5a5.6 5.6 0 0 1-5.6-5.6V26.2a5.6 5.6 0 0 1 5.6-5.6z" fill="#fff" />
      <rect x="16.9" y="28.4" width="23.1" height="7.1" rx="3.5" fill="#0f766e" />
      <circle cx="46.5" cy="31.9" r="2.8" fill="#2db4a5" />
    </svg>
  );
}

/** A stacked bar of categories; `rest` fills the remaining space with the free colour. */
export function CategoryBar({ parts, total, thin }: { parts: { id: string; size: number; label: string }[]; total: number; thin?: boolean }) {
  return (
    <div className={thin ? "bar thin" : "bar"} role="img" aria-label={parts.map((p) => `${p.label} ${size(p.size)}`).join(", ")}>
      {parts.map((p) => (
        <span key={p.id} title={`${p.label}: ${size(p.size)}`} style={{ width: `${(p.size / total) * 100}%`, background: CATEGORY_COLORS[p.id] ?? "var(--border)" }} />
      ))}
    </div>
  );
}

export function UsageBar({ used, total, warn }: { used: number; total: number; warn?: boolean }) {
  const pct = Math.min(100, Math.max(0, (used / Math.max(total, 1)) * 100));
  return (
    <div className="bar thin" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(pct)} aria-label={`${Math.round(pct)}% used`}>
      <span style={{ width: `${pct}%`, background: warn ? "var(--warn)" : "var(--accent)" }} />
    </div>
  );
}

export function Toggle({ label, help, checked, onChange }: { label: string; help?: string; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <label className="toggle">
      <span className="stack" style={{ gap: "0.15rem" }}>
        <span style={{ fontWeight: 600 }}>{label}</span>
        {help && <span className="muted small">{help}</span>}
      </span>
      <span className="switch">
        <input type="checkbox" role="switch" checked={checked} onChange={(e) => onChange(e.target.checked)} />
        <span className="track" />
        <span className="knob" />
      </span>
    </label>
  );
}

export function Modal({ title, children, actions, onClose }: { title: string; children: ReactNode; actions: ReactNode; onClose?: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const prev = document.activeElement as HTMLElement | null;
    ref.current?.querySelector<HTMLElement>("button, [tabindex]")?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && onClose) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      prev?.focus();
    };
  }, [onClose]);
  return (
    <div className="backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose?.()}>
      <div className="modal" role="dialog" aria-modal="true" aria-label={title} ref={ref}>
        <h2>{title}</h2>
        {children}
        <div className="modal-actions">{actions}</div>
      </div>
    </div>
  );
}

export function Working({ text }: { text: string }) {
  return (
    <div className="stack" role="status" aria-live="polite">
      <span>{text}</span>
      <div className="progress"><span /></div>
    </div>
  );
}

export function Notice({ kind, icon, children }: { kind?: "warn" | "good"; icon?: IconName; children: ReactNode }) {
  return (
    <div className={`notice ${kind ?? ""}`}>
      <span style={{ marginTop: "0.1rem", color: kind === "warn" ? "var(--warn)" : "var(--accent-strong)" }}>
        <Icon name={icon ?? (kind === "warn" ? "warn" : "info")} />
      </span>
      <div className="stack" style={{ gap: "0.3rem" }}>{children}</div>
    </div>
  );
}

function sameDay(a: number, b: number) {
  return new Date(a * 1000).toDateString() === new Date(b * 1000).toDateString();
}

function axisLabel(x0: number, x1: number) {
  const d = new Date(x0 * 1000);
  return sameDay(x0, x1) ? d.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }) : d.toLocaleDateString(undefined, { day: "numeric", month: "short" });
}

/** Used-space line chart from free-space samples. */
export function UsageChart({ samples }: { samples: { at: number; total: number; free: number }[] }) {
  if (samples.length < 2) return null;
  const W = 640, H = 170, P = 56;
  const pts = samples.map((s) => ({ x: s.at, y: s.total - s.free }));
  const x0 = pts[0].x, x1 = pts[pts.length - 1].x;
  const ys = pts.map((p) => p.y);
  let lo = Math.min(...ys), hi = Math.max(...ys);
  const pad = Math.max((hi - lo) * 0.2, 1024 ** 3);
  lo -= pad;
  hi += pad;
  const sx = (x: number) => P + ((x - x0) / Math.max(x1 - x0, 1)) * (W - P - 8);
  const sy = (y: number) => 8 + (1 - (y - lo) / (hi - lo)) * (H - P);
  const d = pts.map((p, i) => `${i ? "L" : "M"}${sx(p.x).toFixed(1)},${sy(p.y).toFixed(1)}`).join(" ");
  const area = `${d} L${sx(x1)},${H - P + 8} L${sx(x0)},${H - P + 8} Z`;
  const ticks = [lo + (hi - lo) * 0.2, lo + (hi - lo) * 0.5, lo + (hi - lo) * 0.8];
  return (
    <svg className="chart" viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-label={`Used space went from ${size(ys[0])} to ${size(ys[ys.length - 1])}`}>
      {ticks.map((t) => (
        <g key={t}>
          <line className="grid" x1={P} x2={W - 8} y1={sy(t)} y2={sy(t)} />
          <text x={2} y={sy(t) + 4}>{size(t).replace(".0", "")}</text>
        </g>
      ))}
      <path className="area" d={area} />
      <path className="line" d={d} />
      <text x={P} y={H - 6}>{axisLabel(x0, x1)}</text>
      <text x={W - 8} y={H - 6} textAnchor="end">{sameDay(x0, x1) ? new Date(x1 * 1000).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }) : "Today"}</text>
    </svg>
  );
}
