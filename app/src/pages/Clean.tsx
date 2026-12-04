import { useEffect, useMemo, useState } from "react";
import type { Shared } from "../App";
import { api, on, type ActionResult, type CleanupPlan, type DupGroup, type PlanItem, type RunResult, type SystemAction, type SystemItem } from "../api";
import { age, count, size } from "../format";
import { Icon, Modal, Notice, Working } from "../ui";

const METHOD_TEXT: Record<string, string> = {
  delete: "Removed. Nothing you need is lost.",
  recycle: "Moved to the Recycle Bin. You can restore it from there.",
  "empty-bin": "Removed for good from the Recycle Bin.",
  "delete-project": "Removed for good. Rebuilt with npm install or cargo build.",
  "online-only": "Kept in OneDrive only. Opens again with a download.",
};

function itemSize(item: PlanItem, picked: Set<string> | undefined): number {
  if (item.entries.length === 0) return item.size;
  return item.entries.filter((e) => picked?.has(e.path)).reduce((a, e) => a + e.size, 0);
}

function PlanRow({
  item, checked, picked, open, onCheck, onPick, onOpen, expert, onRecheck,
}: {
  item: PlanItem;
  checked: boolean;
  picked: Set<string> | undefined;
  open: boolean;
  onCheck: (v: boolean) => void;
  onPick: (path: string, v: boolean) => void;
  onOpen: () => void;
  expert: boolean;
  onRecheck: () => void;
}) {
  const blocked = item.needsClose.length > 0;
  const shown = itemSize(item, picked);
  const id = `item-${item.id}`;
  return (
    <div className="item">
      <div className="item-head">
        <input type="checkbox" id={id} checked={checked && !blocked} disabled={blocked} onChange={(e) => onCheck(e.target.checked)} />
        <label htmlFor={id} className="stack" style={{ gap: "0.1rem", cursor: blocked ? "default" : "pointer" }}>
          <strong>{item.title}</strong>
          <span className="muted small">{item.category} · {item.method === "recycle" ? "goes to the Recycle Bin" : item.method === "delete" ? (item.group === "safe" ? "safe to remove" : "comes back when needed") : item.method === "empty-bin" ? "cannot be undone" : item.method === "online-only" ? "stays in OneDrive" : "can be rebuilt"}</span>
        </label>
        <span className="size-col">{item.entries.length && shown > 0 ? size(shown) : item.entries.length ? `up to ${size(item.size)}` : size(item.size)}</span>
        <button className="btn small quiet" onClick={onOpen} aria-expanded={open} aria-controls={`${id}-body`} aria-label={`Details about ${item.title}`}>
          <span style={{ display: "inline-flex", transform: open ? "rotate(90deg)" : "none", transition: "transform .15s" }}><Icon name="chevron" size={18} /></span>
        </button>
      </div>
      {blocked && (
        <div className="item-body">
          <Notice kind="warn">
            <span>Close {item.needsClose.join(" and ")} first. Its cache cannot be cleaned while it is open.</span>
            <div><button className="btn small" onClick={onRecheck}>I closed it, check again</button></div>
          </Notice>
        </div>
      )}
      {open && (
        <div className="item-body" id={`${id}-body`}>
          <dl className="qa">
            <dt>What is it?</dt>
            <dd>{item.description}</dd>
            <dt>What happens?</dt>
            <dd>{item.impact}</dd>
            <dt>How to get it back</dt>
            <dd>{item.restore}</dd>
          </dl>
          {item.entries.length > 0 && (
            <div className="stack" style={{ gap: 0 }}>
              {item.entries.map((e) => (
                <div className="entry" key={e.path}>
                  <input type="checkbox" checked={picked?.has(e.path) ?? false} onChange={(ev) => onPick(e.path, ev.target.checked)} aria-label={`Include ${e.path}`} />
                  <span className="mono" title={e.path}>{e.path}</span>
                  <span className="muted small">{e.modified ? `changed ${age(e.modified)}` : ""}</span>
                  <span className="row" style={{ gap: "0.25rem" }}>
                    <span className="size-col">{size(e.size)}</span>
                    <button className="btn small quiet" onClick={() => api.openPath(e.path)} aria-label={`Show ${e.path} in File Explorer`}><Icon name="open" size={16} /></button>
                  </span>
                </div>
              ))}
            </div>
          )}
          {item.files > 0 && item.entries.length === 0 && <span className="muted small">{count(item.files, "file")}</span>}
          {expert && item.references.length > 0 && (
            <span className="small">Sources: {item.references.map((r, i) => <span key={r}>{i > 0 && ", "}<span className="mono">{r}</span></span>)}</span>
          )}
        </div>
      )}
    </div>
  );
}

