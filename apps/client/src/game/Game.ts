// The game canvas: PixiJS v8 (WebGPU, WebGL2 fallback). It renders snapshots
// from the worker and captures ink; it holds no game rules of its own.

import { Application, Container, Graphics, SmoothGraphics, Text, TilingSprite } from "pixi.js";
import { KIND_AS_READ, type GameEvent, type InitInfo, type MarkName, type ReadResult, type SpawnResult } from "../core/protocol";
import type { Sim } from "../core/sim";
import { MAX_POINTS, MAX_STROKES, OneEuro, WORLD_H, WORLD_W, encodeStrokes, quantize, strokeCost, type Pt, type Stroke } from "../core/strokes";
import { b64ToBuffer, readDrawing, type ApiReadResult } from "../core/api";
import { RoomClient, type RoomHandlers } from "../net/room";
import { decodeStrokes } from "../net/proto";
import { drawInk } from "./ink";
import { paperTexture } from "./paper";

const BASE_WIDTH = 9;
const DRY_MS = 1500;

/** A stroke being drawn or waiting to be brought to life. */
interface PendingStroke extends Stroke {
  disp: Pt[];
  width: number;
}

interface View {
  id: number;
  kind: string;
  ink: number;
  species: string;
  root: Container;
  parts: { c: Container; kind: MarkName }[];
  rope?: SmoothGraphics;
  ropeWidth: number;
  hp?: Graphics;
  hpFrac: number;
  top: number;
  seen: boolean;
  age: number;
  dying: number;
}

export interface GameHooks {
  onPending(count: number, cost: number): void;
  onFirstStroke(): void;
  onReading(r: ReadResult | null, drying: boolean, source?: string, needsChoice?: boolean): void;
  onBlocked(): void;
  onDryProgress(p: number): void;
  getOverride(): number;
  onSpawned(r: Extract<SpawnResult, { ok: true }>, strokes: ArrayBuffer): void;
  onSpawnFailed(r: Extract<SpawnResult, { ok: false }>): void;
  onStats(s: { tick: number; hash: string; fps: number; entities: number; ink: number }): void;
  onEvents(ev: (GameEvent & { name?: string })[]): void;
  onReady(info: InitInfo): void;
}

const Z: Record<MarkName, number> = { wing: 0, leg: 1, tail: 1, body: 2, head: 3, spike: 3, eye: 4 };

export class Game {
  app = new Application();
  private world = new Container();
  private terrainG = new SmoothGraphics();
  private entityLayer = new Container();
  private fxG = new Graphics();
  private hudLayer = new Container();
  private pendingG = new SmoothGraphics();
  private liveG = new SmoothGraphics();
  private glyphLayer = new Container();
  private views = new Map<number, View>();
  private pending: PendingStroke[] = [];
  private live: PendingStroke | null = null;
  private predicted: Pt[] = [];
  private fx = new OneEuro();
  private fy = new OneEuro();
  private activePointer: number | null = null;
  private lastPen = -1e9;
  private pressureSum = 0;
  private pressureN = 0;
  private lastFrame: unknown = null;
  private info: InitInfo | null = null;
  private drying = false;
  private frameNo = 0;
  private destroyed = false;
  ink = 0;
  tool: "draw" | "erase" = "draw";
  /** Set while playing in a shared room; null when playing solo offline. */
  room: RoomClient | null = null;
  private roomInk = 0;
  /** My placements waiting for their Spawn, so I can render my smoothed strokes. */
  private myPlacements: PendingStroke[][] = [];
  /** A duel or clip is playing; the player's page is set aside. */
  playback: null | "duel" | "clip" = null;
  private stash: { views: Map<number, View>; entities: Container; hud: Container; info: InitInfo } | null = null;
  private skipReady = false;

  constructor(
    private host: HTMLElement,
    private sim: Sim,
    private hooks: GameHooks,
    /** Stream overlay: transparent page, watch-only. */
    private overlay = false,
  ) {}

