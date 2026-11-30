# Inkwild Zero

Draw something and it comes alive. This is the first playable build from
[the build plan](./Inkwild%20—%20Build%20Plan%20and%20Technical%20Architecture.md): the
"Inkwild Zero, weeks 1–2" milestone. Strokes render as ink in the browser, the Reader turns
them into a recipe, and the drawing comes back as a creature that walks, entirely offline in
the browser.

## Run it

Requires Rust (with the `wasm32-unknown-unknown` target), Node 22+ and pnpm.

```powershell
rustup target add wasm32-unknown-unknown
pnpm install
pnpm dev          # builds the WASM core, then serves the client at http://localhost:5178
```

Other commands:

| Command | What it does |
| --- | --- |
| `pnpm test` | All Rust tests, a WASM rebuild, the native-vs-WASM determinism check, and a TypeScript type-check |
| `pnpm determinism` | Runs the golden session natively and in WASM (Node) and fails if the hashes differ |
| `pnpm bench` | Ticks a crowded Page (40 creatures, ~200 bodies) and reports ms per tick against the 4 ms budget |
| `pnpm build` | Production build in `apps/client/dist` |
| `cargo run -p ink-sim -- trace 3600 600` | Prints the state hash every 600 ticks, for finding where two builds drift |

Share a Page with `?page=<id>`: the terrain is generated from that seed.

## How to play

- **Creatures:** a closed shape is a body. Lines going down from it are **legs**, up are
  **wings**, sideways are **tails**, a small closed shape or dot inside is an **eye**, a zigzag
  is a **spike** that bites, and a second closed shape touching the body is a **head**.
- **Objects:** one straight line is a **plank** (a rigid body), a curvy line is a **rope** (a
  jointed chain that pins to whatever its ends touch, so it can bridge the chasm), and a lone
  closed shape is a **boulder**.
- **Inks:** graphite is dense; red is hot and sets green alight; blue is wet and puts fires
  out; green is light but burns; white floats. Each ink has its own line texture as well as its
  own colour.
- While a drawing dries (1.5 s), the reading card shows what the Reader saw. If it's wrong, tap
  a different kind (creature, rigid, rope or boulder) before it sets.
- Keys: <kbd>Enter</kbd> brings to life, <kbd>Ctrl</kbd>+<kbd>Z</kbd> undoes a stroke,
  <kbd>Esc</kbd> clears, <kbd>1</kbd>–<kbd>5</kbd> pick an ink, <kbd>E</kbd>/<kbd>D</kbd> switch
  between the eraser and drawing.

## What's here

```text
crates/
  ink-geom/    quantization (i16, 4096 grid), RDP, canonical hash, integer ink cost, geometry summary, wire format
  ink-reader/  the on-device Reader: strokes -> recipe (Marks, anchors, facing, confidence), species names
  ink-core/    deterministic simulation: Rapier 2D (enhanced-determinism), puppets, objects, ink chemistry, state hash
               build.rs compiles data/*.toml into constants
  ink-wasm/    C-ABI WASM facade (no bindgen glue) loaded by the client's worker
  ink-sim/     headless runner: golden replays, per-tick traces, benchmark, Reader CLI
apps/client/   Vite + React + Zustand menus over a PixiJS v8 canvas; ink-core runs in a Web Worker
data/          inks.toml, marks.toml: every balance number
scripts/       copy-wasm.mjs (records the native golden hash), determinism.mjs
```

Plan rules this build follows:

- **Determinism:** fixed 60 Hz tick, one seeded PRNG in the world, `BTreeMap` only, `libm`
  for trig, integer ink and HP, a 64-bit state hash every tick. The golden session hashes
  identically natively (x86-64 Windows) and in WASM (Node and the browser). The client's
  **Check determinism** button replays it in the browser and compares the result with the
  native hash recorded at build time.
- **Objects are physics, creatures are puppets.** Planks, ropes and boulders are Rapier bodies
  and joint chains. A creature is one rotation-locked body driven by a utility AI (wander,
  rest, fly, chase, flee). Its own strokes are animated per Mark on bone pivots: legs swing in
  alternating phase, wings flap, tails sway, eyes blink, spikes bite.
- **The server never trusts the client:** `World::spawn` recomputes ink cost from the strokes
  and enforces the budget and the canvas cap (D3).
- **Ink chemistry:** a 64×36 integer grid of heat and wetness updated by cellular-automaton
  rules.
- **Budgets:** the door is about 0.9 MB gzipped including WASM (budget 5 MB). The bench runs
  about 0.2 ms per tick on a desktop CPU (budget 4 ms on a 2021 phone).

## Not in this build (later milestones in the plan)

- The Claude vision Reader, its cache and the Guardian. The recipe schema is ready for them;
  today the on-device geometric Reader is the only reader.
- ink-api, ink-room, ink-worker, and multiplayer over WebTransport.
- Accounts and the global Lexicon. The Lexicon is local to the browser for now.
- Market, Duels, Pages and votes.
- Capacitor and Electron shells, audio, and the paper-grain ink shader. Ink is drawn with
  anti-aliased vector strokes for now.
- Water volumes and yellow ink.
- A portrait camera for phones. In portrait the page is letterboxed and a hint asks the
  player to turn the phone sideways.
