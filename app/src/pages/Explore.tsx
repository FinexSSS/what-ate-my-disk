import { useEffect, useState } from "react";
import type { Shared } from "../App";
import { api, type BigFile, type FolderView } from "../api";
import { age, count, size, when } from "../format";
import { Icon, Working } from "../ui";
import { Duplicates } from "./Clean";

const KIND_TEXT: Record<string, string> = {
  private: "Private to Windows",
  link: "Shortcut to another folder (not counted)",
  cloud: "Online only (not on this PC)",
};

export default function Explore(p: Shared) {
  const drives = p.overview?.drives ?? [];
  const drive = p.drive ?? drives[0]?.letter;
  const isFolder = !!drive && !(drive.length === 2 && drive.endsWith(":"));
  const [folderReady, setFolderReady] = useState(0);
  const found = drives.find((x) => x.letter === drive);
  // A folder opened from File Explorer behaves like a small drive that was just looked through.
  const d = found ?? (isFolder && drive ? { letter: drive, scannedNow: !p.progress[drive] } : undefined);
  const [view, setView] = useState<FolderView | null>(null);
  const [id, setId] = useState<number | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  const expert = p.overview?.settings.expert ?? false;
  const [mode, setMode] = useState<"folders" | "files" | "dups">("folders");
  const [files, setFiles] = useState<BigFile[] | null>(null);
  useEffect(() => {
    setFiles(null);
    const under = view && view.id !== 0 ? view.path : undefined;
    if (mode === "files" && drive && d?.scannedNow) api.largestFiles(drive, under).then(setFiles).catch(() => setFiles([]));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mode, drive, d?.scannedNow, view?.path]);
  const driveLetter = drive && drive.length >= 2 && drive[1] === ":" ? drive.slice(0, 2).toUpperCase() : null;
  const here = view ? (view.id === 0 ? view.label : view.label || view.path) : "";

  useEffect(() => {
    // A new drive: forget the previous drive's folder at once, so no tool works on it.
    setId(undefined);
    setView(null);
    setMode("folders");
  }, [drive]);

  useEffect(() => {
    if (!drive || !d?.scannedNow) return;
    setError(null);
    api.folder(drive, id).then(setView).catch((e) => setError(String(e)));
  }, [drive, id, d?.scannedNow, folderReady]);

  useEffect(() => {
    if (isFolder && drive && !p.progress[drive]) setFolderReady((n) => n + 1);
  }, [isFolder, drive, p.progress]);

  const scanning = drive ? p.progress[drive] : undefined;

  // Exploring needs a fresh look; start it right away instead of asking for another click.
  useEffect(() => {
    if (d && !d.scannedNow && !scanning && !isFolder && drive) p.scan(drive);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [drive, d?.scannedNow]);

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>Explore</h1>
          <p>Every folder on the drive, biggest first. Click a folder to look inside.</p>
        </div>
        <div className="chips" role="group" aria-label="Drive">
          {drives.map((x) => (
            <button key={x.letter} className="chip" aria-pressed={x.letter === drive} onClick={() => p.setDrive(x.letter)}>{x.letter}</button>
          ))}
          {isFolder && <button className="chip" aria-pressed="true" title={drive}>{drive!.split("\\").filter(Boolean).pop()}</button>}
        </div>
      </div>

      {d && !d.scannedNow && (
        <section className="card empty">
          <Icon name="drive" size={36} />
          <h2>Look through {d.letter} first</h2>
          <p>Exploring needs a fresh look at every folder. It takes about a minute and nothing is changed.</p>
          {scanning ? (
            <div style={{ width: "100%", maxWidth: "30rem" }}><Working text={`${count(scanning.files, "file")} so far…`} /></div>
          ) : (
            <button className="btn primary" onClick={() => p.scan(d.letter)}>Look through {d.letter}</button>
          )}
        </section>
      )}

      {error && <p className="muted">{error}</p>}

      {d?.scannedNow && !view && !error && <Working text="Opening…" />}
      {isFolder && drive && p.progress[drive] && <Working text={`Looking through ${drive}… ${count(p.progress[drive].files, "file")} so far.`} />}

      {d?.scannedNow && view && (
        <div className="row spread wrap">
          <div className="chips" role="group" aria-label="Show">
            <button className="chip" aria-pressed={mode === "folders"} onClick={() => setMode("folders")}>Folders</button>
            <button className="chip" aria-pressed={mode === "files"} onClick={() => setMode("files")}>Largest files</button>
            <button className="chip" aria-pressed={mode === "dups"} onClick={() => setMode("dups")}>Duplicates</button>
          </div>
          {driveLetter && (
            <button className="btn primary" onClick={() => p.go("clean", driveLetter)}>
              <Icon name="sparkle" size={18} /> Make space on {driveLetter}
            </button>
          )}
        </div>
      )}

      {d?.scannedNow && mode === "files" && (
        <section className="card stack">
          <h2>Largest files {view && view.id !== 0 ? `in ${here}` : `on ${drive}`}</h2>
          <p className="muted small">Biggest first. Windows' own files (like the page file) are listed too, so read the name before deleting anything yourself.</p>
          {!files && <Working text="Opening…" />}
          <div className="list">
            {files?.map((f) => (
              <div className="list-row" key={f.path}>
                <div className="stack" style={{ gap: 0, minWidth: 0 }}>
                  <strong>{f.label}</strong>
                  <span className="meta">In {f.place}{age(f.modified) && ` · changed ${age(f.modified)}`}</span>
                  {expert && <span className="mono muted">{f.path}</span>}
                </div>
                <div className="row">
                  <span className="size-col">{size(f.size)}</span>
                  <button className="btn small quiet" onClick={() => api.openPath(f.path)} aria-label={`Show ${f.path} in File Explorer`}><Icon name="open" size={16} /></button>
                </div>
              </div>
            ))}
          </div>
        </section>
      )}

      {d?.scannedNow && view && mode === "dups" && (
        <Duplicates key={view.path} onDone={p.reload} folders={[view.path]} where={view.id === 0 ? view.path.replace(/\\$/, "") : here} />
      )}

      {d?.scannedNow && view && mode === "folders" && (
        <section className="card stack">
          <nav className="crumbs" aria-label="Folder path">
            {view.crumbs.map(([cid, name], i) => (
              <span key={cid} className="row" style={{ gap: "0.25rem" }}>
                {i > 0 && <span>›</span>}
                <button onClick={() => setId(cid)} aria-current={cid === view.id ? "page" : undefined}>{name}</button>
              </span>
            ))}
          </nav>
          <div className="row spread wrap">
            <div className="stack" style={{ gap: "0.15rem" }}>
              <h2>{view.label}</h2>
              {view.hint && <span className="muted">{view.hint}</span>}
              <span className="muted small">{size(view.size)} · {count(view.files, "file")} · looked at {when(view.scannedAt)}</span>
            </div>
            <div className="row">
              {view.crumbs.length > 1 && (
                <button className="btn small" onClick={() => setId(view.crumbs[view.crumbs.length - 2][0])}><Icon name="back" size={16} /> Up</button>
              )}
              <button className="btn small quiet" onClick={() => api.openPath(view.path)}>Show in File Explorer <Icon name="open" size={16} /></button>
            </div>
          </div>

          <div className="stack" style={{ gap: 0 }}>
            {view.children.map((c) => {
              const pct = view.size ? (c.size / view.size) * 100 : 0;
              const clickable = c.kind === "folder";
              const showName = c.label !== c.name;
              return (
                <button key={c.id} className="folder-row" disabled={!clickable} onClick={() => setId(c.id)} title={clickable ? `Open ${c.name}` : KIND_TEXT[c.kind]}>
                  <span className="stack" style={{ gap: 0, minWidth: 0 }}>
                    <span className="name">{c.label}</span>
                    <span className="sub">
                      {KIND_TEXT[c.kind] ?? (showName ? c.name : c.hint || count(c.files, "file"))}
                    </span>
                  </span>
                  <span className="bar-col">
                    <span className="bar thin" style={{ display: "flex" }}><span style={{ width: `${pct}%`, background: "var(--accent)" }} /></span>
                  </span>
                  <span className="size-col">{c.kind === "folder" || c.size > 0 ? size(c.size) : "—"}</span>
                </button>
              );
            })}
          </div>

          {view.topFiles.length > 0 && (
            <div className="stack" style={{ marginTop: "0.5rem" }}>
              <h3>Biggest files in this folder</h3>
              <div className="list">
                {view.topFiles.map((f) => (
                  <div className="list-row" key={f.name}>
                    <div className="stack" style={{ gap: 0 }}>
                      <strong>{f.name}</strong>
                      <span className="meta">{age(f.modified) && `changed ${age(f.modified)}`}</span>
                    </div>
                    <div className="row">
                      <span className="size-col">{size(f.alloc)}</span>
                      <button className="btn small quiet" onClick={() => api.openPath(`${view.path.replace(/\\$/, "")}\\${f.name}`)} aria-label={`Show ${f.name}`}><Icon name="open" size={16} /></button>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}
          <div className="muted small stack" style={{ gap: "0.2rem" }}>
            {view.ownFiles > 0 && <span>Files directly in this folder: {count(view.ownFiles, "file")}, {size(view.ownSize)}.</span>}
            {view.foldedCount > 0 && <span>{count(view.foldedCount, "small folder")} together: {size(view.foldedSize)}.</span>}
            {view.privateBelow > 0 && <span>{count(view.privateBelow, "folder")} inside are private to Windows and could not be measured.</span>}
            {expert && <span className="mono">{view.path}</span>}
          </div>
        </section>
      )}
    </div>
  );
}