  async init() {
    await this.app.init({
      resizeTo: this.host,
      background: "#e9e3d5",
      backgroundAlpha: this.overlay ? 0 : 1,
      antialias: true,
      autoDensity: true,
      resolution: Math.min(window.devicePixelRatio || 1, 2),
      preference: "webgpu",
    });
    if (this.destroyed) return;
    this.host.appendChild(this.app.canvas);
    this.app.canvas.style.touchAction = "none";
    this.app.canvas.setAttribute("aria-label", "Drawing page. Draw with mouse, finger or pen.");

    const paper = new TilingSprite({ texture: paperTexture(), width: WORLD_W, height: WORLD_H });
    paper.visible = !this.overlay;
    const frame = new Graphics().rect(0, 0, WORLD_W, WORLD_H).stroke({ width: 6, color: 0x2b2a2e, alpha: 0.5 });
    this.world.addChild(paper, this.terrainG, this.entityLayer, this.fxG, this.hudLayer, this.pendingG, this.liveG, this.glyphLayer, frame);
    this.app.stage.addChild(this.world);
    this.fit();
    this.app.renderer.on("resize", () => this.fit());
    const ro = new ResizeObserver(() => this.app.queueResize());
    ro.observe(this.host);
    this.cleanup.push(() => ro.disconnect());

    this.bindPointer();
    this.app.ticker.add(() => this.tick());

    this.sim.onSpawned = (items) => {
      for (const it of items) {
        if (this.views.has(it.id)) continue;
        const strokes: PendingStroke[] = it.strokes.map((s) => {
          const pts: Pt[] = [];
          for (let i = 0; i < s.pts.length; i += 2) pts.push({ x: s.pts[i], y: s.pts[i + 1] });
          return { ink: s.ink, pts, disp: pts, width: BASE_WIDTH };
        });
        this.createView({ id: it.id, origin: it.origin, recipe: it.recipe }, strokes);
      }
    };
    this.sim.onReady = (info) => {
      if (this.skipReady) {
        // Back on the restored page: its views are already in place.
        this.skipReady = false;
        this.info = info;
        this.hooks.onReady(info);
        return;
      }
      if (!this.playback) this.info = info;
      // In a room the page comes from the server; the solo page stays hidden.
      if (this.room) {
        this.hooks.onReady(info);
        return;
      }
      this.clearViews();
      this.drawTerrain(info.terrain, info.seed);
      this.hooks.onReady(info);
      this.emitPending();
    };
    this.sim.onEvents = (ev) => this.hooks.onEvents(ev.map((e) => ({ ...e, name: this.views.get((e as { id?: number }).id ?? -1)?.species })));
  }

  private cleanup: (() => void)[] = [];

  destroy() {
    this.destroyed = true;
    this.cleanup.forEach((f) => f());
    try {
      this.app.destroy({ removeView: true }, { children: true });
    } catch {
      /* init never finished */
    }
  }

  private fit() {
    const { width, height } = this.app.screen;
    const s = Math.min(width / WORLD_W, height / WORLD_H);
    this.world.scale.set(s);
    this.world.position.set((width - WORLD_W * s) / 2, (height - WORLD_H * s) / 2);
  }

  // ---------------------------------------------------------------- terrain

  private drawTerrain(t: [number, number][], seed: number) {
    const g = this.terrainG;
    g.clear();
    const ground = t.slice(1, -1).map(([x, y]) => ({ x, y }));
    // Distant hills, faint, for depth.
    const far: Pt[] = [];
    for (let x = 0; x <= WORLD_W; x += 64) far.push({ x, y: 1560 + Math.sin(x / 520 + seed) * 70 + Math.sin(x / 170) * 18 });
    drawInk(g, far, 0, 5, 0.18);
    // Ground body and hatching.
    g.poly([...ground.flatMap((p) => [p.x, p.y]), WORLD_W, WORLD_H, 0, WORLD_H]).fill({ color: 0xe4dac4, alpha: 0.9 });
    for (let i = 1; i < ground.length; i++) {
      const a = ground[i - 1];
      const b = ground[i];
      if (Math.abs(b.x - a.x) < 1) continue;
      for (let x = Math.ceil(a.x / 26) * 26; x < b.x; x += 26) {
        const y = a.y + ((b.y - a.y) * (x - a.x)) / (b.x - a.x);
        g.moveTo(x + 4, y + 16).lineTo(x - 20, y + 48);
      }
    }
    g.stroke({ width: 2.2, color: 0x2b2a2e, alpha: 0.28, cap: "round" });
    drawInk(g, ground, 0, 11, 1, false);
  }

  // ---------------------------------------------------------------- input

