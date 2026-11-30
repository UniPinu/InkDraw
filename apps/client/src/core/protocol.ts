// Messages between the main thread and the simulation worker.

export type InkName = "graphite" | "red" | "blue" | "green" | "white";
export type KindName = "creature" | "rigid" | "rope" | "boulder";
export type MarkName = "body" | "head" | "eye" | "leg" | "wing" | "tail" | "spike";

export const KIND_CODES: Record<KindName, number> = { creature: 0, rigid: 1, rope: 2, boulder: 3 };
export const KIND_BY_CODE: KindName[] = ["creature", "rigid", "rope", "boulder"];
export const KIND_AS_READ = 255;

export interface InitInfo {
  seed: number;
  mode: "page" | "arena";
  coreVersion: string;
  readerVersion: number;
  balanceHash: string;
  gridW: number;
  gridH: number;
  pageBudget: number;
  canvasCap: number;
  inkCost: number[];
  terrain: [number, number][];
}

export interface Mark {
  kind: MarkName;
  strokes: number[];
  anchor: [number, number];
  tip: [number, number];
  parent: number | null;
  size: number;
}

export interface Recipe {
  readerVersion: number;
  kind: KindName;
  confidence: number;
  facing: 1 | -1;
  ink: InkName;
  hash: string;
  signature: string;
  species: string;
  marks: Mark[];
}

export interface ReadResult {
  cost: number;
  recipe: Recipe;
}

export type SpawnResult =
  | { ok: true; id: number; cost: number; origin: [number, number]; recipe: Recipe }
  | { ok: false; error: "not_enough_ink" | "over_canvas_cap" | "empty" | string; need?: number; have?: number; cap?: number };

export type GameEvent =
  | { type: "spawn"; id: number; kind: KindName; species: string; signature: string }
  | { type: "bite"; by: number; target: number; damage: number }
  | { type: "ignite" | "extinguish"; id: number }
  | { type: "faded" | "burned" | "erased"; id: number; species: string };

/** A drawing that entered the world from a replay or duel. */
export interface FeedItem {
  id: number;
  owner: number;
  origin: [number, number];
  recipe: Recipe;
  strokes: { ink: number; pts: number[] }[];
}

export interface DuelOutcome {
  done: true;
  winner: 0 | 1 | null;
  ticks: number;
  hash: string;
  hp: [number, number];
}

export type ToWorker =
  | { t: "init"; seed: number }
  | { t: "read"; rid: number; strokes: ArrayBuffer }
  | { t: "spawn"; rid: number; strokes: ArrayBuffer; kind: number }
  | { t: "spawnRecipe"; rid: number; strokes: ArrayBuffer; recipe: ArrayBuffer }
  | { t: "erase"; rid: number; x: number; y: number }
  | { t: "golden"; rid: number; ticks: number }
  | { t: "logExport"; rid: number }
  | { t: "loadLog"; log: ArrayBuffer; start: number; end: number }
  | { t: "duel"; seed: number; a: [ArrayBuffer, ArrayBuffer]; b: [ArrayBuffer, ArrayBuffer] }
  | { t: "restorePage" }
  | { t: "pause"; paused: boolean };

export type FromWorker =
  | { t: "ready"; info: InitInfo }
  | { t: "read"; rid: number; result: ReadResult | null }
  | { t: "spawn"; rid: number; result: SpawnResult }
  | { t: "erase"; rid: number; id: number }
  | { t: "golden"; rid: number; hash: string; ms: number }
  | { t: "frame"; snap: Float32Array; heat: Uint8Array; wet: Uint8Array; hash: string; events: GameEvent[]; spawned: FeedItem[] }
  | { t: "logExport"; rid: number; log: ArrayBuffer; tick: number }
  | { t: "duelDone"; result: DuelOutcome }
  | { t: "error"; message: string };
