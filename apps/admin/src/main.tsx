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
  const [tab, setTab] = useState<"queue" | "audit">("queue");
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
          <button className={tab === "audit" ? "on" : ""} onClick={() => setTab("audit")}>
            Audit log
          </button>
          <button onClick={() => void load()}>Refresh</button>
          <button onClick={() => save("", actor)}>Sign out</button>
        </nav>
      </header>
      {tab === "queue" ? (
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