  private toWorld(e: PointerEvent): Pt {
    const p = this.world.toLocal({ x: e.offsetX, y: e.offsetY });
    return { x: p.x, y: p.y };
  }

  private bindPointer() {
    const c = this.app.canvas;
    const down = (e: PointerEvent) => {
      if (e.pointerType === "pen") this.lastPen = performance.now();
      if (e.pointerType === "touch" && performance.now() - this.lastPen < 1500) return; // palm rejection
      if (e.pointerType === "mouse" && e.button !== 0) return;
      const p = this.toWorld(e);
      if (this.tool === "erase") {
        if (this.room) this.room.erase(p.x, p.y);
        else void this.sim.erase(p.x, p.y);
        return;
      }
      if (this.drying || this.activePointer !== null || this.playback) return;
      if (this.pending.length >= MAX_STROKES) return;
      e.preventDefault();
      try {
        c.setPointerCapture(e.pointerId);
      } catch {
        /* synthetic or already-released pointer */
      }
      this.activePointer = e.pointerId;
      this.fx = new OneEuro();
      this.fy = new OneEuro();
      this.pressureSum = 0;
      this.pressureN = 0;
      this.live = { ink: this.ink, pts: [], disp: [], width: BASE_WIDTH };
      this.addPoint(e);
      this.hooks.onFirstStroke();
    };
    const move = (e: PointerEvent) => {
      if (e.pointerId !== this.activePointer || !this.live) return;
      const evs = e.getCoalescedEvents?.() ?? [];
      for (const ce of evs.length ? evs : [e]) this.addPoint(ce);
      this.predicted = (e.getPredictedEvents?.() ?? []).map((pe) => this.toWorld(pe));
      if (this.live.pts.length >= MAX_POINTS) this.finishStroke();
      else this.drawLive();
    };
    const up = (e: PointerEvent) => {
      if (e.pointerId !== this.activePointer) return;
      this.finishStroke();
    };
    c.addEventListener("pointerdown", down);
    c.addEventListener("pointermove", move);
    c.addEventListener("pointerup", up);
    c.addEventListener("pointercancel", up);
    this.cleanup.push(() => {
      c.removeEventListener("pointerdown", down);
      c.removeEventListener("pointermove", move);
      c.removeEventListener("pointerup", up);
      c.removeEventListener("pointercancel", up);
    });
  }

  private addPoint(e: PointerEvent) {
    const s = this.live!;
    const p = this.toWorld(e);
    const q = quantize(p);
    const last = s.pts[s.pts.length - 1];
    if (last && Math.hypot(q.x - last.x, q.y - last.y) < 2.5) return;
    s.pts.push(q);
    s.disp.push({ x: this.fx.filter(p.x, e.timeStamp), y: this.fy.filter(p.y, e.timeStamp) });
    if (e.pointerType === "pen" && e.pressure > 0) {
      this.pressureSum += e.pressure;
      this.pressureN++;
      s.width = BASE_WIDTH * (0.55 + (this.pressureSum / this.pressureN) * 0.9);
    }
  }

  private drawLive() {
    const g = this.liveG;
    g.clear();
    if (!this.live) return;
    drawInk(g, [...this.live.disp, ...this.predicted], this.live.ink, this.live.width);
  }

  private finishStroke() {
    if (this.live && this.live.pts.length > 0) {
      // End exactly where the pen lifted.
      this.live.disp[this.live.disp.length - 1] = { ...this.live.pts[this.live.pts.length - 1] };
      this.pending.push(this.live);
    }
    this.live = null;
    this.predicted = [];
    this.activePointer = null;
    this.liveG.clear();
    this.redrawPending();
    this.emitPending();
  }

  private redrawPending(alpha = 1) {
    const g = this.pendingG;
    g.clear();
    for (const s of this.pending) drawInk(g, s.disp, s.ink, s.width, alpha);
  }

  private emitPending() {
    const cost = this.pending.reduce((a, s) => a + strokeCost(s, this.info?.inkCost ?? []), 0);
    this.hooks.onPending(this.pending.length, cost);
  }

  undo() {
    if (this.drying) return;
    this.pending.pop();
    this.redrawPending();
    this.emitPending();
  }

  /** Take the last finished stroke off the drawing (for the Titan). */
  takeLastStroke(): ArrayBuffer | null {
    const s = this.pending.pop();
    this.redrawPending();
    this.emitPending();
    return s ? encodeStrokes([s]) : null;
  }

