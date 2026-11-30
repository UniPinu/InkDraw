/// <reference lib="webworker" />
// Runs ink-core (WASM) off the main thread at a fixed 60 Hz, so drawing and
// rendering never stutter. The first minutes of play need no server at all.

import wasmUrl from "../wasm/ink_core.wasm?url";
import type { FromWorker, ToWorker } from "./protocol";

interface Exports {
  memory: WebAssembly.Memory;
  ink_alloc(len: number): number;
  ink_free(ptr: number, len: number): void;
  ink_out_ptr(): number;
  ink_out_len(): number;
  ink_world_new(seed: number): number;
  ink_read(ptr: number, len: number): number;
  ink_spawn(ptr: number, len: number, kind: number): number;
  ink_spawn_recipe(sptr: number, slen: number, rptr: number, rlen: number): number;
  ink_erase(x: number, y: number): number;
  ink_step(n: number): void;
  ink_state_hash(): bigint;
  ink_snapshot(): number;
  ink_snapshot_ptr(): number;
  ink_heat_ptr(): number;
  ink_wet_ptr(): number;
  ink_events(): number;
  ink_golden(ticks: number): bigint;
  ink_log_export(): number;
  ink_load_log(ptr: number, len: number): number;
  ink_fast_forward(tick: number): void;
  ink_restore_page(): number;
  ink_duel_setup(seed: number, as: number, asl: number, ar: number, arl: number, bs: number, bsl: number, br: number, brl: number): number;
  ink_duel_status(): number;
  ink_feed(): number;
  ink_tick(): number;
}

const scope = self as unknown as DedicatedWorkerGlobalScope;
const TICK_MS = 1000 / 60;
const decoder = new TextDecoder();
let ex: Exports | null = null;
let exLoading: Promise<Exports> | null = null;
let gridCells = 0;
let paused = false;
/** Clip playback: loop the window [start, end) of a log. */
let clip: { log: ArrayBuffer; start: number; end: number } | null = null;
let duelRunning = false;
let last = 0;
let acc = 0;

function post(msg: FromWorker, transfer: Transferable[] = []) {
  scope.postMessage(msg, transfer);
}

function outString(len: number): string {
  if (!ex || len === 0) return "";
  return decoder.decode(new Uint8Array(ex.memory.buffer, ex.ink_out_ptr(), len));
}

function withInput<T>(bytes: ArrayBuffer, f: (ptr: number, len: number) => T): T {
  const e = ex!;
  const len = bytes.byteLength;
  const ptr = e.ink_alloc(len);
  new Uint8Array(e.memory.buffer, ptr, len).set(new Uint8Array(bytes));
  try {
    return f(ptr, len);
  } finally {
    e.ink_free(ptr, len);
  }
}

const hex = (v: bigint) => BigInt.asUintN(64, v).toString(16).padStart(16, "0");

async function load(): Promise<Exports> {
  const res = await fetch(wasmUrl);
  let mod: WebAssembly.WebAssemblyInstantiatedSource;
  try {
    mod = await WebAssembly.instantiateStreaming(res.clone(), {});
  } catch {
    mod = await WebAssembly.instantiate(await res.arrayBuffer(), {});
  }
  return mod.instance.exports as unknown as Exports;
}

function ready(len: number) {
  const info = JSON.parse(outString(len));
  if (info.error) {
    post({ t: "error", message: info.error });
    return false;
  }
  gridCells = info.gridW * info.gridH;
  post({ t: "ready", info });
  return true;
}

function newWorld(seed: number) {
  clip = null;
  duelRunning = false;
  ready(ex!.ink_world_new(seed));
}

function startClip() {
  const e = ex!;
  const c = clip!;
  if (!ready(withInput(c.log, (p, l) => e.ink_load_log(p, l)))) {
    clip = null;
    return;
  }
  e.ink_fast_forward(c.start);
}

