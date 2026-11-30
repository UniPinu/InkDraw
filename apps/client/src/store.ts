import { create } from "zustand";
import type { Book, CurrentPage, DuelResponse, Profile, Studio, WorldSpecies } from "./core/api";
import type { DuelOutcome, InitInfo, InkName, KindName, ReadResult } from "./core/protocol";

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
const NAME_KEY = "inkwild.name";

export interface DuelState {
  phase: "drawing" | "sending" | "fighting" | "done";
  endsAt: number;
  info: DuelResponse | null;
  outcome: DuelOutcome | null;
}

export interface Crew {
  code: string;
  me: number;
  status: "connecting" | "in" | "closed";
  players: { id: number; name: string; connected: boolean }[];
  error?: string;
}

function loadName(): string {
  try {
    const n = localStorage.getItem(NAME_KEY);
    if (n) return n;
  } catch {
    /* storage blocked */
  }
  const name = `Inker ${Math.floor(1000 + Math.random() * 9000)}`;
  saveName(name);
  return name;
}

export function saveName(n: string) {
  try {
    localStorage.setItem(NAME_KEY, n);
  } catch {
    /* storage blocked */
  }
}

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
  crew: Crew | null;
  duel: DuelState | null;
  session: boolean;
  profile: Profile | null;
  world: WorldSpecies[] | null;
  lexTab: "mine" | "world";
  showPage: boolean;
  showStudio: boolean;
  studio: Studio | null;
  market: Book | null;
  marketInk: string;
  page: CurrentPage | null;
  clip: { id: string } | null;
  showCrew: boolean;
  playerName: string;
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
  crew: null,
  duel: null,
  session: false,
  profile: null,
  world: null,
  lexTab: "mine",
  showPage: false,
  showStudio: false,
  studio: null,
  market: null,
  marketInk: "red",
  page: null,
  clip: null,
  showCrew: false,
  playerName: loadName(),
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
