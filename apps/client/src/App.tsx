import { useEffect, useRef, useState } from "react";
import nativeGolden from "./wasm/golden.json";
import { KIND_AS_READ, KIND_CODES, type GameEvent, type KindName, type Recipe } from "./core/protocol";
import { b64ToBuffer, currentPage, getBook, getStudio, keepCreature, placeOrder, releaseCreature, discover, giveTitanStroke, vote, ensureSession, enterDuel, fetchClip, getProfile, health, renameAccount, uploadClip, worldLexicon } from "./core/api";
import { Sim } from "./core/sim";
import { INKS, INK_BY_NAME } from "./core/strokes";
import { Game } from "./game/Game";
import { saveName, useUI } from "./store";
import { haptic, shareLink, unlock } from "./core/shell";
import { ROOM_URL } from "./net/room";

const MICRO = 1_000_000;
const fmtInk = (micro: number) => (micro / MICRO).toFixed(1);

function pageSeed(): number {
  const q = new URLSearchParams(location.search).get("page");
  const n = q ? parseInt(q, 36) : NaN;
  return Number.isFinite(n) ? n >>> 0 : (Math.random() * 2 ** 31) >>> 0;
}

function describe(r: Recipe): string[] {
  if (r.kind !== "creature") {
    return [{ rigid: "rigid object", rope: "rope: sags and swings", boulder: "solid lump" }[r.kind as Exclude<KindName, "creature">]];
  }
  const count: Record<string, number> = {};
  for (const m of r.marks) if (m.kind !== "body") count[m.kind] = (count[m.kind] ?? 0) + 1;
  const label: Record<string, [string, string]> = {
    leg: ["leg", "legs"],
    wing: ["wing", "wings"],
    eye: ["eye", "eyes"],
    tail: ["tail", "tails"],
    head: ["head", "heads"],
    spike: ["spike (bites)", "spikes (bite)"],
  };
  return Object.entries(count).map(([k, n]) => `${n} ${label[k][n === 1 ? 0 : 1]}`);
}