  /** The drawing in progress, in the wire format (null if empty). */
  pendingWire(): ArrayBuffer | null {
    return this.pending.length ? encodeStrokes(this.pending) : null;
  }

  clearDrawing() {
    if (this.drying) return;
    this.pending = [];
    this.redrawPending();
    this.emitPending();
  }

  // ---------------------------------------------------------------- bring to life

  async bringToLife() {
    if (this.drying || this.pending.length === 0) return;
    this.drying = true;
    const strokes = this.pending.slice();
    // 1. On-device guess, at once.
    const reading = await this.sim.read(encodeStrokes(strokes));
    this.lastReading = reading;
    this.hooks.onReading(reading, true, "on-device");
    if (reading) this.showGlyphs(reading);
    // 2. The Reader service confirms while the ink dries (offline: skipped).
    const t0 = performance.now();
    let server: ApiReadResult | null = null;
    let settled = false;
    const remote = readDrawing(encodeStrokes(strokes), DRY_MS + 1500).then((r) => {
      settled = true;
      server = r;
      if (r && !r.blocked && !this.destroyed) {
        this.lastReading = { cost: reading?.cost ?? 0, recipe: r.recipe };
        this.hooks.onReading({ cost: reading?.cost ?? 0, recipe: r.recipe }, true, r.source, r.needsChoice);
        this.showGlyphs({ cost: reading?.cost ?? 0, recipe: r.recipe });
      }
    });
    let dryMs = DRY_MS;
    await new Promise<void>((resolve) => {
      const step = () => {
        const sr = server as ApiReadResult | null;
        // An unsure reading gets extra time for the player's one-tap choice.
        if (sr && !sr.blocked && sr.needsChoice) dryMs = DRY_MS + 2500;
        const elapsed = performance.now() - t0;
        const p = Math.min(1, elapsed / dryMs);
        this.hooks.onDryProgress(p);
        this.pendingG.alpha = 0.55 + 0.45 * Math.abs(Math.cos(p * Math.PI * 3));
        // Wait for the service up to its timeout once the ink has dried.
        if ((p >= 1 && (settled || elapsed > dryMs + 1500)) || this.destroyed) resolve();
        else setTimeout(step, 16);
      };
      step();
    });
    void remote;
    this.pendingG.alpha = 1;
    this.glyphLayer.removeChildren().forEach((c) => c.destroy());
    const sr = server as ApiReadResult | null;
    if (sr?.blocked) {
      this.pending = this.pending.slice(strokes.length);
      this.redrawPending();
      this.emitPending();
      this.hooks.onReading(null, false);
      this.hooks.onBlocked();
      this.drying = false;
      return;
    }
    const override = this.hooks.getOverride();
    if (this.room) {
      // Shared room: the room fetches the recipe from the Reader itself and
      // spawns the drawing for everyone; my Spawn arrives before my result.
      this.myPlacements.push(strokes);
      const res = await this.room.place(encodeStrokes(strokes), override);
      if (res.ok) {
        this.pending = this.pending.slice(strokes.length);
        this.redrawPending();
        this.emitPending();
        this.hooks.onReading(this.lastReading, false, sr ? sr.source : "on-device");
      } else {
        this.myPlacements = this.myPlacements.filter((p) => p !== strokes);
        this.hooks.onReading(reading, false);
        this.hooks.onSpawnFailed({ ok: false, error: res.error, have: res.ink });
      }
      this.drying = false;
      return;
    }
    const result =
      sr && override === KIND_AS_READ
        ? await this.sim.spawnRecipe(encodeStrokes(strokes), b64ToBuffer(sr.recipeBin))
        : await this.sim.spawn(encodeStrokes(strokes), override);
    if (result.ok) {
      this.createView(result, strokes);
      this.pending = this.pending.slice(strokes.length);
      this.redrawPending();
      this.emitPending();
      this.hooks.onReading({ cost: result.cost, recipe: result.recipe }, false, sr && override === KIND_AS_READ ? sr.source : "on-device");
      this.hooks.onSpawned(result, encodeStrokes(strokes));
    } else {
      this.hooks.onReading(reading, false);
      this.hooks.onSpawnFailed(result);
    }
    this.drying = false;
  }

