import { create } from "zustand";
import type { InitInfo, InkName, KindName, ReadResult } from "./core/protocol";

export interface LexEntry {
  signature: string;
  species: string;
  kind: KindName;
  ink: InkName;
  marks: string;
  first: string;
  count: number;
}

export interface Toast {
  id: number;
  text: string;
  tone: "info" | "good" | "warn";
}

const LEX_KEY = "inkwild.lexicon.v1";

function loadLexicon(): LexEntry[] {
  try {
    const raw = localStorage.getItem(LEX_KEY);
    return raw ? (JSON.parse(raw) as LexEntry[]) : [];
  } catch {
    return [];
  }
}

function saveLexicon(l: LexEntry[]) {
  try {
    localStorage.setItem(LEX_KEY, JSON.stringify(l));
  } catch {
    /* private mode or blocked storage: the Lexicon just won't persist */
  }
}

interface UI {
  info: InitInfo | null;
  ink: number;
  tool: "draw" | "erase";
  pendingCount: number;
  pendingCost: number;
  inkLeft: number;
  reading: ReadResult | null;
  readingSource: string;
  needsChoice: boolean;
  api: { online: boolean; reader: string; model: string | null } | null;
  drying: boolean;
  dryProgress: number;
  override: KindName | null;
  lexicon: LexEntry[];
  showLexicon: boolean;
  toasts: Toast[];
  stats: { tick: number; hash: string; fps: number; entities: number };
  hasDrawn: boolean;
  golden: { hash: string; ms: number; ok: boolean } | null;
  set: (p: Partial<UI>) => void;
  toast: (text: string, tone?: Toast["tone"]) => void;
  discover: (e: Omit<LexEntry, "first" | "count">) => boolean;
}

let toastId = 1;

export const useUI = create<UI>((set, get) => ({
  info: null,
  ink: 0,
  tool: "draw",
  pendingCount: 0,
  pendingCost: 0,
  inkLeft: 0,
  reading: null,
  readingSource: "on-device",
  needsChoice: false,
  api: null,
  drying: false,
  dryProgress: 0,
  override: null,
  lexicon: loadLexicon(),
  showLexicon: false,
  toasts: [],
  stats: { tick: 0, hash: "", fps: 0, entities: 0 },
  hasDrawn: false,
  golden: null,
  set: (p) => set(p),
  toast: (text, tone = "info") => {
    const id = toastId++;
    set({ toasts: [...get().toasts.slice(-3), { id, text, tone }] });
    setTimeout(() => set({ toasts: get().toasts.filter((t) => t.id !== id) }), 3800);
  },
  /** Record a species; returns true on a first discovery. */
  discover: (e) => {
    const lex = get().lexicon;
    const found = lex.find((l) => l.signature === e.signature);
    const next = found
      ? lex.map((l) => (l.signature === e.signature ? { ...l, count: l.count + 1 } : l))
      : [{ ...e, first: new Date().toISOString(), count: 1 }, ...lex];
    set({ lexicon: next });
    saveLexicon(next);
    return !found;
  },
}));
