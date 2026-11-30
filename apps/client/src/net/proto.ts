// TypeScript mirror of crates/ink-proto. Keep in step with the Rust encoder;
// proto.test vectors are pinned in ink-proto's `golden_frames` test.

export const PROTOCOL_VERSION = 1;

export type Bytes = Uint8Array<ArrayBuffer>;

export type ServerMsg =
  | { t: "welcome"; player: number; token: Bytes; room: string; seed: number; tick: number; terrain: [number, number][] }
  | { t: "spawn"; id: number; tick: number; player: number; origin: [number, number]; strokes: Bytes; recipeJson: string }
  | { t: "snapshot"; snap: Float32Array }
  | { t: "grid"; heat: Bytes; wet: Bytes }
  | { t: "placeResult"; req: number; ok: boolean; error: string; ink: number }
  | { t: "players"; players: { id: number; name: string; connected: boolean }[] }
  | { t: "events"; json: string }
  | { t: "pong"; time: number }
  | { t: "error"; message: string };

const enc = new TextEncoder();
const dec = new TextDecoder();

class W {
  private parts: number[] = [];
  u8(v: number) {
    this.parts.push(v & 0xff);
    return this;
  }
  u16(v: number) {
    return this.u8(v).u8(v >> 8);
  }
  u32(v: number) {
    return this.u8(v).u8(v >> 8).u8(v >> 16).u8(v >>> 24);
  }
  f32(v: number) {
    const b = new Uint8Array(new Float32Array([v]).buffer);
    b.forEach((x) => this.u8(x));
    return this;
  }
  f64(v: number) {
    const b = new Uint8Array(new Float64Array([v]).buffer);
    b.forEach((x) => this.u8(x));
    return this;
  }
  bytes(b: Uint8Array) {
    b.forEach((x) => this.u8(x));
    return this;
  }
  str(s: string) {
    const b = enc.encode(s);
    return this.u16(b.length).bytes(b);
  }
  blob(b: Uint8Array) {
    return this.u32(b.length).bytes(b);
  }
  done(): Bytes {
    return new Uint8Array(this.parts);
  }
}

class R {
  private o = 0;
  private v: DataView;
  constructor(private b: Uint8Array) {
    this.v = new DataView(b.buffer, b.byteOffset, b.byteLength);
  }
  u8() {
    return this.v.getUint8(this.o++);
  }
  u16() {
    const x = this.v.getUint16(this.o, true);
    this.o += 2;
    return x;
  }
  u32() {
    const x = this.v.getUint32(this.o, true);
    this.o += 4;
    return x;
  }
  u64() {
    const x = this.v.getBigUint64(this.o, true);
    this.o += 8;
    return Number(x);
  }
  f32() {
    const x = this.v.getFloat32(this.o, true);
    this.o += 4;
    return x;
  }
  f64() {
    const x = this.v.getFloat64(this.o, true);
    this.o += 8;
    return x;
  }
  take(n: number): Uint8Array {
    const s = this.b.subarray(this.o, this.o + n);
    this.o += n;
    return s;
  }
  str() {
    return dec.decode(this.take(this.u16()));
  }
  blob(): Bytes {
    return this.take(this.u32()).slice() as Bytes;
  }
}

export const encodeHello = (name: string, resume: Uint8Array) => new W().u8(1).u16(PROTOCOL_VERSION).str(name).bytes(resume).done();
export const encodePlace = (req: number, strokes: Uint8Array, kind: number) => new W().u8(2).u32(req).u8(kind).blob(strokes).done();
export const encodeErase = (x: number, y: number) => new W().u8(3).f32(x).f32(y).done();
export const encodePing = (time: number) => new W().u8(5).f64(time).done();

export function decodeServer(buf: ArrayBuffer): ServerMsg {
  const r = new R(new Uint8Array(buf));
  switch (r.u8()) {
    case 101: {
      const player = r.u8();
      const token = r.take(16).slice() as Bytes;
      const room = r.str();
      const seed = r.u32();
      const tick = r.u32();
      const n = r.u32();
      const terrain: [number, number][] = [];
      for (let i = 0; i < n; i++) terrain.push([r.f32(), r.f32()]);
      return { t: "welcome", player, token, room, seed, tick, terrain };
    }
    case 102:
      return { t: "spawn", id: r.u32(), tick: r.u32(), player: r.u8(), origin: [r.f32(), r.f32()], strokes: r.blob(), recipeJson: r.str() };
    case 103: {
      const n = r.u32();
      const snap = new Float32Array(n);
      for (let i = 0; i < n; i++) snap[i] = r.f32();
      return { t: "snapshot", snap };
    }
    case 104:
      return { t: "grid", heat: unrle(r.blob()), wet: unrle(r.blob()) };
    case 105:
      return { t: "placeResult", req: r.u32(), ok: r.u8() !== 0, error: r.str(), ink: r.u64() };
    case 106: {
      const n = r.u8();
      const players = [];
      for (let i = 0; i < n; i++) players.push({ id: r.u8(), name: r.str(), connected: r.u8() !== 0 });
      return { t: "players", players };
    }
    case 107:
      return { t: "events", json: r.str() };
    case 108:
      return { t: "pong", time: r.f64() };
    case 109:
      return { t: "error", message: r.str() };
    default:
      throw new Error("unknown server message");
  }
}

export function unrle(d: Uint8Array): Bytes {
  let n = 0;
  for (let i = 0; i < d.length; i += 2) n += d[i];
  const out = new Uint8Array(n);
  let o = 0;
  for (let i = 0; i < d.length; i += 2) {
    out.fill(d[i + 1], o, o + d[i]);
    o += d[i];
  }
  return out;
}

/** Decode the stroke wire format back into points (for other players' drawings). */
export function decodeStrokes(b: Uint8Array): { ink: number; pts: { x: number; y: number }[] }[] {
  const v = new DataView(b.buffer, b.byteOffset, b.byteLength);
  const n = v.getUint16(0, true);
  let o = 2;
  const out = [];
  for (let s = 0; s < n; s++) {
    const ink = v.getUint8(o);
    const np = v.getUint16(o + 2, true);
    o += 4;
    const pts = [];
    for (let i = 0; i < np; i++) {
      pts.push({ x: v.getInt16(o, true), y: v.getInt16(o + 2, true) });
      o += 4;
    }
    out.push({ ink, pts });
  }
  return out;
}

export const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
