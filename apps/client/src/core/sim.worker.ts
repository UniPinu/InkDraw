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
}

const scope = self as unknown as DedicatedWorkerGlobalScope;
const TICK_MS = 1000 / 60;
const decoder = new TextDecoder();
let ex: Exports | null = null;
let gridCells = 0;
let paused = false;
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

function newWorld(seed: number) {
  const e = ex!;
  const info = JSON.parse(outString(e.ink_world_new(seed)));
  gridCells = info.gridW * info.gridH;
  post({ t: "ready", info });
}

function frame() {
  const e = ex!;
  const n = e.ink_snapshot();
  const snap = new Float32Array(e.memory.buffer, e.ink_snapshot_ptr(), n).slice();
  const heat = new Uint8Array(e.memory.buffer, e.ink_heat_ptr(), gridCells).slice();
  const wet = new Uint8Array(e.memory.buffer, e.ink_wet_ptr(), gridCells).slice();
  const evLen = e.ink_events();
  const events = evLen > 2 ? JSON.parse(outString(evLen)) : [];
  post({ t: "frame", snap, heat, wet, hash: hex(e.ink_state_hash()), events }, [snap.buffer, heat.buffer, wet.buffer]);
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
    if (m.t === "init") {
      if (!ex) ex = await load();
      newWorld(m.seed);
      if (last === 0) {
        last = performance.now();
        loop();
      }
      frame();
      return;
    }
    if (!ex) return;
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
    }
  } catch (err) {
    post({ t: "error", message: String(err) });
  }
};