export default function App() {
  const host = useRef<HTMLDivElement>(null);
  const game = useRef<Game | null>(null);
  const sim = useRef<Sim | null>(null);
  const lastWire = useRef<ArrayBuffer | null>(null);
  const ui = useUI();

  useEffect(() => {
    const s = new Sim();
    sim.current = s;
    const st = useUI.getState;
    const overlayCode = new URLSearchParams(location.search).get("overlay");
    const g = new Game(host.current!, s, {
      onPending: (count, cost) => st().set({ pendingCount: count, pendingCost: cost }),
      onFirstStroke: () => !st().hasDrawn && st().set({ hasDrawn: true }),
      onReading: (reading, drying, source, needsChoice) =>
        st().set({
          reading,
          drying,
          readingSource: source ?? st().readingSource,
          needsChoice: !!needsChoice,
          override: drying && source === "on-device" ? null : st().override,
        }),
      onBlocked: () => st().toast("That drawing can't come alive here. It's been sent for review.", "warn"),
      onDryProgress: (p) => st().set({ dryProgress: p }),
      getOverride: () => {
        const o = st().override;
        return o ? KIND_CODES[o] : KIND_AS_READ;
      },
      onSpawned: (r, strokes) => {
        haptic();
        lastWire.current = r.recipe.kind === "creature" ? strokes : null;
        // The world Lexicon decides first discoveries when we're online.
        if (st().session && r.recipe.kind === "creature") {
          void discover(strokes).then((w) => {
            if (w?.recorded && w.first) {
              st().toast(`World first! You discovered ${w.species}`, "good");
              unlock("FIRST_DISCOVERY");
            }
            else if (w?.recorded && w.firstBy) st().toast(`${w.species}: first discovered by ${w.firstBy}`, "info");
          });
        }
        const first = st().discover({
          signature: r.recipe.signature,
          species: r.recipe.species,
          kind: r.recipe.kind,
          ink: r.recipe.ink,
          marks: describe(r.recipe).join(", "),
        });
        if (first && !st().session) st().toast(`First discovery: ${r.recipe.species}!`, "good");
        else st().toast(r.recipe.kind === "creature" ? `${r.recipe.species} came alive` : `${r.recipe.species} placed`, "info");
      },
      onSpawnFailed: (r) => {
        if (r.error === "not_enough_ink") st().toast(`Not enough ink: needs ${fmtInk(r.need ?? 0)}, you have ${fmtInk(r.have ?? 0)}`, "warn");
        else if (r.error === "over_canvas_cap") st().toast(`Too much ink in one drawing (cap ${fmtInk(r.cap ?? 0)})`, "warn");
        else st().toast(`Couldn't bring that to life (${r.error})`, "warn");
      },
      onStats: ({ tick, hash, fps, entities, ink }) => st().set({ stats: { tick, hash, fps, entities }, inkLeft: ink * MICRO }),
      onEvents: (evs) => evs.forEach((e) => eventToast(e)),
      onReady: (info) => st().set({ info, inkLeft: info.pageBudget }),
    }, !!overlayCode);
    game.current = g;
    s.onError = (m) => st().toast(`Simulation error: ${m}`, "warn");
    s.onDuelDone = (outcome) => {
      if (outcome.winner === 0) unlock("FIRST_DUEL_WIN");
      const d = st().duel;
      if (d) st().set({ duel: { ...d, phase: "done", outcome } });
    };
    let alive = true;
    void health().then(async (h) => {
      st().set({ api: h ? { online: true, reader: h.reader, model: h.model } : { online: false, reader: "on-device", model: null } });
      if (h && (await ensureSession(st().playerName))) {
        st().set({ session: true, profile: await getProfile() });
      }
    });
    g.init().then(() => {
      if (!alive) return;
      const seed = pageSeed();
      s.init(seed);
      g.setTool("draw");
      const q = new URLSearchParams(location.search);
      const room = q.get("room");
      const clipId = q.get("clip");
      if (overlayCode) {
        document.documentElement.classList.add("overlay");
        g.joinRoom(overlayCode, "", { onWelcome: () => {}, onPlayers: () => {}, onClosed: () => {} }, true);
      } else if (room) joinCrew(room);
      else if (clipId) void watchClip(clipId);
    });
    const vis = () => s.pause(document.hidden);
    document.addEventListener("visibilitychange", vis);
    return () => {
      alive = false;
      document.removeEventListener("visibilitychange", vis);
      g.destroy();
      s.dispose();
    };
  }, []);

  function eventToast(e: GameEvent & { name?: string }) {
    const t = useUI.getState().toast;
    const name = e.name ?? ("species" in e ? e.species : "Something");
    switch (e.type) {
      case "ignite":
        t(`${name} caught fire!`, "warn");
        break;
      case "extinguish":
        t(`${name}: fire out`, "info");
        break;
      case "burned":
        t(`${e.species} burned to ash`, "warn");
        break;
      case "faded":
        t(`${e.species} faded from the page`, "info");
        break;
    }
  }

  // Keyboard: Enter brings to life, Ctrl/Cmd+Z undoes, 1-5 pick inks, E/D tools.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.target as HTMLElement)?.tagName === "INPUT") return;
      const g = game.current;
      if (!g) return;
      if (e.key === "Enter") void g.bringToLife();
      else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") {
        e.preventDefault();
        g.undo();
      } else if (e.key === "Escape") g.clearDrawing();
      else if (/^[1-5]$/.test(e.key)) pickInk(Number(e.key) - 1);
      else if (e.key.toLowerCase() === "e") pickTool("erase");
      else if (e.key.toLowerCase() === "d") pickTool("draw");
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  function pickInk(i: number) {
    if (game.current) game.current.ink = i;
    useUI.getState().set({ ink: i });
    pickTool("draw");
  }
  function pickTool(t: "draw" | "erase") {
    game.current?.setTool(t);
    useUI.getState().set({ tool: t });
  }

  async function checkDeterminism() {
    if (!sim.current) return;
    ui.set({ golden: null });
    const r = await sim.current.golden(nativeGolden.ticks);
    ui.set({ golden: { ...r, ok: r.hash === nativeGolden.hash } });
  }

  function joinCrew(code: string) {
    const g = game.current;
    if (!g || !ROOM_URL) {
      useUI.getState().toast("Crew rooms aren't available here", "warn");
      return;
    }
    const st = useUI.getState;
    st().set({ crew: { code: code.toUpperCase(), me: -1, status: "connecting", players: [] }, showCrew: true, reading: null });
    g.joinRoom(code, st().playerName, {
      onWelcome: (w) => {
        history.replaceState(null, "", `?room=${w.room}`);
        st().set({ crew: { code: w.room, me: w.player, status: "in", players: st().crew?.players ?? [] } });
        st().toast(`Joined crew room ${w.room}`, "good");
        if (w.player !== 255) unlock("CREW_UP");
      },
      onPlayers: (players) => {
        const c = st().crew;
        if (c) st().set({ crew: { ...c, players } });
      },
      onClosed: (reason) => {
        const c = st().crew;
        if (c) st().set({ crew: { ...c, status: "closed", error: reason } });
      },
    });
  }

  async function watchClip(id: string) {
    const bytes = await fetchClip(id);
    if (!bytes) {
      useUI.getState().toast("That clip couldn't be loaded", "warn");
      return;
    }
    useUI.getState().set({ clip: { id }, reading: null });
    game.current?.playClip(bytes);
  }

  function stopWatching() {
    game.current?.endPlayback();
    history.replaceState(null, "", location.pathname);
    ui.set({ clip: null });
  }

  async function shareClip() {
    const g = game.current;
    if (!g) return;
    const id = await uploadClip(await g.clipBody(15));
    if (!id) {
      ui.toast("Clips need the Inkwild server (you're offline)", "warn");
      return;
    }
    const link = `${location.origin}${location.pathname}?clip=${id}`;
    const how = await shareLink("An Inkwild clip", link);
    ui.toast(how === "shared" ? "Clip shared" : "Clip link copied: the last 15 seconds", "good");
  }

  function startDuel() {
    ui.set({ duel: { phase: "drawing", endsAt: Date.now() + 60_000, info: null, outcome: null }, showCrew: false, showLexicon: false });
  }

  async function sendFighter() {
    const g = game.current;
    const st = useUI.getState;
    const d = st().duel;
    const wire = g?.pendingWire();
    if (!g || !d) return;
    if (!wire) {
      st().set({ duel: null });
      st().toast("No fighter drawn: the duel is off", "info");
      return;
    }
    st().set({ duel: { ...d, phase: "sending" } });
    const info = await enterDuel(st().playerName, wire);
    if (!info) {
      st().set({ duel: { ...d, phase: "drawing" } });
      st().toast("The arena is unreachable (offline?). Try again in a moment.", "warn");
      return;
    }
    g.clearDrawing();
    st().set({ duel: { phase: "fighting", endsAt: 0, info, outcome: null }, reading: null });
    g.playDuel(info.seed, [b64ToBuffer(info.you.strokes), b64ToBuffer(info.you.recipeBin)], [b64ToBuffer(info.opponent.strokes), b64ToBuffer(info.opponent.recipeBin)]);
  }

  function leaveDuel() {
    game.current?.endPlayback();
    ui.set({ duel: null });
  }

  function leaveCrew() {
    game.current?.leaveRoom();
    history.replaceState(null, "", location.pathname);
    ui.set({ crew: null });
  }

  function newPage() {
    const seed = (Math.random() * 2 ** 31) >>> 0;
    history.replaceState(null, "", `?page=${seed.toString(36)}`);
    ui.set({ reading: null });
    game.current?.newPage(seed);
  }

  const budget = ui.info?.pageBudget ?? 1;
  const cap = ui.info?.canvasCap ?? 1;
  const leftPct = Math.min(100, (ui.inkLeft / budget) * 100);
  const pendPct = Math.min(leftPct, (ui.pendingCost / budget) * 100);
  const overCap = ui.pendingCost > cap;
  const short = ui.pendingCost > ui.inkLeft;
  const r = ui.reading?.recipe;
  const kinds: KindName[] = ["creature", "rigid", "rope", "boulder"];

  const overlayCode = new URLSearchParams(location.search).get("overlay");
  if (overlayCode) {
    return (
      <div className="app">
        <div className="stage" ref={host} />
        <div className="overlay-invite">
          Draw with us: <b>{location.host}/?room={overlayCode.toUpperCase()}</b>
        </div>
      </div>
    );
  }

  return (
    <div className="app">
      <div className="stage" ref={host} />

      <header className="top">
        <div className="brand">
          <span className="logo">Inkwild</span>
          <span className="sub">Zero · page {ui.info ? ui.info.seed.toString(36) : "…"}</span>
        </div>
        <div className="meter" role="meter" aria-label="Ink left" aria-valuemin={0} aria-valuemax={budget / MICRO} aria-valuenow={ui.inkLeft / MICRO}>
          <div className="meter-bar">
            <div className="meter-fill" style={{ width: `${leftPct}%` }} />
            <div className={`meter-pend ${short || overCap ? "bad" : ""}`} style={{ left: `${leftPct - pendPct}%`, width: `${pendPct}%` }} />
            <div className="meter-cap" style={{ left: `${Math.min(100, (cap / budget) * 100)}%` }} title="Most ink one drawing can hold" />
          </div>
          <div className="meter-text">
            <b>{fmtInk(ui.inkLeft)}</b> ink
            {ui.pendingCount > 0 && (
              <span className={short || overCap ? "bad" : ""}>
                {" "}
                · drawing {fmtInk(ui.pendingCost)}
                {overCap ? " (over cap)" : ""}
              </span>
            )}
          </div>
        </div>
        <div className="top-actions">
          <button className="ghost" onClick={() => ui.set({ showLexicon: !ui.showLexicon, showCrew: false })} aria-expanded={ui.showLexicon}>
            Lexicon <span className="pill">{ui.lexicon.length}</span>
          </button>
          {ui.session && (
            <button
              className="ghost"
              onClick={async () => {
                if (ui.showStudio) return ui.set({ showStudio: false });
                const [st, mk] = await Promise.all([getStudio(), getBook(ui.marketInk)]);
                if ("error" in st) return ui.toast(`Studio: ${st.error}`, "warn");
                ui.set({ showStudio: true, showPage: false, showCrew: false, showLexicon: false, studio: st, market: "error" in mk ? null : mk });
                const got = Object.entries(st.collected.ink).filter(([, v]) => v >= 10_000);
                if (got.length) ui.toast(`While you were away: ${got.map(([k, v]) => `+${(v / 1e6).toFixed(2)} ${k}`).join(", ")}`, "good");
              }}
              aria-expanded={ui.showStudio}
            >
              Studio
            </button>
          )}
          {ui.session && (
            <button
              className="ghost"
              onClick={async () => ui.set({ showPage: !ui.showPage, showCrew: false, showLexicon: false, page: ui.showPage ? ui.page : await currentPage() })}
              aria-expanded={ui.showPage}
            >
              This week
            </button>
          )}
          <button className="ghost" onClick={() => ui.set({ showCrew: !ui.showCrew, showLexicon: false })} aria-expanded={ui.showCrew}>
            Crew {ui.crew?.status === "in" && <span className="pill">{ui.crew.players.filter((p) => p.connected).length}</span>}
          </button>
          {!ui.crew && !ui.duel && !ui.clip && (
            <>
              <button className="ghost" onClick={startDuel} title="Draw a fighter and send it to the arena">
                Duel
              </button>
              <button className="ghost" onClick={() => void shareClip()} title="Share the last 15 seconds as a link">
                Share clip
              </button>
              <button className="ghost" onClick={newPage}>
                New page
              </button>
            </>
          )}
        </div>
      </header>

      {!ui.hasDrawn && (
        <div className="intro" aria-live="polite">
          <h1>Draw something. It comes alive.</h1>
          <p>
            A closed shape for a body, lines down for <b>legs</b>, up for <b>wings</b>, a dot for an <b>eye</b>, a zigzag to <b>bite</b>.
            A single line is a <b>plank</b>; a curvy one is a <b>rope</b>. Then press <kbd>Bring to life</kbd>.
          </p>
        </div>
      )}

      {r && (
        <aside className={`card ${ui.drying ? "drying" : ""}`} aria-live="polite">
          <div className="card-head">
            <span className="ink-dot" style={{ background: INK_BY_NAME[r.ink].css }} />
            <div>
              <div className="species">{r.species}</div>
              <div className="muted">
                Read as {r.kind} · {r.confidence}% sure · {ui.readingSource === "on-device" ? "on-device guess" : ui.readingSource === "cache" ? "Reader (cached)" : "Reader"}
              </div>
            </div>
          </div>
          <ul className="chips">
            {describe(r).map((d) => (
              <li key={d}>{d}</li>
            ))}
            <li className="ink-chip">{INK_BY_NAME[r.ink].effect}</li>
          </ul>
          {ui.drying ? (
            <>
              <div className="dry">
                <div style={{ width: `${ui.dryProgress * 100}%` }} />
              </div>
              <div className="fix">
                <span className={ui.needsChoice ? "ask" : "muted"}>{ui.needsChoice ? "The Reader isn't sure. What is it?" : "Not right? It's a…"}</span>
                <div className="seg">
                  {kinds.map((k) => (
                    <button
                      key={k}
                      className={(ui.override ?? r.kind) === k ? "on" : ""}
                      onClick={() => ui.set({ override: k === r.kind ? null : k })}
                      disabled={(k === "creature" || k === "boulder") && !r.marks.some((m) => m.kind === "body")}
                    >
                      {k}
                    </button>
                  ))}
                </div>
              </div>
            </>
          ) : (
            <div className="row-actions">
              {ui.session && r.kind === "creature" && lastWire.current && (
                <button
                  className="ghost"
                  onClick={async () => {
                    const st = await keepCreature(lastWire.current!);
                    if ("error" in st) ui.toast(`Couldn't keep it: ${st.error}`, "warn");
                    else {
                      lastWire.current = null;
                      ui.set({ studio: st });
                      ui.toast(`${r.species} is in your Studio, making ${r.ink} ink`, "good");
                    }
                  }}
                >
                  Keep in Studio
                </button>
              )}
              <button className="link" onClick={() => ui.set({ reading: null })}>
                Dismiss
              </button>
            </div>
          )}
        </aside>
      )}

      {ui.showStudio && ui.studio && (
        <aside className="lexicon" aria-label="Studio">
          <div className="lex-head">
            <h2>Studio</h2>
            <button className="link" onClick={() => ui.set({ showStudio: false })}>
              Close
            </button>
          </div>
          <div className="wallet">
            {Object.entries(ui.studio.wallet).map(([ink, m]) => (
              <span key={ink} className="chip">
                <span className="ink-dot" style={{ background: INK_BY_NAME[ink as keyof typeof INK_BY_NAME].css }} /> {(m / 1e6).toFixed(2)}
              </span>
            ))}
          </div>
          <p className="muted">
            Kept creatures make {(ui.studio.ratePerHour / 1e6).toFixed(2)} of their ink an hour while you're away (up to {ui.studio.capHours} h). {ui.studio.kept.length}/
            {ui.studio.maxKept} kept.
          </p>
          <ul>
            {ui.studio.kept.map((k) => (
              <li key={k.id}>
                <span className="ink-dot" style={{ background: INK_BY_NAME[k.ink as keyof typeof INK_BY_NAME]?.css }} />
                <div className="species">{k.species}</div>
                <button
                  className="link"
                  onClick={async () => {
                    const st = await releaseCreature(k.id);
                    if (!("error" in st)) ui.set({ studio: st });
                  }}
                >
                  Release
                </button>
              </li>
            ))}
            {ui.studio.kept.length === 0 && <p className="muted">Bring a creature to life, then press "Keep in Studio".</p>}
          </ul>
          <h2>Market</h2>
          {ui.market && !ui.market.open ? (
            <p className="muted">
              The Market opens at total level {ui.market.opensAt}. You're at {ui.market.yourLevel}: win duels to level up your inks.
            </p>
          ) : ui.market ? (
            <MarketView />
          ) : (
            <p className="muted">The Market is unavailable.</p>
          )}
        </aside>
      )}

      {ui.showPage && (
        <aside className="lexicon" aria-label="This week">
          <div className="lex-head">
            <h2>This week</h2>
            <button className="link" onClick={() => ui.set({ showPage: false })}>
              Close
            </button>
          </div>
          {ui.page?.chronicle && (
            <div className="chronicle">
              {ui.page.chronicle.sentences.map((s, i) => (
                <p key={i}>{s.text}</p>
              ))}
            </div>
          )}
          {ui.page?.page ? (
            <>
              <p>
                <b>{ui.page.page.manifest.theme}</b>: {ui.page.page.manifest.objective}
              </p>
              <p className="muted">Vote on one rule change. It passes with 70% of the votes.</p>
              <ul className="votes">
                {ui.page.page.votes.options.map((o) => (
                  <li key={o.id}>
                    <button
                      className={ui.page?.page?.myBallot === o.id ? "ghost on" : "ghost"}
                      onClick={async () => {
                        if (await vote(ui.page!.page!.id, o.id)) ui.set({ page: await currentPage() });
                      }}
                    >
                      {o.title}
                    </button>
                    <span className="muted">
                      {Math.round(o.share * 100)}%{o.passes ? " · passing" : ""}
                    </span>
                  </li>
                ))}
              </ul>
            </>
          ) : (
            <p className="muted">No Page is open for voting yet.</p>
          )}
          <p className="muted">The Titan is drawn by everyone: one stroke each per day. Draw a stroke on the page, then give it.</p>
          <button
            className="ghost"
            disabled={ui.pendingCount === 0}
            onClick={async () => {
              const s = game.current?.takeLastStroke();
              if (s) ui.toast(await giveTitanStroke(s), "info");
            }}
          >
            Give my last stroke to the Titan
          </button>
        </aside>
      )}

      {ui.showCrew && (
        <aside className="lexicon crew" aria-label="Crew">
          <div className="lex-head">
            <h2>Crew</h2>
            <button className="link" onClick={() => ui.set({ showCrew: false })}>
              Close
            </button>
          </div>
          {!ui.crew ? (
            <>
              <p className="muted">Draw together: up to four players on one page. Everyone sees every drawing come alive.</p>
              <label className="field">
                <span>Your name</span>
                <input
                  value={ui.playerName}
                  maxLength={24}
                  onChange={(e) => {
                    ui.set({ playerName: e.target.value });
                    saveName(e.target.value);
                  }}
                  onBlur={async (e) => {
                    if (!ui.session) return;
                    const r = await renameAccount(e.target.value);
                    if (r.error) ui.toast(`Name not saved: ${r.error}`, "warn");
                    else ui.set({ profile: await getProfile() });
                  }}
                />
              </label>
              {ui.profile && (
                <p className="muted">
                  Duel rating {ui.profile.rating.rating} ({ui.profile.rating.games} duels) · {ui.profile.firstDiscoveries} world firsts
                  {Object.entries(ui.profile.xp).map(([ink, x]) => ` · ${ink} lv ${x.level}`)}
                </p>
              )}
              <button className="primary small" onClick={() => joinCrew("new")}>
                Start a crew room
              </button>
              <form
                className="join"
                onSubmit={(e) => {
                  e.preventDefault();
                  const code = (new FormData(e.currentTarget).get("code") as string).trim();
                  if (code) joinCrew(code);
                }}
              >
                <input name="code" placeholder="Room code" maxLength={8} aria-label="Room code" />
                <button className="ghost">Join</button>
              </form>
            </>
          ) : (
            <>
              <div className="muted">
                Room <b>{ui.crew.code}</b> ·{" "}
                {ui.crew.status === "connecting" ? "connecting…" : ui.crew.status === "in" ? "connected" : `disconnected (${ui.crew.error})`}
              </div>
              {ui.crew.status === "in" && (
                <div className="invite">
                  <input readOnly value={`${location.origin}${location.pathname}?room=${ui.crew.code}`} aria-label="Invite link" onFocus={(e) => e.target.select()} />
                  <button
                    className="ghost"
                    onClick={() => {
                      void navigator.clipboard?.writeText(`${location.origin}${location.pathname}?room=${ui.crew!.code}`);
                      ui.toast("Invite link copied", "good");
                    }}
                  >
                    Copy
                  </button>
                </div>
              )}
              <ul>
                {ui.crew.players.map((p) => (
                  <li key={p.id}>
                    <span className={`dot ${p.connected ? "on" : ""}`} aria-label={p.connected ? "connected" : "reconnecting"} />
                    <div className="species">
                      {p.name}
                      {p.id === ui.crew!.me ? " (you)" : ""}
                    </div>
                  </li>
                ))}
              </ul>
              {ui.crew.status === "closed" && (
                <button className="ghost" onClick={() => joinCrew(ui.crew!.code)}>
                  Reconnect
                </button>
              )}
              <button className="link" onClick={leaveCrew}>
                Leave room and draw alone
              </button>
            </>
          )}
        </aside>
      )}

      {ui.showLexicon && (
        <aside className="lexicon" aria-label="Lexicon">
          <div className="lex-head">
            <h2>Lexicon</h2>
            {ui.session && (
              <div className="seg tabs" role="tablist">
                <button role="tab" aria-selected={ui.lexTab === "mine"} className={ui.lexTab === "mine" ? "on" : ""} onClick={() => ui.set({ lexTab: "mine" })}>
                  Mine
                </button>
                <button
                  role="tab"
                  aria-selected={ui.lexTab === "world"}
                  className={ui.lexTab === "world" ? "on" : ""}
                  onClick={async () => ui.set({ lexTab: "world", world: await worldLexicon() })}
                >
                  World
                </button>
              </div>
            )}
            <button className="link" onClick={() => ui.set({ showLexicon: false })} aria-label="Close Lexicon">
              Close
            </button>
          </div>
          {ui.lexTab === "world" ? (
            <ul>
              {(ui.world ?? []).map((l) => (
                <li key={l.signature}>
                  <span className="ink-dot" style={{ background: INK_BY_NAME[l.ink as keyof typeof INK_BY_NAME]?.css ?? "#888" }} />
                  <div>
                    <div className="species">{l.species}</div>
                    <div className="muted">
                      {l.marks || l.kind} · first by {l.firstBy ?? "someone"} · seen {l.sightings}×
                    </div>
                  </div>
                </li>
              ))}
              {ui.world?.length === 0 && <p className="muted">Nobody has discovered anything yet. Be the first.</p>}
            </ul>
          ) : ui.lexicon.length === 0 ? (
            <p className="muted">Species you discover are recorded here. Draw a creature to make your first discovery.</p>
          ) : (
            <ul>
              {ui.lexicon.map((l) => (
                <li key={l.signature}>
                  <span className="ink-dot" style={{ background: INK_BY_NAME[l.ink].css }} />
                  <div>
                    <div className="species">{l.species}</div>
                    <div className="muted">
                      {l.kind}
                      {l.marks ? ` · ${l.marks}` : ""} · drawn {l.count}×
                    </div>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </aside>
      )}

      <nav className="toolbar" aria-label="Tools">
        <div className="palette" role="radiogroup" aria-label="Ink">
          {INKS.map((ink, i) => (
            <button
              key={ink.name}
              role="radio"
              aria-checked={ui.ink === i && ui.tool === "draw"}
              aria-label={`${ink.label} ink: ${ink.effect}`}
              title={`${ink.label} (${i + 1}) — ${ink.effect}`}
              className={`swatch sw-${ink.name} ${ui.ink === i && ui.tool === "draw" ? "on" : ""}`}
              onClick={() => pickInk(i)}
            />
          ))}
        </div>
        <div className="tools">
          <button className={ui.tool === "erase" ? "on" : ""} onClick={() => pickTool(ui.tool === "erase" ? "draw" : "erase")} title="Erase a drawing (E)">
            Erase
          </button>
          <button onClick={() => game.current?.undo()} disabled={ui.pendingCount === 0 || ui.drying} title="Undo stroke (Ctrl+Z)">
            Undo
          </button>
          <button onClick={() => game.current?.clearDrawing()} disabled={ui.pendingCount === 0 || ui.drying} title="Clear drawing (Esc)">
            Clear
          </button>
        </div>
        <button className="primary" onClick={() => void game.current?.bringToLife()} disabled={ui.pendingCount === 0 || ui.drying} title="Bring to life (Enter)">
          {ui.drying ? "Drying…" : "Bring to life"}
        </button>
      </nav>

      {ui.duel && <DuelPanel onSend={() => void sendFighter()} onLeave={leaveDuel} />}

      {ui.clip && (
        <div className="banner" role="status">
          <span>Watching a clip someone shared</span>
          <button className="primary small" onClick={stopWatching}>
            Draw your own
          </button>
        </div>
      )}

      <div className="rotate-hint">Turn your phone sideways for a bigger page</div>

      <div className="toasts" aria-live="polite">
        {ui.toasts.map((t) => (
          <div key={t.id} className={`toast ${t.tone}`}>
            {t.text}
          </div>
        ))}
      </div>

      <footer className="status">
        <span>tick {ui.stats.tick}</span>
        <span title="64-bit hash of the whole simulation state">state {ui.stats.hash.slice(0, 8)}</span>
        <span>{Math.round(ui.stats.fps)} fps</span>
        <span>
          core {ui.info?.coreVersion ?? "…"} ·{" "}
          {ui.api?.online ? (ui.api.reader === "vision" ? `Reader: ${ui.api.model}` : "Reader service: on-device") : "offline · on-device Reader"}
        </span>
        <button className="link" onClick={checkDeterminism} title={`Replays the golden session (${nativeGolden.ticks} ticks) in this browser and compares with the native build`}>
          {ui.golden
            ? ui.golden.ok
              ? `✓ matches native (${ui.golden.hash.slice(0, 8)}, ${Math.round(ui.golden.ms)} ms)`
              : `✗ differs from native: ${ui.golden.hash.slice(0, 8)} vs ${nativeGolden.hash.slice(0, 8)}`
            : "Check determinism"}
        </button>
      </footer>
    </div>
  );
}

function DuelPanel({ onSend, onLeave }: { onSend: () => void; onLeave: () => void }) {
  const d = useUI((s) => s.duel)!;
  const pending = useUI((s) => s.pendingCount);
  const [, force] = useState(0);
  useEffect(() => {
    if (d.phase !== "drawing") return;
    const t = setInterval(() => {
      force((x) => x + 1);
      if (Date.now() >= d.endsAt) onSend();
    }, 250);
    return () => clearInterval(t);
  }, [d.phase, d.endsAt, onSend]);
  const left = Math.max(0, Math.ceil((d.endsAt - Date.now()) / 1000));

  if (d.phase === "drawing" || d.phase === "sending") {
    return (
      <div className="banner duel" role="status">
        <span>
          <b>Duel:</b> draw your fighter · <span className="timer">{left}s</span>
        </span>
        <button className="primary small" onClick={onSend} disabled={pending === 0 || d.phase === "sending"}>
          {d.phase === "sending" ? "Entering arena…" : "Send to arena"}
        </button>
        <button className="link" onClick={onLeave}>
          Cancel
        </button>
      </div>
    );
  }
  const info = d.info!;
  if (d.phase === "fighting") {
    return (
      <div className="banner duel" role="status">
        <span>
          <b>{info.you.species}</b> ({info.you.name || "you"}) vs <b>{info.opponent.species}</b> ({info.opponent.name})
        </span>
      </div>
    );
  }
  const o = d.outcome!;
  const verdict = o.winner === null ? "A draw!" : o.winner === 0 ? "You win!" : "You lose";
  const verified = o.hash === info.result.hash;
  return (
    <aside className="card duel-result" aria-live="polite">
      <div className="species">{verdict}</div>
      <div className="muted">
        {info.you.species} {Math.round(o.hp[0] * 100)}% · {info.opponent.species} {Math.round(o.hp[1] * 100)}% · {(o.ticks / 60).toFixed(1)} s
      </div>
      {info.ladder && (
        <p className="muted">
          Rating {info.ladder.before} → <b>{info.ladder.after}</b> · +{info.ladder.xp.gained} {info.ladder.xp.ink} XP
        </p>
      )}
      <p className={verified ? "ok" : "bad"}>
        {verified ? "✓ Replayed here exactly as the server decided" : `✗ This replay differs from the server's (${o.hash.slice(0, 8)} vs ${info.result.hash.slice(0, 8)})`}
      </p>
      <div className="row">
        <button
          className="ghost"
          onClick={() => {
            void navigator.clipboard?.writeText(`${location.origin}${location.pathname}?clip=${info.clipId}`);
            useUI.getState().toast("Duel link copied", "good");
          }}
        >
          Share this duel
        </button>
        <button className="primary small" onClick={onLeave}>
          Back to my page
        </button>
      </div>
    </aside>
  );
}

function MarketView() {
  const ui = useUI();
  const m = ui.market!;
  const [price, setPrice] = useState("1");
  const [qty, setQty] = useState("0.1");
  const load = async (ink: string) => {
    const b = await getBook(ink);
    if (!("error" in b)) ui.set({ market: b, marketInk: ink });
  };
  const order = async (side: "buy" | "sell") => {
    const r = await placeOrder(m.ink, side, Number(price), Number(qty));
    if ("error" in r) ui.toast(r.error, "warn");
    else ui.toast(r.remaining === 0 ? "Filled" : `Order placed (${(r.remaining / 1e6).toFixed(3)} waiting)`, "good");
    await load(m.ink);
    const st = await getStudio();
    if (!("error" in st)) ui.set({ studio: st });
  };
  return (
    <div className="market">
      <div className="seg">
        {["red", "blue", "green", "white"].map((ink) => (
          <button key={ink} className={m.ink === ink ? "on" : ""} onClick={() => void load(ink)}>
            {ink}
          </button>
        ))}
      </div>
      <table>
        <thead>
          <tr>
            <th>Bids (graphite)</th>
            <th>Asks (graphite)</th>
          </tr>
        </thead>
        <tbody>
          {Array.from({ length: Math.max(m.book.buy.length, m.book.sell.length, 1) }, (_, i) => (
            <tr key={i}>
              <td>{m.book.buy[i] ? `${(m.book.buy[i].qty / 1e6).toFixed(3)} @ ${(m.book.buy[i].price / 1000).toFixed(3)}` : ""}</td>
              <td>{m.book.sell[i] ? `${(m.book.sell[i].qty / 1e6).toFixed(3)} @ ${(m.book.sell[i].price / 1000).toFixed(3)}` : ""}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <div className="order">
        <label>
          {m.ink}
          <input value={qty} onChange={(e) => setQty(e.target.value)} inputMode="decimal" aria-label={`Amount of ${m.ink} ink`} />
        </label>
        <label>
          at
          <input value={price} onChange={(e) => setPrice(e.target.value)} inputMode="decimal" aria-label="Graphite per ink" />
        </label>
        <button className="ghost" onClick={() => void order("buy")}>
          Buy
        </button>
        <button className="ghost" onClick={() => void order("sell")}>
          Sell
        </button>
      </div>
    </div>
  );
}