  private showGlyphs(r: ReadResult) {
    const layer = this.glyphLayer;
    layer.removeChildren().forEach((c) => c.destroy());
    const style = { fontFamily: "Caveat, 'Segoe Print', cursive", fontSize: 44, fill: 0x8a3b12, fontWeight: "700" as const };
    if (r.recipe.kind !== "creature") {
      const xs = this.pending.flatMap((s) => s.pts.map((p) => p.x));
      const ys = this.pending.flatMap((s) => s.pts.map((p) => p.y));
      const t = new Text({ text: r.recipe.kind, style });
      t.anchor.set(0.5, 1);
      t.position.set((Math.min(...xs) + Math.max(...xs)) / 2, Math.min(...ys) - 16);
      layer.addChild(t);
      return;
    }
    for (const m of r.recipe.marks) {
      if (m.kind === "body") continue;
      const t = new Text({ text: m.kind, style: { ...style, fontSize: 34 } });
      t.anchor.set(0.5, m.kind === "leg" ? 0 : 1);
      t.position.set(m.tip[0], m.tip[1] + (m.kind === "leg" ? 10 : -10));
      layer.addChild(t);
    }
  }

  private lastReading: ReadResult | null = null;

  private createView(r: Pick<Extract<SpawnResult, { ok: true }>, "id" | "origin" | "recipe">, strokes: PendingStroke[]) {
    const [ox, oy] = r.origin;
    const root = new Container();
    const local = (s: PendingStroke) => s.disp.map((p) => ({ x: p.x - ox, y: p.y - oy }));
    const view: View = {
      id: r.id,
      kind: r.recipe.kind,
      ink: strokes[0]?.ink ?? 0,
      species: r.recipe.species,
      root,
      parts: [],
      ropeWidth: strokes[0]?.width ?? BASE_WIDTH,
      hpFrac: 1,
      top: 0,
      seen: false,
      age: 0,
      dying: 0,
    };
    root.position.set(ox, oy);
    if (r.recipe.kind === "creature") {
      const order = r.recipe.marks.map((m, i) => ({ m, i })).sort((a, b) => Z[a.m.kind] - Z[b.m.kind] || a.i - b.i);
      const parts: View["parts"] = new Array(r.recipe.marks.length);
      for (const { m, i } of order) {
        const c = new Container();
        const g = new SmoothGraphics();
        for (const si of m.strokes) {
          const s = strokes[si];
          if (s) drawInk(g, local(s), s.ink, s.width);
        }
        const px = m.anchor[0] - ox;
        const py = m.anchor[1] - oy;
        c.pivot.set(px, py);
        c.position.set(px, py);
        c.addChild(g);
        root.addChild(c);
        parts[i] = { c, kind: m.kind };
      }
      view.parts = parts;
      view.hp = new Graphics();
      this.hudLayer.addChild(view.hp);
      view.top = root.getLocalBounds().minY;
    } else if (r.recipe.kind === "rope") {
      view.rope = new SmoothGraphics();
      this.entityLayer.addChild(view.rope);
    } else {
      const g = new SmoothGraphics();
      for (const s of strokes) drawInk(g, local(s), s.ink, s.width);
      root.addChild(g);
    }
    this.entityLayer.addChild(root);
    this.views.set(r.id, view);
  }

  private clearViews() {
    for (const v of this.views.values()) this.destroyView(v);
    this.views.clear();
    this.fxG.clear();
  }

  private destroyView(v: View) {
    v.root.destroy({ children: true });
    v.rope?.destroy();
    v.hp?.destroy();
  }

  newPage(seed: number) {
    this.leaveRoom(false);
    this.pending = [];
    this.redrawPending();
    this.sim.init(seed);
  }

  // ---------------------------------------------------------------- playback

  /** Set the page aside (its drawings keep their views, hidden). */
  private startPlayback(kind: "duel" | "clip") {
    if (!this.stash && this.info) {
      const entities = new Container();
      const hud = new Container();
      entities.visible = hud.visible = false;
      for (const c of [...this.entityLayer.children]) entities.addChild(c);
      for (const c of [...this.hudLayer.children]) hud.addChild(c);
      this.world.addChild(entities, hud);
      this.stash = { views: this.views, entities, hud, info: this.info };
      this.views = new Map();
    }
    this.playback = kind;
    this.pendingG.visible = false;
  }

