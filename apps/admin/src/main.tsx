// Inkwild moderation console: the review queue, decisions and the audit log.
// Automated systems decide fast; people decide what's contested.

import { StrictMode, useCallback, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import "./styles.css";

const API: string = (import.meta.env.VITE_INK_API as string | undefined) ?? "http://localhost:8787";

interface Review {
  id: number;
  hash: string;
  reason: string;
  source: "guardian" | "report";
  verdict: string | null;
  categories: string[];
}

interface Drafts {
  pages: { id: number; manifest: Record<string, unknown> }[];
  chronicles: { id: number; period: string; source: string; facts: { id: string; text: string }[]; sentences: { text: string; facts: string[] }[] }[];
}

interface AuditEntry {
  id?: number;
  actor: string;
  action: string;
  target: string;
  detail: string;
  at?: string;
}

function useSession() {
  const read = (k: string) => {
    try {
      return sessionStorage.getItem(k) ?? "";
    } catch {
      return "";
    }
  };
  const [token, setToken] = useState(() => read("inkwild.admin.token"));
  const [actor, setActor] = useState(() => read("inkwild.admin.actor"));
  const save = (t: string, a: string) => {
    try {
      sessionStorage.setItem("inkwild.admin.token", t);
      sessionStorage.setItem("inkwild.admin.actor", a);
    } catch {
      /* session lasts until reload */
    }
    setToken(t);
    setActor(a);
  };
  return { token, actor, save };
}

function App() {
  const { token, actor, save } = useSession();
  const [tab, setTab] = useState<"queue" | "drafts" | "audit">("queue");
  const [drafts, setDrafts] = useState<Drafts | null>(null);
  const [queue, setQueue] = useState<Review[] | null>(null);
  const [audit, setAudit] = useState<AuditEntry[] | null>(null);
  const [error, setError] = useState("");

  const api = useCallback(
    async (path: string, init: RequestInit = {}) => {
      const r = await fetch(`${API}${path}`, {
        ...init,
        headers: { "content-type": "application/json", authorization: `Bearer ${token}`, "x-admin-actor": actor, ...(init.headers ?? {}) },
      });
      if (r.status === 401 || r.status === 403) {
        setError((await r.json().catch(() => ({ error: "unauthorized" }))).error);
        throw new Error("unauthorized");
      }
      return r;
    },
    [token, actor],
  );

  const load = useCallback(async () => {
    setError("");
    try {
      setQueue(await (await api("/v1/admin/reviews")).json());
      setAudit(await (await api("/v1/admin/audit")).json());
      const d = await api("/v1/admin/drafts");
      setDrafts(d.ok ? await d.json() : { pages: [], chronicles: [] });
    } catch {
      setQueue(null);
    }
  }, [api]);

  useEffect(() => {
    if (token) void load();
  }, [token, load]);

  if (!token || error) {
    return (
      <main className="signin">
        <h1>Inkwild moderation</h1>
        {error && <p className="error">{error}</p>}
        <form
          onSubmit={(e) => {
            e.preventDefault();
            const f = new FormData(e.currentTarget);
            setError("");
            save(String(f.get("token")), String(f.get("actor")));
          }}
        >
          <label>
            Your name (recorded in the audit log)
            <input name="actor" required defaultValue={actor} autoComplete="username" />
          </label>
          <label>
            Admin token
            <input name="token" type="password" required autoComplete="current-password" />
          </label>
          <button>Sign in</button>
        </form>
        <p className="muted">In production this console sits behind single sign-on with hardware keys.</p>
      </main>
    );
  }

  return (
    <main>
      <header>
        <h1>Inkwild moderation</h1>
        <nav>
          <button className={tab === "queue" ? "on" : ""} onClick={() => setTab("queue")}>
            Review queue {queue ? `(${queue.length})` : ""}
          </button>
          <button className={tab === "drafts" ? "on" : ""} onClick={() => setTab("drafts")}>
            Drafts {drafts ? `(${drafts.pages.length + drafts.chronicles.length})` : ""}
          </button>
          <button className={tab === "audit" ? "on" : ""} onClick={() => setTab("audit")}>
            Audit log
          </button>
          <button onClick={() => void load()}>Refresh</button>
          <button onClick={() => save("", actor)}>Sign out</button>
        </nav>
      </header>
      {tab === "drafts" ? (
        <section className="grid">
          {drafts && drafts.pages.length + drafts.chronicles.length === 0 && <p className="muted">No drafts. The Director and Chronicler write here; nothing publishes until you approve it.</p>}
          {drafts?.pages.map((p) => (
            <article className="card" key={`p${p.id}`}>
              <div className="meta">
                <span className="tag">Page manifest #{p.id}</span>
                <span className="tag">{String(p.manifest.source)}</span>
              </div>
              <p>
                <b>{String(p.manifest.theme)}</b>: {String(p.manifest.objective)}
              </p>
              <p className="muted">Wild: {(p.manifest.wild as { species: string }[]).map((w) => w.species).join(", ") || "none"}</p>
              <p className="muted">Vote: {(p.manifest.ruleOptions as { title: string; change: { key: string; change: string } }[]).map((o) => `${o.title} (${o.change.key} ${o.change.change})`).join(" · ")}</p>
              <Decide path={`/v1/admin/pages/${p.id}`} api={api} onDone={() => void load()} />
            </article>
          ))}
          {drafts?.chronicles.map((c) => (
            <article className="card" key={`c${c.id}`}>
              <div className="meta">
                <span className="tag">Chronicle {c.period}</span>
                <span className="tag">{c.source}</span>
              </div>
              {c.sentences.map((s, i) => (
                <p key={i}>
                  {s.text} <span className="muted">[{s.facts.join(", ")}]</span>
                </p>
              ))}
              <details>
                <summary className="muted">Facts</summary>
                {c.facts.map((f) => (
                  <p key={f.id} className="muted">
                    {f.id}: {f.text}
                  </p>
                ))}
              </details>
              <Decide path={`/v1/admin/chronicles/${c.id}`} api={api} onDone={() => void load()} />
            </article>
          ))}
        </section>
      ) : tab === "queue" ? (
        <section className="grid">
          {queue?.length === 0 && <p className="muted">Nothing waiting. The Guardian and players will send contested drawings here.</p>}
          {queue?.map((r) => (
            <ReviewCard key={r.id} r={r} api={api} onDone={() => void load()} />
          ))}
        </section>
      ) : (
        <table>
          <thead>
            <tr>
              <th>When</th>
              <th>Who</th>
              <th>Action</th>
              <th>Target</th>
              <th>Note</th>
            </tr>
          </thead>
          <tbody>
            {audit?.map((a, i) => (
              <tr key={a.id ?? i}>
                <td>{a.at ?? ""}</td>
                <td>{a.actor}</td>
                <td>{a.action}</td>
                <td>
                  <code>{a.target}</code>
                </td>
                <td>{a.detail}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </main>
  );
}

function Decide({ path, api, onDone }: { path: string; api: (p: string, i?: RequestInit) => Promise<Response>; onDone: () => void }) {
  const [busy, setBusy] = useState(false);
  const go = async (approve: boolean) => {
    setBusy(true);
    await api(path, { method: "POST", body: JSON.stringify({ approve }) }).catch(() => {});
    setBusy(false);
    onDone();
  };
  return (
    <div className="row">
      <button disabled={busy} className="danger" onClick={() => void go(false)}>
        Reject
      </button>
      <button disabled={busy} onClick={() => void go(true)}>
        Approve and publish
      </button>
    </div>
  );
}

function ReviewCard({ r, api, onDone }: { r: Review; api: (p: string, i?: RequestInit) => Promise<Response>; onDone: () => void }) {
  const [img, setImg] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let url = "";
    void api(`/v1/admin/drawings/${r.hash}`)
      .then((res) => res.blob())
      .then((b) => {
        url = URL.createObjectURL(b);
        setImg(url);
      })
      .catch(() => {});
    return () => URL.revokeObjectURL(url);
  }, [r.hash, api]);
  const decide = async (decision: "uphold" | "overturn") => {
    setBusy(true);
    await api(`/v1/admin/reviews/${r.id}`, { method: "POST", body: JSON.stringify({ decision, note }) }).catch(() => {});
    setBusy(false);
    onDone();
  };
  return (
    <article className="card">
      {img ? <img src={img} alt={`Drawing ${r.hash}`} /> : <div className="ph" />}
      <div className="meta">
        <span className={`tag ${r.source}`}>{r.source}</span>
        {r.verdict && <span className={`tag v-${r.verdict}`}>{r.verdict}</span>}
        {r.categories.map((c) => (
          <span key={c} className="tag">
            {c}
          </span>
        ))}
      </div>
      <p>{r.reason}</p>
      <input placeholder="Note for the audit log and statement of reasons" value={note} onChange={(e) => setNote(e.target.value)} />
      <div className="row">
        <button disabled={busy} className="danger" onClick={() => void decide("uphold")}>
          Keep blocked
        </button>
        <button disabled={busy} onClick={() => void decide("overturn")}>
          Allow
        </button>
      </div>
      <code className="muted">{r.hash}</code>
    </article>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
