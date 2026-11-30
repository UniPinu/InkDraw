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
