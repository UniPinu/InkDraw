// Connection to an ink-room. Everything in the room is server-authoritative:
// the client renders snapshots about 100 ms behind, interpolating between the
// two that bracket the render time.

import { decodeServer, encodeErase, encodeHello, encodePing, encodePlace, hex, type ServerMsg } from "./proto";

export const ROOM_URL: string = (import.meta.env.VITE_INK_ROOM as string | undefined) ?? (import.meta.env.DEV ? "ws://localhost:8788/ws" : "");
const INTERP_MS = 100;

export interface RoomFrame {
  snap: Float32Array;
  heat: Uint8Array;
  wet: Uint8Array;
  hash: string;
}

type Spawn = Extract<ServerMsg, { t: "spawn" }>;
type Welcome = Extract<ServerMsg, { t: "welcome" }>;
type Players = Extract<ServerMsg, { t: "players" }>["players"];

export interface RoomHandlers {
  onWelcome(w: Welcome): void;
  onSpawn(s: Spawn): void;
  onPlayers(p: Players): void;
  onInk(micro: number): void;
  onEvents(json: string): void;
  onClosed(reason: string): void;
}

function tokenKey(room: string) {
  return `inkwild.room.${room}`;
}

function loadToken(room: string): Uint8Array<ArrayBuffer> {
  try {
    const h = sessionStorage.getItem(tokenKey(room));
    if (h && h.length === 32) return Uint8Array.from(h.match(/../g)!.map((x) => parseInt(x, 16)));
  } catch {
    /* storage blocked */
  }
  return new Uint8Array(16);
}

export class RoomClient {
  private ws: WebSocket;
  private snaps: { at: number; snap: Float32Array }[] = [];
  private heat: Uint8Array<ArrayBuffer> = new Uint8Array(64 * 36);
  private wet: Uint8Array<ArrayBuffer> = new Uint8Array(64 * 36);
  private req = 1;
  private pending = new Map<number, (r: { ok: boolean; error: string; ink: number }) => void>();
  private pingTimer = 0;
  player = -1;
  code = "";
  rtt = 0;

  constructor(
    room: string,
    name: string,
    private h: RoomHandlers,
    watch = false,
  ) {
    this.ws = new WebSocket(`${ROOM_URL}?room=${encodeURIComponent(room)}${watch ? "&watch=1" : ""}`);
    this.ws.binaryType = "arraybuffer";
    this.ws.onopen = () => this.ws.send(encodeHello(name, room === "new" ? new Uint8Array(16) : loadToken(room.toUpperCase())));
    this.ws.onmessage = (e) => this.handle(decodeServer(e.data as ArrayBuffer));
    this.ws.onclose = () => {
      clearInterval(this.pingTimer);
      this.h.onClosed("disconnected");
    };
    this.pingTimer = window.setInterval(() => this.ws.readyState === 1 && this.ws.send(encodePing(performance.now())), 2000);
  }

  private handle(m: ServerMsg) {
    switch (m.t) {
      case "welcome":
        this.player = m.player;
        this.code = m.room;
        try {
          sessionStorage.setItem(tokenKey(m.room), hex(m.token));
        } catch {
          /* storage blocked: a reload joins as a new player */
        }
        this.snaps = [];
        this.h.onWelcome(m);
        break;
      case "spawn":
        this.h.onSpawn(m);
        break;
      case "snapshot":
        this.snaps.push({ at: performance.now(), snap: m.snap });
        if (this.snaps.length > 20) this.snaps.shift();
        break;
      case "grid":
        this.heat = m.heat;
        this.wet = m.wet;
        break;
      case "placeResult": {
        this.h.onInk(m.ink);
        const p = this.pending.get(m.req);
        if (p) {
          this.pending.delete(m.req);
          p(m);
        }
        break;
      }
      case "players":
        this.h.onPlayers(m.players);
        break;
      case "events":
        this.h.onEvents(m.json);
        break;
      case "pong":
        this.rtt = performance.now() - m.time;
        break;
      case "error":
        this.h.onClosed(m.message);
        this.ws.close();
        break;
    }
  }

  place(strokes: ArrayBuffer, kind: number): Promise<{ ok: boolean; error: string; ink: number }> {
    const req = this.req++;
    return new Promise((resolve) => {
      this.pending.set(req, resolve);
      this.ws.send(encodePlace(req, new Uint8Array(strokes) as Uint8Array<ArrayBuffer>, kind));
      setTimeout(() => {
        if (this.pending.delete(req)) resolve({ ok: false, error: "timeout", ink: -1 });
      }, 10_000);
    });
  }

  erase(x: number, y: number) {
    if (this.ws.readyState === 1) this.ws.send(encodeErase(x, y));
  }

  close() {
    clearInterval(this.pingTimer);
    this.h.onClosed = () => {};
    this.ws.close();
  }

  /** The interpolated frame for "now - 100 ms". */
  frame(): RoomFrame | null {
    const n = this.snaps.length;
    if (n === 0) return null;
    const t = performance.now() - INTERP_MS;
    let i = n - 1;
    while (i > 0 && this.snaps[i - 1].at > t) i--;
    const b = this.snaps[i];
    const a = i > 0 ? this.snaps[i - 1] : null;
    if (!a || b.at <= a.at || t >= b.at) return { snap: b.snap, heat: this.heat, wet: this.wet, hash: "" };
    const k = Math.max(0, Math.min(1, (t - a.at) / (b.at - a.at)));
    return { snap: lerpSnapshots(a.snap, b.snap, k), heat: this.heat, wet: this.wet, hash: "" };
  }
}

/** Blend two snapshots entity by entity (positions, angles, bone values). */
export function lerpSnapshots(a: Float32Array, b: Float32Array, k: number): Float32Array {
  const index = new Map<number, number>();
  for (let o = 3, e = 0; e < a[1]; e++) {
    index.set(a[o], o);
    o += 9 + a[o + 8];
  }
  const out = b.slice();
  for (let o = 3, e = 0; e < b[1]; e++) {
    const ne = b[o + 8];
    const oa = index.get(b[o]);
    if (oa !== undefined && a[oa + 8] === ne) {
      out[o + 3] = a[oa + 3] + (b[o + 3] - a[oa + 3]) * k;
      out[o + 4] = a[oa + 4] + (b[o + 4] - a[oa + 4]) * k;
      let d = b[o + 5] - a[oa + 5];
      if (d > Math.PI) d -= 2 * Math.PI;
      if (d < -Math.PI) d += 2 * Math.PI;
      out[o + 5] = a[oa + 5] + d * k;
      for (let x = 0; x < ne; x++) out[o + 9 + x] = a[oa + 9 + x] + (b[o + 9 + x] - a[oa + 9 + x]) * k;
    }
    o += 9 + ne;
  }
  return out;
}
