import { useEffect, useMemo, useState } from "react";
import type { Shared } from "../App";
import { api, type AppView } from "../api";
import { size } from "../format";
import { Icon, Modal, Notice, Working } from "../ui";

function appSize(a: AppView) {
  return a.measured ?? a.reportedSize;
}

export default function Apps(p: Shared) {
  const [apps, setApps] = useState<AppView[] | null>(null);
  const [q, setQ] = useState("");
  const [ask, setAsk] = useState<AppView | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const load = () => api.apps().then(setApps);
  useEffect(() => {
    load();
  }, []);

  const extras = apps?.filter((a) => a.removableExtra) ?? [];
  const list = useMemo(
    () =>
      (apps ?? [])
        .filter((a) => !q || a.name.toLowerCase().includes(q.toLowerCase()) || a.publisher.toLowerCase().includes(q.toLowerCase()))
        .sort((a, b) => appSize(b) - appSize(a)),
    [apps, q],
  );
  const sys = p.overview?.drives.find((d) => d.isSystem);

  const remove = async () => {
    if (!ask) return;
    const a = ask;
    setAsk(null);
    try {
      await api.removeExtraApp(a.packageName);
      setMsg(`${a.name} was removed. You can get it back from the Microsoft Store.`);
      load();
    } catch (e) {
      setMsg(String(e));
    }
  };

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>Apps</h1>
          <p>What is installed on this PC and how much room each app takes.</p>
        </div>
        <button className="btn" onClick={() => api.openTool("ms-settings:appsfeatures")}>Open Windows' installed apps <Icon name="open" size={16} /></button>
      </div>

      {msg && <Notice kind="good" icon="check"><span>{msg}</span></Notice>}
      {!apps && <Working text="Reading the list of installed apps…" />}

      {extras.length > 0 && (
        <section className="card" aria-labelledby="extras">
          <h2 id="extras">Extras you may not need</h2>
          <p className="muted small" style={{ marginBottom: "0.4rem" }}>
            These came with Windows or with the PC. If you never use them, removing them tidies up your Start menu. They take little space.
          </p>
          <div className="list">
            {extras.map((a) => (
              <div className="list-row" key={a.id}>
                <div className="stack" style={{ gap: "0.1rem" }}>
                  <strong>{a.name}</strong>
                  <span className="meta">{a.removableExtra}</span>
                </div>
                {a.source === "store" ? (
                  <button className="btn small" onClick={() => setAsk(a)}>Remove</button>
                ) : (
                  <button className="btn small quiet" onClick={() => api.openTool("ms-settings:appsfeatures")}>Uninstall in Settings</button>
                )}
              </div>
            ))}
          </div>
        </section>
      )}

      {apps && (
        <section className="card stack">
          <div className="row spread wrap">
            <h2>All apps ({apps.length})</h2>
            <input type="search" placeholder="Search apps" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search apps" />
          </div>
          {sys && !sys.scannedNow && <span className="muted small">Sizes marked "about" are what the installer reported. Look through {sys.letter} on the Explore page for measured sizes.</span>}
          <div className="list">
            {list.map((a) => (
              <div className="list-row" key={a.id}>
                <div className="stack" style={{ gap: "0.05rem" }}>
                  <strong>{a.name}</strong>
                  <span className="meta">
                    {[a.publisher, a.version && `version ${a.version}`, a.source === "store" ? "Microsoft Store" : null].filter(Boolean).join(" · ")}
                  </span>
                </div>
                <span className="size-col">{a.measured != null ? size(a.measured) : a.reportedSize ? `about ${size(a.reportedSize)}` : "—"}</span>
              </div>
            ))}
          </div>
          <span className="muted small">To uninstall a program, use Windows' own Installed apps page. It runs the program's own uninstaller safely.</span>
        </section>
      )}

      {ask && (
        <Modal title={`Remove ${ask.name}?`} onClose={() => setAsk(null)}
          actions={<><button className="btn" onClick={() => setAsk(null)}>Keep it</button><button className="btn primary" onClick={remove}>Remove</button></>}>
          <p>{ask.name} is removed for your user account. You can reinstall it from the Microsoft Store any time.</p>
        </Modal>
      )}
    </div>
  );
}