function SystemCard({ item, onAction, onTool }: { item: SystemItem; onAction: (a: SystemAction) => void; onTool: (t: string) => void }) {
  return (
    <div className="item">
      <div className="row spread wrap" style={{ alignItems: "flex-start" }}>
        <div className="stack" style={{ gap: "0.25rem", flex: "1 1 20rem" }}>
          <div className="row wrap">
            <strong>{item.title}</strong>
            {item.level === "never" && <span className="tag">Leave this alone</span>}
            {item.level === "info" && <span className="tag">Windows manages this</span>}
          </div>
          <span>{item.what}</span>
          {item.warning && <Notice kind="warn"><span>{item.warning}</span></Notice>}
          {item.safety && <span className="small"><span className="muted">Is it safe? </span>{item.safety}</span>}
          {item.restore && <span className="small"><span className="muted">Getting it back: </span>{item.restore}</span>}
          {item.sizeNote && <span className="muted small">{item.sizeNote}</span>}
          {(item.actions.length > 0 || item.settings) && (
            <div className="row wrap" style={{ marginTop: "0.3rem" }}>
              {item.actions.map((a) => (
                <button key={a.verb} className="btn small" onClick={() => onAction(a)}><Icon name="shield" size={16} /> {a.label}</button>
              ))}
              {item.settings && <button className="btn small quiet" onClick={() => onTool(item.settings![1])}>{item.settings[0]} <Icon name="open" size={16} /></button>}
            </div>
          )}
        </div>
        <span className="size-col mid-number" style={{ fontSize: "1.15rem" }}>{item.size != null ? size(item.size) : "—"}</span>
      </div>
    </div>
  );
}

export function Duplicates({ onDone, folders, where }: { onDone: () => void; folders?: string[]; where?: string }) {
  const [groups, setGroups] = useState<DupGroup[] | null>(null);
  const [running, setRunning] = useState(false);
  const [prog, setProg] = useState({ files: 0, hashed: 0 });
  const [remove, setRemove] = useState<Set<string>>(new Set());
  const [confirm, setConfirm] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [limit, setLimit] = useState(30);

  useEffect(() => on<{ files: number; hashed: number }>("dup-progress", setProg), []);

  const find = async () => {
    setRunning(true);
    setMessage(null);
    const g = await api.findDuplicates(folders);
    setGroups(g);
    setRemove(new Set(g.flatMap((x) => x.files.filter((f) => f.suggested).map((f) => f.path))));
    setRunning(false);
  };
  const total = groups?.reduce((a, g) => a + g.files.filter((f) => remove.has(f.path)).length * g.alloc, 0) ?? 0;
  const toggle = (g: DupGroup, path: string, v: boolean) => {
    const next = new Set(remove);
    if (v) {
      const others = g.files.filter((f) => f.path !== path && !next.has(f.path));
      if (others.length === 0) return; // at least one copy stays
      next.add(path);
    } else next.delete(path);
    setRemove(next);
  };
  const run = async () => {
    setConfirm(false);
    try {
      const out = await api.removeDuplicates([...remove]);
      setMessage(`Moved ${count(out.files, "copy", "copies")} (${size(out.freed)}) to the Recycle Bin.`);
      setGroups(null);
      onDone();
    } catch (e) {
      setMessage(String(e));
    }
  };

  return (
    <section className="card stack" aria-labelledby="dups">
      <div className="row spread wrap">
        <div className="stack" style={{ gap: "0.2rem" }}>
          <h2 id="dups">Duplicate files{where ? ` on ${where}` : ""}</h2>
          <span className="muted">
            {folders
              ? "Exact copies of photos, videos, music, documents and archives. Windows, program, game, app-data and code-project folders are left out, because copies there are needed."
              : "Exact copies in Desktop, Documents, Downloads, Pictures, Videos and Music. Cloud folders are skipped."}
          </span>
        </div>
        {!running && <button className="btn" onClick={find}>{groups ? "Look again" : "Find duplicates"}</button>}
      </div>
      {running && (
        <div className="stack">
          <Working text={`Comparing files… ${count(prog.files, "file")} looked at, ${count(prog.hashed, "possible copy", "possible copies")} compared.`} />
          <div><button className="btn small quiet" onClick={() => api.cancelDuplicates()}>Stop</button></div>
        </div>
      )}
      {message && <Notice kind="good" icon="check"><span>{message}</span></Notice>}
      {groups && groups.length === 0 && <p className="muted">No duplicate files found.</p>}
      {groups && groups.length > 0 && (
        <>
          <p>Ticked copies go to the Recycle Bin. One copy of each file always stays.</p>
          {groups.slice(0, limit).map((g, i) => (
            <div key={i} className="card flat stack" style={{ padding: "0.8rem 1rem" }}>
              <span className="muted small">{count(g.files.length, "copy", "copies")} · {size(g.size)} each</span>
              {g.files.map((f) => (
                <div className="entry" key={f.path}>
                  <input type="checkbox" checked={remove.has(f.path)} onChange={(e) => toggle(g, f.path, e.target.checked)} aria-label={`Remove ${f.path}`} />
                  <span className="mono">{f.path}</span>
                  <span className="muted small">{remove.has(f.path) ? "remove" : "keep"}</span>
                  <button className="btn small quiet" onClick={() => api.openPath(f.path)} aria-label={`Show ${f.path}`}><Icon name="open" size={16} /></button>
                </div>
              ))}
            </div>
          ))}
          {groups.length > limit && <button className="btn quiet" onClick={() => setLimit(limit + 30)}>Show more</button>}
          <div><button className="btn primary" disabled={remove.size === 0} onClick={() => setConfirm(true)}>Move {count(remove.size, "copy", "copies")} to the Recycle Bin ({size(total)})</button></div>
        </>
      )}
      {confirm && (
        <Modal title="Move these copies to the Recycle Bin?" onClose={() => setConfirm(false)}
          actions={<><button className="btn" onClick={() => setConfirm(false)}>Go back</button><button className="btn primary" onClick={run}>Move to Recycle Bin</button></>}>
          <p>{count(remove.size, "copy", "copies")}, {size(total)}. One copy of each file stays where it is. You can restore them from the Recycle Bin.</p>
        </Modal>
      )}
    </section>
  );
}

