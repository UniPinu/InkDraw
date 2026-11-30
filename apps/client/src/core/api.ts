// HTTP client for ink-api. Everything here is optional: if the API is
// unreachable the game keeps working offline with the on-device Reader.

import type { Recipe } from "./protocol";

export const API_BASE: string = (import.meta.env.VITE_INK_API as string | undefined) ?? (import.meta.env.DEV ? "http://localhost:8787" : "");

export interface ApiHealth {
  ok: boolean;
  store: string;
  reader: "vision" | "on-device";
  model: string | null;
  readerVersion: number;
}

export interface ApiReading {
  source: "vision" | "cache" | "on-device";
  recipe: Recipe;
  recipeBin: string;
  needsChoice: boolean;
  blocked: false;
  guardian: { verdict: string; categories: string[] };
}

export type ApiReadResult = ApiReading | { blocked: true; guardian: { verdict: string; categories: string[] } };

async function withTimeout<T>(ms: number, f: (signal: AbortSignal) => Promise<T>): Promise<T | null> {
  if (!API_BASE) return null;
  const ctl = new AbortController();
  const t = setTimeout(() => ctl.abort(), ms);
  try {
    return await f(ctl.signal);
  } catch {
    return null;
  } finally {
    clearTimeout(t);
  }
}

export function health(): Promise<ApiHealth | null> {
  return withTimeout(2500, async (signal) => {
    const r = await fetch(`${API_BASE}/v1/health`, { signal });
    return r.ok ? ((await r.json()) as ApiHealth) : null;
  });
}

/** Ask the Reader service for the confirmed reading. Resolves null on any failure or timeout. */
export function readDrawing(strokes: ArrayBuffer, timeoutMs: number): Promise<ApiReadResult | null> {
  return withTimeout(timeoutMs, async (signal) => {
    const r = await fetch(`${API_BASE}/v1/read`, { method: "POST", body: strokes, headers: { "content-type": "application/octet-stream" }, signal });
    return r.ok ? ((await r.json()) as ApiReadResult) : null;
  });
}

export function b64ToBuffer(b64: string): ArrayBuffer {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out.buffer;
}

export function bufferToB64(buf: ArrayBuffer): string {
  const b = new Uint8Array(buf);
  let s = "";
  for (let i = 0; i < b.length; i += 0x8000) s += String.fromCharCode(...b.subarray(i, i + 0x8000));
  return btoa(s);
}

export interface DuelFighter {
  name: string;
  strokes: string;
  recipeBin: string;
  species: string;
}

export interface DuelResponse {
  id: string;
  seed: number;
  clipId: string;
  you: DuelFighter;
  opponent: DuelFighter;
  result: { winner: 0 | 1 | null; ticks: number; hash: string; hp: [number, number] };
  ladder: { before: number; after: number; rd: number; xp: { ink: string; gained: number }; opponentRated: boolean } | null;
}

/** Send a fighter to the arena; the server picks an opponent and decides the duel. */
export function enterDuel(name: string, strokes: ArrayBuffer): Promise<DuelResponse | null> {
  return withTimeout(15000, async (signal) => {
    const r = await authed(`/v1/duels`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ name, strokes: bufferToB64(strokes) }), signal });
    return r.ok ? ((await r.json()) as DuelResponse) : null;
  });
}

export function uploadClip(body: ArrayBuffer): Promise<string | null> {
  return withTimeout(10000, async (signal) => {
    const r = await fetch(`${API_BASE}/v1/clips`, { method: "POST", body, headers: { "content-type": "application/octet-stream" }, signal });
    return r.ok ? ((await r.json()) as { id: string }).id : null;
  });
}

export function fetchClip(id: string): Promise<ArrayBuffer | null> {
  return withTimeout(10000, async (signal) => {
    const r = await fetch(`${API_BASE}/v1/clips/${encodeURIComponent(id)}`, { signal });
    return r.ok ? await r.arrayBuffer() : null;
  });
}

// ---------------------------------------------------------------- session
// A guest account is created silently the first time the API is reachable.
// The refresh token lives in localStorage and rotates on every use; the
// short-lived access token lives only in memory.

const REFRESH_KEY = "inkwild.refresh";
let access: string | null = null;
let refreshing: Promise<boolean> | null = null;

function loadRefresh(): string | null {
  try {
    return localStorage.getItem(REFRESH_KEY);
  } catch {
    return null;
  }
}

function saveRefresh(t: string | null) {
  try {
    if (t) localStorage.setItem(REFRESH_KEY, t);
    else localStorage.removeItem(REFRESH_KEY);
  } catch {
    /* storage blocked: the session lasts until reload */
  }
}

export interface Account {
  id: number;
  name: string;
  kind: string;
}

async function refreshSession(): Promise<boolean> {
  const rt = loadRefresh();
  if (!rt) return false;
  const r = await fetch(`${API_BASE}/v1/auth/refresh`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ refreshToken: rt }) });
  if (!r.ok) {
    saveRefresh(null);
    return false;
  }
  const v = await r.json();
  access = v.accessToken;
  saveRefresh(v.refreshToken);
  return true;
}

/** Make sure there is a session: refresh the stored one, or create a guest. */
export async function ensureSession(name: string): Promise<boolean> {
  if (!API_BASE) return false;
  if (access) return true;
  refreshing ??= (async () => {
    try {
      if (await refreshSession()) return true;
      const r = await fetch(`${API_BASE}/v1/accounts/guest`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ name }) });
      if (!r.ok) return false;
      const v = await r.json();
      access = v.accessToken;
      saveRefresh(v.refreshToken);
      return true;
    } catch {
      return false;
    } finally {
      refreshing = null;
    }
  })();
  return refreshing;
}

