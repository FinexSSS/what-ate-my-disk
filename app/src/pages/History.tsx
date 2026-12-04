import { useEffect, useState } from "react";
import type { Shared } from "../App";
import { api, type CleanupRecord } from "../api";
import { count, size, when } from "../format";
import { Icon, Working } from "../ui";

const METHOD: Record<string, string> = {
  delete: "Removed caches (they rebuild themselves)",
  recycle: "Moved to the Recycle Bin",
  "empty-bin": "Emptied the Recycle Bin",
  "delete-project": "Removed project build folders",
  windows: "Cleaned with Windows' own tool",
  app: "Removed an app",
  auto: "Cleaned automatically (weekly safe clean)",
  "online-only": "Made online-only in OneDrive",
};

export default function History(_: Shared) {
  const [rows, setRows] = useState<CleanupRecord[] | null>(null);
  useEffect(() => {
    api.history().then(setRows);
  }, []);
  const total = rows?.reduce((a, r) => a + r.freed, 0) ?? 0;

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>History</h1>
          <p>Everything this app has cleaned, newest first.</p>
        </div>
        <button className="btn quiet" onClick={() => api.openTool("shell:RecycleBinFolder")}>Open Recycle Bin <Icon name="open" size={16} /></button>
      </div>
      {!rows && <Working text="Reading the log…" />}
      {rows && rows.length === 0 && (
        <section className="card empty">
          <Icon name="clock" size={36} />
          <h2>Nothing cleaned yet</h2>
          <p>When you clean something, it is listed here with how much space came back.</p>
        </section>
      )}
      {rows && rows.length > 0 && (
        <section className="card stack">
          <span className="muted">In total: <strong style={{ color: "var(--text)" }}>{size(total)}</strong> freed.</span>
          <div className="list">
            {rows.map((r) => (
              <div className="list-row" key={r.id}>
                <div className="stack" style={{ gap: "0.1rem" }}>
                  <strong>{r.label}</strong>
                  <span className="meta">
                    {when(r.at)} · {METHOD[r.method] ?? r.method}
                    {r.files > 0 && ` · ${count(r.files, "file")}`}
                  </span>
                  {r.detail && <span className="muted small">{r.detail}</span>}
                </div>
                <span className="size-col">{r.freed > 0 ? size(r.freed) : "—"}</span>
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
