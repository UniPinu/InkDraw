// Stroke capture: smoothing for display, quantization for the core.
// The quantized raw stroke, not the smoothed one, is what the core and the
// Reader see.

import type { InkName } from "./protocol";

export const WORLD_W = 4096;
export const WORLD_H = 2304;
export const MAX_POINTS = 1024;
export const MAX_STROKES = 64;

export const INKS: { name: InkName; code: number; color: number; css: string; label: string; effect: string }[] = [
  { name: "graphite", code: 0, color: 0x2b2a2e, css: "#2b2a2e", label: "Graphite", effect: "Dense and sturdy" },
  { name: "red", code: 1, color: 0xc8372d, css: "#c8372d", label: "Red", effect: "Hot: sets green alight" },
  { name: "blue", code: 2, color: 0x2f63b8, css: "#2f63b8", label: "Blue", effect: "Wet: puts out fire" },
  { name: "green", code: 3, color: 0x2f8f4e, css: "#2f8f4e", label: "Green", effect: "Light, but it burns" },
  { name: "white", code: 4, color: 0xfbfaf5, css: "#fbfaf5", label: "White", effect: "Buoyant: floats up" },
];
export const INK_BY_NAME = Object.fromEntries(INKS.map((i) => [i.name, i])) as Record<InkName, (typeof INKS)[number]>;

export interface Pt {
  x: number;
  y: number;
}

/** A finished stroke: integer points on the 4096 grid. */
export interface Stroke {
  ink: number;
  pts: Pt[];
}

export function quantize(p: Pt): Pt {
  return {
    x: Math.max(0, Math.min(WORLD_W, Math.round(p.x))),
    y: Math.max(0, Math.min(WORLD_H, Math.round(p.y))),
  };
}

/** Wire format shared with ink-geom::decode_strokes. */
export function encodeStrokes(strokes: Stroke[]): ArrayBuffer {
  let size = 2;
  for (const s of strokes) size += 4 + s.pts.length * 4;
  const buf = new ArrayBuffer(size);
  const v = new DataView(buf);
  v.setUint16(0, strokes.length, true);
  let o = 2;
  for (const s of strokes) {
    v.setUint8(o, s.ink);
    v.setUint8(o + 1, 0);
    v.setUint16(o + 2, s.pts.length, true);
    o += 4;
    for (const p of s.pts) {
      v.setInt16(o, p.x, true);
      v.setInt16(o + 2, p.y, true);
      o += 4;
    }
  }
  return buf;
}

/** Same integer formula as ink-geom::ink_cost (floor of each segment length). */
export function strokeCost(s: Stroke, inkCost: number[]): number {
  let len = 0;
  for (let i = 1; i < s.pts.length; i++) {
    const dx = s.pts[i].x - s.pts[i - 1].x;
    const dy = s.pts[i].y - s.pts[i - 1].y;
    len += Math.floor(Math.sqrt(dx * dx + dy * dy));
  }
  return Math.max(len, 1) * (inkCost[s.ink] ?? 1000);
}

/** One-Euro filter (Casiez et al.): low lag when fast, low jitter when slow. */
export class OneEuro {
  private x: number | null = null;
  private dx = 0;
  private t = 0;
  constructor(
    private minCutoff = 1.2,
    private beta = 0.02,
    private dCutoff = 1.0,
  ) {}
  private alpha(cutoff: number, dt: number) {
    const tau = 1 / (2 * Math.PI * cutoff);
    return 1 / (1 + tau / dt);
  }
  filter(v: number, tMs: number): number {
    if (this.x === null) {
      this.x = v;
      this.t = tMs;
      return v;
    }
    const dt = Math.max((tMs - this.t) / 1000, 1 / 240);
    this.t = tMs;
    const ad = this.alpha(this.dCutoff, dt);
    const dxRaw = (v - this.x) / dt;
    this.dx = ad * dxRaw + (1 - ad) * this.dx;
    const a = this.alpha(this.minCutoff + this.beta * Math.abs(this.dx), dt);
    this.x = a * v + (1 - a) * this.x;
    return this.x;
  }
}