  /** Back to the player's own page, exactly where it was. */
  endPlayback() {
    if (!this.stash) return;
    this.clearViews();
    const { views, entities, hud, info } = this.stash;
    for (const c of [...entities.children]) this.entityLayer.addChild(c);
    for (const c of [...hud.children]) this.hudLayer.addChild(c);
    entities.destroy();
    hud.destroy();
    this.views = views;
    this.stash = null;
    this.playback = null;
    this.pendingG.visible = true;
    this.drawTerrain(info.terrain, info.seed);
    this.skipReady = true;
    this.sim.restorePage();
  }

  /** Replay a duel the server already decided, from both fighters and the seed. */
  playDuel(seed: number, a: [ArrayBuffer, ArrayBuffer], b: [ArrayBuffer, ArrayBuffer]) {
    this.startPlayback("duel");
    this.sim.duel(seed, a, b);
  }

  /** Play a clip (`u32 start, u32 end, log`) on a loop. */
  playClip(bytes: ArrayBuffer) {
    const v = new DataView(bytes);
    const start = v.getUint32(0, true);
    const end = v.getUint32(4, true);
    this.startPlayback("clip");
    this.sim.loadLog(bytes.slice(8), start, end);
  }

  /** The last `seconds` of this page as a clip body ready to upload. */
  async clipBody(seconds = 15): Promise<ArrayBuffer> {
    const { log, tick } = await this.sim.exportLog();
    const start = Math.max(0, tick - seconds * 60);
    const out = new Uint8Array(8 + log.byteLength);
    const v = new DataView(out.buffer);
    v.setUint32(0, start, true);
    v.setUint32(4, tick, true);
    out.set(new Uint8Array(log), 8);
    return out.buffer;
  }

  // ---------------------------------------------------------------- rooms

  /** Join a shared room ("new" creates one). The solo page pauses meanwhile. */
  joinRoom(code: string, name: string, h: Pick<RoomHandlers, "onWelcome" | "onPlayers" | "onClosed">, watch = false) {
    this.leaveRoom(false);
    this.sim.pause(true);
    this.clearViews();
    this.pending = [];
    this.redrawPending();
    this.emitPending();
    this.room = new RoomClient(code, name, {
      onWelcome: (w) => {
        this.clearViews();
        this.myPlacements = [];
        this.drawTerrain(w.terrain, w.seed);
        h.onWelcome(w);
      },
      onSpawn: (m) => {
        const recipe = JSON.parse(m.recipeJson);
        const mine = m.player === this.room?.player ? this.myPlacements.shift() : undefined;
        const strokes: PendingStroke[] = mine ?? decodeStrokes(m.strokes).map((s) => ({ ...s, disp: s.pts, width: BASE_WIDTH }));
        if (this.views.has(m.id)) return;
        this.createView({ id: m.id, origin: m.origin, recipe }, strokes);
        if (mine) this.hooks.onSpawned({ ok: true, id: m.id, cost: 0, origin: m.origin, recipe }, encodeStrokes(mine));
      },
      onPlayers: h.onPlayers,
      onInk: (micro) => {
        this.roomInk = micro;
      },
      onEvents: (json) => {
        const ev = JSON.parse(json) as GameEvent[];
        this.hooks.onEvents(ev.map((e) => ({ ...e, name: this.views.get((e as { id?: number }).id ?? -1)?.species })));
      },
      onClosed: (reason) => h.onClosed(reason),
    }, watch);
  }

  /** Back to the solo offline page. */
  leaveRoom(restore = true) {
    if (!this.room) return;
    this.room.close();
    this.room = null;
    this.myPlacements = [];
    this.clearViews();
    this.sim.pause(false);
    if (restore && this.info) this.sim.init(this.info.seed);
  }

  // ---------------------------------------------------------------- frame

  private tick() {
    this.frameNo++;
    const f = this.room ? this.room.frame() : this.sim.latest;
    const t = performance.now() / 1000;
    if (f && f !== this.lastFrame) {
      this.lastFrame = f;
      this.applySnapshot(f.snap, t);
      this.drawFx(f.heat, f.wet, t);
      if (this.frameNo % 10 === 0) {
        const ink = this.room ? this.roomInk / 1_000_000 : f.snap[2];
        this.hooks.onStats({ tick: Math.round(f.snap[0]), hash: f.hash, fps: this.app.ticker.FPS, entities: f.snap[1], ink });
      }
    }
    for (const [id, v] of this.views) {
      if (v.dying > 0) {
        v.dying -= 0.03;
        v.root.alpha = Math.max(0, v.dying);
        if (v.rope) v.rope.alpha = v.root.alpha;
        if (v.dying <= 0) {
          this.destroyView(v);
          this.views.delete(id);
        }
      }
    }
  }