export default function Clean(p: Shared) {
  const [plan, setPlan] = useState<CleanupPlan | null>(null);
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [picked, setPicked] = useState<Record<string, Set<string>>>({});
  const [open, setOpen] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [running, setRunning] = useState<string | null>(null);
  const [results, setResults] = useState<RunResult[] | null>(null);
  const [sysAsk, setSysAsk] = useState<{ item: SystemItem; action: SystemAction } | null>(null);
  const [sysResult, setSysResult] = useState<ActionResult | null>(null);
  const expert = p.overview?.settings.expert ?? false;
  const sys = p.overview?.drives.find((d) => d.isSystem);

  const load = () => {
    setPlan(null);
    api.cleanupPlan().then((pl) => {
      setPlan(pl);
      p.setSafeTotal(pl.items.filter((i) => i.group === "safe" && i.selected && i.needsClose.length === 0).reduce((a, i) => a + i.size, 0));
      setChecked(Object.fromEntries(pl.items.map((i) => [i.id, i.selected])));
      setPicked(Object.fromEntries(pl.items.map((i) => [i.id, new Set(i.entries.filter((e) => e.selected).map((e) => e.path))])));
    });
  };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(load, []);
  useEffect(() => on<[number, number, string]>("cleanup-progress", ([i, n, t]) => setRunning(`Working on ${i + 1} of ${n}: ${t}`)), []);

  const scope = p.cleanScope;
  const inScope = (i: PlanItem) => !scope || i.drives.includes(scope);
  const visible = (plan?.items ?? []).filter(inScope);
  const chosen = useMemo(
    () =>
      (plan?.items ?? []).filter(
        (i) => (!scope || i.drives.includes(scope)) && checked[i.id] && i.needsClose.length === 0 && (i.entries.length === 0 || (picked[i.id]?.size ?? 0) > 0),
      ),
    [plan, checked, picked, scope],
  );
  const chosenSize = chosen.reduce((a, i) => a + itemSize(i, picked[i.id]), 0);
  const safe = visible.filter((i) => i.group === "safe");
  const check = visible.filter((i) => i.group === "check");
  const showWindows = !scope || scope === sys?.letter;
  const drivesWithItems = [...new Set((plan?.items ?? []).flatMap((i) => i.drives))].sort();
  const safeSize = chosen.filter((i) => i.group === "safe").reduce((a, i) => a + i.size, 0);

  const run = async () => {
    setConfirm(false);
    setRunning("Starting…");
    const res = await api.runCleanup(chosen.map((i) => ({ id: i.id, paths: i.entries.length ? [...(picked[i.id] ?? [])] : [] })));
    setRunning(null);
    setResults(res);
    p.reload();
  };

  const runSystem = async () => {
    if (!sysAsk) return;
    const { item, action } = sysAsk;
    setSysAsk(null);
    setRunning(`${action.label}… Windows will ask for your permission. This can take several minutes.`);
    const r = await api.systemAction(action.verb, item.title);
    setRunning(null);
    setSysResult(r);
    p.reload();
    load();
  };

  const freed = results?.reduce((a, r) => a + r.outcome.freed, 0) ?? 0;
  const recycled = results?.filter((r) => r.method === "recycle").reduce((a, r) => a + r.outcome.freed, 0) ?? 0;

  const row = (i: PlanItem) => (
    <PlanRow
      key={i.id}
      item={i}
      checked={!!checked[i.id]}
      picked={picked[i.id]}
      open={open === i.id}
      expert={expert}
      onOpen={() => setOpen(open === i.id ? null : i.id)}
      onCheck={(v) => {
        setChecked({ ...checked, [i.id]: v });
        if (v && i.entries.length && !(picked[i.id]?.size)) setOpen(i.id);
      }}
      onPick={(path, v) => {
        const s = new Set(picked[i.id]);
        if (v) s.add(path);
        else s.delete(path);
        setPicked({ ...picked, [i.id]: s });
        setChecked({ ...checked, [i.id]: s.size > 0 });
      }}
      onRecheck={load}
    />
  );

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>Make space safely</h1>
          <p>Only things that fit this PC are listed. Nothing is removed until you choose it and confirm.</p>
        </div>
        <button className="btn quiet" onClick={load}>Look again</button>
      </div>

      {plan && drivesWithItems.length > 0 && (
        <div className="chips" role="group" aria-label="Which drive">
          <button className="chip" aria-pressed={!scope} onClick={() => p.setCleanScope(null)}>All drives</button>
          {[...new Set([...drivesWithItems, ...(p.overview?.drives.filter((d) => d.kind === "fixed").map((d) => d.letter) ?? [])])].sort().map((d) => (
            <button key={d} className="chip" aria-pressed={scope === d} onClick={() => p.setCleanScope(d)}>{d}</button>
          ))}
        </div>
      )}

      {!plan && <section className="card"><Working text="Looking at what this PC has that can go… this takes about 10 seconds." /></section>}

      {plan && (
        <section className="card accent row spread wrap sticky-summary">
          <div className="stack" style={{ gap: "0.2rem" }}>
            <span className="label-caps">Ready to clean</span>
            <span className="big-number">{size(chosenSize)}</span>
            <span className="small">{chosen.length === 0 ? "Nothing chosen yet." : `${count(chosen.length, "item")} chosen. About ${size(safeSize)} of it is safe caches that rebuild themselves.`}</span>
          </div>
          <button className="btn primary large" disabled={chosen.length === 0 || !!running} onClick={() => setConfirm(true)}>
            Clean what I chose
          </button>
        </section>
      )}

      {running && <section className="card"><Working text={running} /></section>}

      {plan && !plan.systemScanned && sys && (!scope || scope === sys.letter) && (
        <Notice icon="info">
          <span>Check {sys.letter} as well to also find big old files and project build folders.</span>
          <div><button className="btn small" onClick={() => p.scan(sys.letter)} disabled={!!p.progress[sys.letter]}>Check {sys.letter}</button></div>
        </Notice>
      )}

      {plan && (
        <section className="card" aria-labelledby="safe-h">
          <div className="row spread" style={{ marginBottom: "0.25rem" }}>
            <h2 id="safe-h">Safe to clean</h2>
            <span className="tag good"><Icon name="check" size={14} /> Safe</span>
          </div>
          <p className="muted small" style={{ marginBottom: "0.4rem" }}>Caches and temporary files that apps and Windows make again when they need them. Your files, passwords and settings are not touched.</p>
          {safe.length ? safe.map(row) : <p className="muted">{scope ? `Nothing on ${scope} right now. App caches usually live on the Windows drive.` : "Nothing here right now."}</p>}
        </section>
      )}

      {plan && check.length > 0 && (
        <section className="card" aria-labelledby="check-h">
          <div className="row spread" style={{ marginBottom: "0.25rem" }}>
            <h2 id="check-h">Look before you clean</h2>
            <span className="tag warn">Your choice</span>
          </div>
          <p className="muted small" style={{ marginBottom: "0.4rem" }}>These may matter to you, so nothing here is ticked. Open each one to see exactly what it is.</p>
          {check.map(row)}
        </section>
      )}

      {plan && showWindows && (
        <section className="card" aria-labelledby="win-h">
          <div className="row spread" style={{ marginBottom: "0.25rem" }}>
            <h2 id="win-h">Space Windows keeps out of sight</h2>
            <span className="tag"><Icon name="windows" size={14} /> Windows' own tools</span>
          </div>
          <p className="muted small" style={{ marginBottom: "0.4rem" }}>
            These are cleaned only with Microsoft's own tools (Disk Cleanup, DISM, powercfg). Windows asks for your permission each time, and a restore point is made first when possible.
          </p>
          {plan.system.map((s) => (
            <SystemCard key={s.id} item={s} onAction={(a) => setSysAsk({ item: s, action: a })} onTool={(t) => api.openTool(t)} />
          ))}
        </section>
      )}

      <Duplicates key={scope ?? "all"} onDone={p.reload} folders={scope ? [scope] : undefined} where={scope ?? undefined} />

      {confirm && (
        <Modal title={`Clean ${size(chosenSize)}?`} onClose={() => setConfirm(false)}
          actions={<><button className="btn" onClick={() => setConfirm(false)}>Go back</button><button className="btn primary" onClick={run}>Clean now</button></>}>
          <div className="list">
            {chosen.map((i) => (
              <div className="list-row" key={i.id}>
                <div className="stack" style={{ gap: "0.1rem" }}>
                  <strong>{i.title}</strong>
                  <span className="muted small">{METHOD_TEXT[i.method]}</span>
                </div>
                <span className="size-col">{size(itemSize(i, picked[i.id]))}</span>
              </div>
            ))}
          </div>
          {chosen.some((i) => i.method === "empty-bin" || i.method === "delete-project") && (
            <Notice kind="warn"><span>Some of these cannot be undone. Everything else either rebuilds itself or can be restored from the Recycle Bin.</span></Notice>
          )}
        </Modal>
      )}

      {results && (
        <Modal title={freed > 0 ? `Done: ${size(freed)} cleaned` : "Done"} onClose={() => { setResults(null); load(); }}
          actions={<button className="btn primary" onClick={() => { setResults(null); load(); }}>OK</button>}>
          {recycled > 0 && (
            <Notice icon="info">
              <span>{size(recycled)} went to the Recycle Bin. That space comes back when the Recycle Bin is emptied; until then you can restore anything.</span>
              <div><button className="btn small" onClick={() => api.openTool("shell:RecycleBinFolder")}>Open Recycle Bin</button></div>
            </Notice>
          )}
          <div className="list">
            {results.map((r) => (
              <div className="list-row" key={r.id}>
                <div className="stack" style={{ gap: "0.1rem" }}>
                  <strong>{r.title}</strong>
                  {r.outcome.stopped && <span className="small" style={{ color: "var(--warn)" }}>{r.outcome.stopped}</span>}
                  {r.outcome.skipped > 0 && <span className="muted small">{count(r.outcome.skipped, "file")} in use or protected were left alone.</span>}
                </div>
                <span className="size-col">{size(r.outcome.freed)}</span>
              </div>
            ))}
          </div>
        </Modal>
      )}

      {sysAsk && (
        <Modal title={`${sysAsk.action.label}?`} onClose={() => setSysAsk(null)}
          actions={<><button className="btn" onClick={() => setSysAsk(null)}>Go back</button><button className="btn primary" onClick={runSystem}>Continue</button></>}>
          <p><strong>{sysAsk.item.title}.</strong> {sysAsk.action.consequence}</p>
          <Notice icon="shield">
            <span>Windows will ask for your permission. The app then runs Microsoft's own tool and nothing else. A restore point is made first when System Protection is on.</span>
          </Notice>
        </Modal>
      )}

      {sysResult && (
        <Modal title={sysResult.ok ? "Done" : "Nothing changed"} onClose={() => setSysResult(null)}
          actions={<button className="btn primary" onClick={() => setSysResult(null)}>OK</button>}>
          <p>{sysResult.message}</p>
          {sysResult.ok && sysResult.freed > 64 * 1024 ** 2 && <p><strong>{size(sysResult.freed)}</strong> of space came back.</p>}
        </Modal>
      )}
    </div>
  );
}