function frame() {
  const e = ex!;
  const n = e.ink_snapshot();
  const snap = new Float32Array(e.memory.buffer, e.ink_snapshot_ptr(), n).slice();
  const heat = new Uint8Array(e.memory.buffer, e.ink_heat_ptr(), gridCells).slice();
  const wet = new Uint8Array(e.memory.buffer, e.ink_wet_ptr(), gridCells).slice();
  const evLen = e.ink_events();
  const events = evLen > 2 ? JSON.parse(outString(evLen)) : [];
  const fLen = e.ink_feed();
  const spawned = fLen > 2 ? JSON.parse(outString(fLen)) : [];
  post({ t: "frame", snap, heat, wet, hash: hex(e.ink_state_hash()), events, spawned }, [snap.buffer, heat.buffer, wet.buffer]);
  if (duelRunning) {
    const st = JSON.parse(outString(e.ink_duel_status()));
    if (st.done) {
      duelRunning = false;
      paused = true;
      post({ t: "duelDone", result: st });
    }
  }
  if (clip && e.ink_tick() >= clip.end) startClip();
}

function loop() {
  const now = performance.now();
  if (ex && !paused) {
    acc += now - last;
    let ticks = 0;
    while (acc >= TICK_MS && ticks < 4) {
      acc -= TICK_MS;
      ticks++;
    }
    if (acc > TICK_MS * 4) acc = 0; // fell behind (tab hidden): drop time, never spiral
    if (ticks > 0) {
      ex.ink_step(ticks);
      frame();
    }
  }
  last = now;
  setTimeout(loop, 4);
}

scope.onmessage = async (ev: MessageEvent<ToWorker>) => {
  const m = ev.data;
  try {
    // Every message waits for the module, so nothing sent during loading is
    // lost; continuations on one promise run in the order they were queued.
    ex = await (exLoading ??= load());
    if (m.t === "init") {
      newWorld(m.seed);
      if (last === 0) {
        last = performance.now();
        loop();
      }
      frame();
      return;
    }
    switch (m.t) {
      case "read": {
        const len = withInput(m.strokes, (p, l) => ex!.ink_read(p, l));
        post({ t: "read", rid: m.rid, result: len ? JSON.parse(outString(len)) : null });
        break;
      }
      case "spawn": {
        const len = withInput(m.strokes, (p, l) => ex!.ink_spawn(p, l, m.kind));
        post({ t: "spawn", rid: m.rid, result: JSON.parse(outString(len)) });
        break;
      }
      case "spawnRecipe": {
        const len = withInput(m.strokes, (sp, sl) => withInput(m.recipe, (rp, rl) => ex!.ink_spawn_recipe(sp, sl, rp, rl)));
        post({ t: "spawn", rid: m.rid, result: JSON.parse(outString(len)) });
        break;
      }
      case "erase":
        post({ t: "erase", rid: m.rid, id: ex.ink_erase(m.x, m.y) });
        break;
      case "golden": {
        const t0 = performance.now();
        const h = ex.ink_golden(m.ticks);
        post({ t: "golden", rid: m.rid, hash: hex(h), ms: performance.now() - t0 });
        break;
      }
      case "pause":
        paused = m.paused;
        break;
      case "logExport": {
        const len = ex.ink_log_export();
        const log = new Uint8Array(ex.memory.buffer, ex.ink_out_ptr(), len).slice().buffer;
        post({ t: "logExport", rid: m.rid, log, tick: ex.ink_tick() }, [log]);
        break;
      }
      case "loadLog":
        duelRunning = false;
        clip = { log: m.log, start: m.start, end: m.end };
        paused = false;
        startClip();
        frame();
        break;
      case "duel": {
        clip = null;
        const e = ex;
        const len = withInput(m.a[0], (as, asl) =>
          withInput(m.a[1], (ar, arl) => withInput(m.b[0], (bs, bsl) => withInput(m.b[1], (br, brl) => e.ink_duel_setup(m.seed, as, asl, ar, arl, bs, bsl, br, brl)))),
        );
        if (ready(len)) {
          duelRunning = true;
          paused = false;
          frame();
        }
        break;
      }
      case "restorePage": {
        clip = null;
        duelRunning = false;
        paused = false;
        const len = ex.ink_restore_page();
        if (len) ready(len);
        frame();
        break;
      }
    }
  } catch (err) {
    post({ t: "error", message: String(err) });
  }
};