  private applySnapshot(s: Float32Array, t: number) {
    const n = s[1];
    let o = 3;
    const seen = new Set<number>();
    for (let k = 0; k < n; k++) {
      const id = s[o];
      const x = s[o + 3];
      const y = s[o + 4];
      const ang = s[o + 5];
      const hp = s[o + 6];
      const flags = s[o + 7];
      const ne = s[o + 8];
      const ex = o + 9;
      o = ex + ne;
      const v = this.views.get(id);
      if (!v) continue;
      seen.add(id);
      v.seen = true;
      const burning = (flags & 1) !== 0;
      if (v.rope) {
        const pts: Pt[] = [];
        for (let i = 0; i < ne; i += 2) pts.push({ x: s[ex + i], y: s[ex + i + 1] });
        v.rope.clear();
        drawInk(v.rope, pts, v.ink, v.ropeWidth);
        v.rope.tint = burning ? 0xffa060 : 0xffffff;
        continue;
      }
      v.root.position.set(x, y);
      if (v.kind === "creature") {
        v.root.scale.x = flags & 4 ? -1 : 1;
        for (let i = 0; i < v.parts.length && i < ne; i++) {
          const p = v.parts[i];
          if (!p) continue;
          if (p.kind === "eye") p.c.scale.y = s[ex + i];
          else p.c.rotation = s[ex + i];
        }
        if (v.hp && (hp !== v.hpFrac || hp < 1)) {
          v.hpFrac = hp;
          v.hp.clear();
          if (hp < 1) {
            v.hp.roundRect(-40, 0, 80, 9, 4).fill({ color: 0x2b2a2e, alpha: 0.2 });
            v.hp.roundRect(-40, 0, 80 * hp, 9, 4).fill({ color: hp > 0.4 ? 0x2b2a2e : 0xc8372d, alpha: 0.75 });
          }
        }
        v.hp?.position.set(x, y + v.top - 26);
      } else {
        v.root.rotation = ang;
      }
      v.root.tint = burning ? 0xffb080 : 0xffffff;
      v.root.alpha = burning ? 0.8 + 0.2 * Math.sin(t * 25 + id) : 1;
    }
    for (const v of this.views.values()) {
      v.age++;
      if (!seen.has(v.id) && v.dying <= 0 && (v.seen || v.age > 120)) v.dying = 1;
    }
  }

  private drawFx(heat: Uint8Array, wet: Uint8Array, t: number) {
    const g = this.fxG;
    g.clear();
    const W = this.info?.gridW ?? 64;
    for (let i = 0; i < wet.length; i++) {
      const w = wet[i];
      if (w < 60) continue;
      const x = (i % W) * 64 + 32;
      const y = Math.floor(i / W) * 64 + 32;
      g.circle(x, y, 22 + (w / 255) * 16).fill({ color: 0x2f63b8, alpha: (w / 255) * 0.07 });
    }
    for (let i = 0; i < heat.length; i++) {
      const h = heat[i];
      if (h < 30) continue;
      const x = (i % W) * 64 + 32;
      const y = Math.floor(i / W) * 64 + 32;
      const flick = 0.75 + 0.25 * Math.sin(t * 13 + i * 1.7);
      const r = (14 + (h / 255) * 30) * flick;
      g.circle(x, y - 6 * flick, r).fill({ color: h > 140 ? 0xffa22e : 0xe8552a, alpha: Math.min(0.6, (h / 255) * 0.75) });
      if (h > 120) g.circle(x + Math.sin(t * 9 + i) * 8, y - 18 * flick, r * 0.45).fill({ color: 0xffe08a, alpha: 0.6 });
    }
  }

  setTool(t: "draw" | "erase") {
    this.tool = t;
    this.app.canvas.style.cursor = t === "erase" ? "cell" : "crosshair";
  }

  pause(p: boolean) {
    this.sim.pause(p);
  }
}

export { KIND_AS_READ };
