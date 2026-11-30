// Ink rendering. Each ink has its own colour *and* its own line texture, so
// inks stay distinguishable for colour-blind players (D5).

import { Graphics } from "pixi.js";
import { INKS, type Pt } from "../core/strokes";

const GRAPHITE = 0x2b2a2e;

function curve(g: Graphics, pts: Pt[], smooth = true) {
  g.moveTo(pts[0].x, pts[0].y);
  if (!smooth) {
    for (let i = 1; i < pts.length; i++) g.lineTo(pts[i].x, pts[i].y);
    return;
  }
  if (pts.length === 2) {
    g.lineTo(pts[1].x, pts[1].y);
    return;
  }
  // Catmull-Rom through the points, as cubic Béziers.
  for (let i = 0; i < pts.length - 1; i++) {
    const p0 = pts[i - 1] ?? pts[i];
    const p1 = pts[i];
    const p2 = pts[i + 1];
    const p3 = pts[i + 2] ?? p2;
    g.bezierCurveTo(
      p1.x + (p2.x - p0.x) / 6,
      p1.y + (p2.y - p0.y) / 6,
      p2.x - (p3.x - p1.x) / 6,
      p2.y - (p3.y - p1.y) / 6,
      p2.x,
      p2.y,
    );
  }
}

/** Walk along a polyline, calling `f` every `step` units with position and unit tangent. */
function along(pts: Pt[], step: number, f: (x: number, y: number, tx: number, ty: number) => void) {
  let carry = step / 2;
  for (let i = 1; i < pts.length; i++) {
    const a = pts[i - 1];
    const b = pts[i];
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const len = Math.hypot(dx, dy);
    if (len === 0) continue;
    let t = carry;
    while (t <= len) {
      f(a.x + (dx * t) / len, a.y + (dy * t) / len, dx / len, dy / len);
      t += step;
    }
    carry = t - len;
  }
}

/** Thin the display points a little so curves stay cheap. */
export function thin(pts: Pt[], minDist = 3): Pt[] {
  if (pts.length <= 2) return pts;
  const out = [pts[0]];
  for (let i = 1; i < pts.length - 1; i++) {
    const l = out[out.length - 1];
    if (Math.hypot(pts[i].x - l.x, pts[i].y - l.y) >= minDist) out.push(pts[i]);
  }
  out.push(pts[pts.length - 1]);
  return out;
}

export function drawInk(g: Graphics, rawPts: Pt[], ink: number, width: number, alpha = 1, smooth = true) {
  if (rawPts.length === 0) return;
  const pts = thin(rawPts);
  const color = INKS[ink]?.color ?? GRAPHITE;
  if (pts.length === 1) {
    const p = pts[0];
    if (ink === 4) g.circle(p.x, p.y, width / 2 + 2.5).fill({ color: 0x7d8590, alpha });
    g.circle(p.x, p.y, width / 2).fill({ color, alpha });
    return;
  }
  const line = { cap: "round", join: "round" } as const;
  // Edge bleed: a wide, faint pass under the line.
  curve(g, pts, smooth);
  g.stroke({ ...line, width: width * 1.9, color: ink === 4 ? 0x8a8f99 : color, alpha: 0.1 * alpha });
  if (ink === 4) {
    curve(g, pts, smooth);
    g.stroke({ ...line, width: width + 5, color: 0x7d8590, alpha: 0.95 * alpha });
  }
  curve(g, pts, smooth);
  g.stroke({ ...line, width, color, alpha: 0.95 * alpha });
  // Per-ink texture.
  switch (ink) {
    case 1: // red: a dotted core
      along(pts, 20, (x, y) => g.circle(x, y, Math.max(1.4, width * 0.17)));
      g.fill({ color: 0xffe7d6, alpha: 0.9 * alpha });
      break;
    case 2: // blue: a bright running centre line
      curve(g, pts, smooth);
      g.stroke({ ...line, width: Math.max(1.5, width * 0.26), color: 0xbad3ff, alpha: 0.95 * alpha });
      break;
    case 3: // green: cross-hatched ticks
      along(pts, 16, (x, y, tx, ty) => {
        const h = width * 0.42;
        g.moveTo(x - ty * h, y + tx * h).lineTo(x + ty * h, y - tx * h);
      });
      g.stroke({ width: Math.max(1.2, width * 0.18), color: 0xdcf3c8, alpha: 0.95 * alpha });
      break;
    case 4: // white: dashed grey seam
      along(pts, 18, (x, y, tx, ty) => g.moveTo(x - tx * 4, y - ty * 4).lineTo(x + tx * 4, y + ty * 4));
      g.stroke({ width: 1.6, color: 0x9aa1ab, alpha: 0.9 * alpha });
      break;
  }
}
