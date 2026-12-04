import { useEffect, useState } from "react";
import type { Shared } from "../App";
import { api, type Change, type Timeline } from "../api";
import { shortDay, signed, size, when } from "../format";

function sameDay(a: number, b: number) {
  return new Date(a * 1000).toDateString() === new Date(b * 1000).toDateString();
}

function heading(i: number, from: number, to: number) {
  if (i === 0) return "Latest change";
  if (sameDay(from, to)) {
    const t = (u: number) => new Date(u * 1000).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
    return `${shortDay(to)}, ${t(from)} to ${t(to)}`;
  }
  return `${shortDay(from)} to ${shortDay(to)}`;
}
import { Icon, Notice, UsageChart, Working } from "../ui";

function ChangeRow({ c, expert }: { c: Change; expert: boolean }) {
  return (
    <div className="list-row">
      <div className="stack" style={{ gap: "0.2rem" }}>
        <strong>{c.label}</strong>
        {c.hint && <span className="muted small">{c.hint}</span>}
        {(expert || c.kind !== "folder") && <span className="mono muted">{c.path}</span>}
        {c.kind === "newFile" && <span><span className="tag">New file</span></span>}
      </div>
      <div className="row">
        <span className="size-col" style={{ color: c.delta > 0 ? "var(--text)" : "var(--good)" }}>{signed(c.delta)}</span>
        <button className="btn small quiet" onClick={() => api.openPath(c.path)} title="Show in File Explorer" aria-label={`Show ${c.label} in File Explorer`}>
          <Icon name="open" size={18} />
        </button>
      </div>
    </div>
  );
}

export default function WhatGrew(p: Shared) {
  const [data, setData] = useState<Timeline | null>(null);
  const [showShrank, setShowShrank] = useState<number | null>(null);
  const drives = p.overview?.drives.filter((d) => d.kind === "fixed") ?? [];
  const drive = p.drive ?? drives[0]?.letter;
  const expert = p.overview?.settings.expert ?? false;

  useEffect(() => {
    if (!drive) return;
    setData(null);
    api.timeline(drive).then(setData);
  }, [drive, p.overview?.lastCheck]);

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>What grew</h1>
          <p>What changed on your drive between checks, in plain words.</p>
        </div>
        <div className="chips" role="group" aria-label="Drive">
          {drives.map((d) => (
            <button key={d.letter} className="chip" aria-pressed={d.letter === drive} onClick={() => p.setDrive(d.letter)}>
              {d.letter}
            </button>
          ))}
        </div>
      </div>

      {!data && <Working text="Comparing your checks…" />}

      {data && data.samples.length >= 2 && (
        <section className="card stack">
          <h2>Used space on {drive}</h2>
          <UsageChart samples={data.samples} />
        </section>
      )}

      {data && data.comparisons.length === 0 && (
        <section className="card empty">
          <Icon name="clock" size={36} />
          <h2>Nothing to compare yet</h2>
          <p>
            I need at least two checks of {drive} to show what changed.
            {p.overview?.settings.watch
              ? " I check once a day, so come back tomorrow."
              : " Turn on daily checks and I will look once a day when you are not busy."}
          </p>
          {!p.overview?.settings.watch && p.overview && (
            <button className="btn primary" onClick={() => p.saveSettings({ ...p.overview!.settings, watch: true })}>
              Check once a day
            </button>
          )}
        </section>
      )}

      {data?.comparisons.map((c, i) => (
        <section className="card stack" key={c.to.id}>
          <div className="row spread wrap">
            <div className="stack" style={{ gap: "0.15rem" }}>
              <h2>{heading(i, c.from.finished, c.to.finished)}</h2>
              <span className="muted small">From the check {when(c.from.finished)} to the one {when(c.to.finished)}.</span>
            </div>
            <span className={`tag ${c.usedDelta > 0 ? "warn" : "good"}`} style={{ fontSize: "0.95rem", padding: "0.3rem 0.8rem" }}>
              {Math.abs(c.usedDelta) < 64 * 1024 ** 2 ? "About the same" : c.usedDelta > 0 ? `${size(c.usedDelta)} more used` : `${size(-c.usedDelta)} freed`}
            </span>
          </div>
          {c.usedDelta < -64 * 1024 ** 2 && c.shrank.length > 0 && (
            <>
              <h3>What got smaller</h3>
              <div className="list">{c.shrank.map((g) => <ChangeRow key={g.path} c={g} expert={expert} />)}</div>
            </>
          )}
          {c.usedDelta < -64 * 1024 ** 2 && c.shrank.length > 0 && c.grew.length > 0 && <h3>What grew</h3>}
          {c.grew.length > 0 ? (
            <div className="list">{c.grew.map((g) => <ChangeRow key={g.path} c={g} expert={expert} />)}</div>
          ) : (
            !(c.usedDelta < -64 * 1024 ** 2 && c.shrank.length > 0) && <p className="muted">No single folder grew by more than 50 MB.</p>
          )}
          {c.usedDelta >= 1024 ** 3 && c.grew.reduce((a, g) => a + g.delta, 0) < c.usedDelta * 0.5 && (
            <Notice icon="info">
              <span>
                Most of this growth is in places Windows keeps private, such as restore points or update files. See "Space Windows
                keeps out of sight" on the Make space page.
              </span>
            </Notice>
          )}
          {c.shrank.length > 0 && c.usedDelta >= -64 * 1024 ** 2 && (
            <div>
              <button className="btn quiet small" onClick={() => setShowShrank(showShrank === i ? null : i)} aria-expanded={showShrank === i}>
                {showShrank === i ? "Hide what got smaller" : `Show what got smaller (${c.shrank.length})`}
              </button>
              {showShrank === i && <div className="list">{c.shrank.map((g) => <ChangeRow key={g.path} c={g} expert={expert} />)}</div>}
            </div>
          )}
        </section>
      ))}
    </div>
  );
}
