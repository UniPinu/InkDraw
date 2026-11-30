// Main-thread handle on the simulation worker.

import type { DuelOutcome, FeedItem, FromWorker, GameEvent, InitInfo, ReadResult, SpawnResult, ToWorker } from "./protocol";

export interface Frame {
  snap: Float32Array;
  heat: Uint8Array;
  wet: Uint8Array;
  hash: string;
}

type Pending = (m: FromWorker) => void;

export class Sim {
  private worker: Worker;
  private rid = 1;
  private pending = new Map<number, Pending>();
  latest: Frame | null = null;
  onReady: (info: InitInfo) => void = () => {};
  onEvents: (ev: GameEvent[]) => void = () => {};
  onError: (msg: string) => void = () => {};
  onSpawned: (items: FeedItem[]) => void = () => {};
  onDuelDone: (r: DuelOutcome) => void = () => {};

  constructor() {
    this.worker = new Worker(new URL("./sim.worker.ts", import.meta.url), { type: "module" });
    this.worker.onmessage = (e: MessageEvent<FromWorker>) => this.handle(e.data);
  }

  private handle(m: FromWorker) {
    switch (m.t) {
      case "ready":
        this.latest = null;
        this.onReady(m.info);
        return;
      case "frame":
        this.latest = { snap: m.snap, heat: m.heat, wet: m.wet, hash: m.hash };
        if (m.spawned.length) this.onSpawned(m.spawned);
        if (m.events.length) this.onEvents(m.events);
        return;
      case "duelDone":
        this.onDuelDone(m.result);
        return;
      case "error":
        this.onError(m.message);
        return;
      default: {
        const p = this.pending.get(m.rid);
        if (p) {
          this.pending.delete(m.rid);
          p(m);
        }
      }
    }
  }

  private send(m: ToWorker, transfer: Transferable[] = []) {
    this.worker.postMessage(m, transfer);
  }

  private request<T>(build: (rid: number) => [ToWorker, Transferable[]], pick: (m: FromWorker) => T): Promise<T> {
    const rid = this.rid++;
    return new Promise((resolve) => {
      this.pending.set(rid, (m) => resolve(pick(m)));
      const [msg, tr] = build(rid);
      this.send(msg, tr);
    });
  }

  init(seed: number) {
    this.send({ t: "init", seed });
  }

  read(strokes: ArrayBuffer): Promise<ReadResult | null> {
    return this.request((rid) => [{ t: "read", rid, strokes }, [strokes]], (m) => (m.t === "read" ? m.result : null));
  }

  spawn(strokes: ArrayBuffer, kind: number): Promise<SpawnResult> {
    return this.request(
      (rid) => [{ t: "spawn", rid, strokes, kind }, [strokes]],
      (m) => (m.t === "spawn" ? m.result : { ok: false, error: "bad_reply" }),
    );
  }

  spawnRecipe(strokes: ArrayBuffer, recipe: ArrayBuffer): Promise<SpawnResult> {
    return this.request(
      (rid) => [{ t: "spawnRecipe", rid, strokes, recipe }, [strokes, recipe]],
      (m) => (m.t === "spawn" ? m.result : { ok: false, error: "bad_reply" }),
    );
  }

  erase(x: number, y: number): Promise<number> {
    return this.request((rid) => [{ t: "erase", rid, x, y }, []], (m) => (m.t === "erase" ? m.id : 0));
  }

  golden(ticks: number): Promise<{ hash: string; ms: number }> {
    return this.request((rid) => [{ t: "golden", rid, ticks }, []], (m) => (m.t === "golden" ? { hash: m.hash, ms: m.ms } : { hash: "", ms: 0 }));
  }

  exportLog(): Promise<{ log: ArrayBuffer; tick: number }> {
    return this.request((rid) => [{ t: "logExport", rid }, []], (m) => (m.t === "logExport" ? { log: m.log, tick: m.tick } : { log: new ArrayBuffer(0), tick: 0 }));
  }

  loadLog(log: ArrayBuffer, start: number, end: number) {
    this.send({ t: "loadLog", log, start, end }, [log]);
  }

  duel(seed: number, a: [ArrayBuffer, ArrayBuffer], b: [ArrayBuffer, ArrayBuffer]) {
    this.send({ t: "duel", seed, a, b }, [...a, ...b]);
  }

  restorePage() {
    this.send({ t: "restorePage" });
  }

  pause(paused: boolean) {
    this.send({ t: "pause", paused });
  }

  dispose() {
    this.worker.terminate();
  }
}