/** fetch with the access token; on 401 refresh once and retry. */
async function authed(path: string, init: RequestInit = {}): Promise<Response> {
  const go = () => fetch(`${API_BASE}${path}`, { ...init, headers: { ...(init.headers ?? {}), ...(access ? { authorization: `Bearer ${access}` } : {}) } });
  let r = await go();
  if (r.status === 401 && loadRefresh()) {
    access = null;
    if (await refreshSession()) r = await go();
  }
  return r;
}

export interface Profile {
  id: number;
  name: string;
  rating: { rating: number; rd: number; games: number };
  xp: Record<string, { xp: number; level: number }>;
  firstDiscoveries: number;
}

export function getProfile(): Promise<Profile | null> {
  return withTimeout(5000, async (signal) => {
    const r = await authed("/v1/me", { signal });
    return r.ok ? ((await r.json()) as Profile) : null;
  });
}

/** Rename; resolves to the accepted name, or an error message. */
export async function renameAccount(name: string): Promise<{ name?: string; error?: string }> {
  const r = await withTimeout(5000, (signal) => authed("/v1/me", { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({ name }), signal }));
  if (!r) return { error: "offline" };
  const v = await r.json().catch(() => ({}));
  return r.ok ? { name: v.name } : { error: v.error ?? "rejected" };
}

export interface WorldSpecies {
  signature: string;
  species: string;
  kind: string;
  ink: string;
  marks: string;
  firstBy: string | null;
  sightings: number;
  discoveredAt: string;
  first?: boolean;
  recorded?: boolean;
}

/** Record a sighting in the world Lexicon. */
export function discover(strokes: ArrayBuffer): Promise<WorldSpecies | null> {
  return withTimeout(8000, async (signal) => {
    const r = await authed("/v1/lexicon/discover", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ strokes: bufferToB64(strokes) }), signal });
    return r.ok ? ((await r.json()) as WorldSpecies) : null;
  });
}

export function worldLexicon(): Promise<WorldSpecies[] | null> {
  return withTimeout(5000, async (signal) => {
    const r = await fetch(`${API_BASE}/v1/lexicon?limit=50`, { signal });
    return r.ok ? ((await r.json()) as WorldSpecies[]) : null;
  });
}

export interface CurrentPage {
  page: {
    id: number;
    manifest: { theme: string; objective: string; ruleOptions: { id: string; title: string }[]; wild: { species: string }[] };
    votes: { total: number; options: { id: string; title: string; votes: number; share: number; passes: boolean }[] };
    myBallot: string | null;
  } | null;
  chronicle: { period: string; sentences: { text: string }[] } | null;
}

export function currentPage(): Promise<CurrentPage | null> {
  return withTimeout(5000, async (signal) => {
    const r = await authed("/v1/pages/current", { signal });
    return r.ok ? ((await r.json()) as CurrentPage) : null;
  });
}

export function vote(page: number, option: string): Promise<boolean> {
  return withTimeout(5000, async (signal) => {
    const r = await authed(`/v1/pages/${page}/vote`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ option }), signal });
    return r.ok;
  }).then((x) => !!x);
}

export async function giveTitanStroke(stroke: ArrayBuffer): Promise<string> {
  const r = await withTimeout(5000, (signal) =>
    authed("/v1/titan/stroke", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ stroke: bufferToB64(stroke) }), signal }),
  );
  if (!r) return "offline";
  const v = await r.json().catch(() => ({}));
  return r.ok ? `Given! ${v.strokesThisWeek} strokes in this week's Titan so far.` : (v.error ?? "not accepted");
}

// ---------------------------------------------------------------- economy

export type Wallet = Record<"graphite" | "red" | "blue" | "green" | "white", number>;

export interface Studio {
  kept: { id: number; hash: string; species: string; ink: string }[];
  maxKept: number;
  ratePerHour: number;
  capHours: number;
  collected: { seconds: number; ink: Record<string, number> };
  wallet: Wallet;
}

export interface Book {
  ink: string;
  book: { buy: { price: number; qty: number }[]; sell: { price: number; qty: number }[] };
  trades: { price: number; qty: number; at: string }[];
  open: boolean;
  yourLevel: number;
  opensAt: number;
  wallet: Wallet;
}

async function jsonOrError<T>(r: Response | null): Promise<T | { error: string }> {
  if (!r) return { error: "offline" };
  const v = await r.json().catch(() => ({ error: "bad response" }));
  return r.ok ? (v as T) : { error: v.error ?? `HTTP ${r.status}` };
}

export async function getStudio() {
  return jsonOrError<Studio>(await withTimeout(5000, (signal) => authed("/v1/studio", { signal })));
}

export async function keepCreature(strokes: ArrayBuffer) {
  return jsonOrError<Studio>(
    await withTimeout(8000, (signal) => authed("/v1/studio/keep", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ strokes: bufferToB64(strokes) }), signal })),
  );
}

export async function releaseCreature(id: number) {
  return jsonOrError<Studio>(await withTimeout(5000, (signal) => authed(`/v1/studio/kept/${id}`, { method: "DELETE", signal })));
}

export async function getBook(ink: string) {
  return jsonOrError<Book>(await withTimeout(5000, (signal) => authed(`/v1/market/${ink}`, { signal })));
}

/** price: graphite per whole ink; qty: whole inks (to 0.001). */
export async function placeOrder(ink: string, side: "buy" | "sell", price: number, qty: number) {
  const body = { ink, side, price: Math.round(price * 1000), qty: Math.round(qty * 1000) * 1000 };
  return jsonOrError<{ order: number; remaining: number; fills: unknown[] }>(
    await withTimeout(5000, (signal) => authed("/v1/market/orders", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body), signal })),
  );
}
