# Inkwild

Draw something and it comes alive. This repository builds the game described in
[the build plan](./Inkwild%20—%20Build%20Plan%20and%20Technical%20Architecture.md):
a deterministic Rust simulation compiled to WebAssembly under a TypeScript +
PixiJS client, with Rust servers behind it.

## Run it

Requires Rust (with `wasm32-unknown-unknown`), Node 22+, pnpm and, for the
servers, PostgreSQL (the dev script runs a private cluster; no Docker needed).

```powershell
rustup target add wasm32-unknown-unknown
pnpm install
pnpm dev
```

That's the whole game offline at http://localhost:5178. For everything else, start
these in separate terminals:

```powershell
pnpm db
```

```powershell
$env:DATABASE_URL="postgres://inkwild@127.0.0.1:54329/inkwild"; $env:INK_ADMIN_TOKEN="dev-only-admin-token-0123456789"; pnpm dev:api
```

```powershell
$env:INK_API_URL="http://localhost:8787"; pnpm dev:room
```

```powershell
$env:DATABASE_URL="postgres://inkwild@127.0.0.1:54329/inkwild"; pnpm dev:worker
```

```powershell
pnpm dev:admin
```

Set `ANTHROPIC_API_KEY` for `ink-api` and `ink-worker` to turn on the Claude
vision Reader, the Guardian, and model-written chronicles and Page proposals.
Without it everything still runs: the Reader is on-device, the Guardian is off,
and the worker writes from templates.

| Command | What it does |
| --- | --- |
| `pnpm test` | All Rust tests, a WASM rebuild, the native-vs-WASM determinism check, and TypeScript type-checks |
| `pnpm determinism` | Golden session natively and in WASM (Node); fails if the hashes differ |
| `node scripts/determinism-browsers.mjs` | The same in Chromium, Firefox and WebKit (needs Playwright browsers) |
| `pnpm bench` | ms per tick on a crowded Page (budget 4 ms) |
| `cargo run --release -p ink-sim -- rooms` | Spike S3: four-player rooms per CPU core (pass: 8) |
| `pnpm build` then `pnpm budgets` | Production build and the 5 MB door budget |
| `pnpm steam:smoke` | Boots the Steam shell (Electron) against the build and checks the core loads |

Set `DATABASE_URL` when running `cargo test` to include the PostgreSQL tests:
the first-discovery race, migrations and the worker.

## What's here

```text
crates/
  ink-geom/    quantization, canonical hash, integer ink cost, geometry summary, wire format
  ink-reader/  on-device Reader; assignment validation; binary recipe format; species names
  ink-core/    deterministic simulation (Rapier 2D, enhanced determinism): puppets and physics objects,
               ink chemistry, per-player ink, input logs and replays, the duel arena
  ink-wasm/    C-ABI WASM facade for the client's Web Worker
  ink-proto/   binary room protocol (golden byte vectors; TypeScript mirror in the client)
  ink-api/     modular monolith (axum, sqlx/PostgreSQL): Reader + Guardian, identity, Lexicon,
               duels + ladder, clips, moderation, Pages + votes, the Titan
  ink-room/    server-authoritative rooms for up to four players plus spectators (WebSocket; Agones-ready)
  ink-worker/  PostgreSQL job queue: Chronicler, Director, Titan
  ink-sim/     headless runner: golden replays, traces, bench, rooms-per-core
apps/
  client/       PixiJS v8 + React + Zustand; also the stream overlay (?overlay=CODE)
  admin/        moderation console: review queue, drafts approval, audit log
  shell-steam/  Electron + steamworks.js
  shell-mobile/ Capacitor (iOS, Android)
data/          inks.toml, marks.toml, blocklist/
infra/         Dockerfile, Helm chart (Agones Fleet), Terraform (AWS + Cloudflare R2)
.github/       CI: tests with PostgreSQL, determinism matrix, budgets, Steam smoke, cargo-deny, pnpm audit
```

### How the pieces meet the plan

- **The door is a link.** Everything a first visit loads is ~0.9 MB compressed
  (budget 5 MB), and the first minutes need no server: the core runs in a Web
  Worker.
- **Determinism.** Fixed 60 Hz tick, one seeded PRNG, ordered collections,
  `libm` trig, integer economics, a state hash every tick. The golden session
  hashes identically natively and in WASM (Node and the browser); duels and
  clips rely on it, and the client checks its duel replay against the server's
  hash.
- **Objects are physics, creatures are puppets.** Rigid bodies and joint chains
  for objects; one controlled body per creature, with the player's strokes
  animated per Mark.
- **The Reader.** An instant on-device guess; then, when the API has a key,
  Claude (`claude-opus-5-5`, structured outputs, server-side refusal
  fallbacks) reads two server renders of the strokes in parallel with the
  Guardian. Readings are validated against the geometry and stored immutably by
  (canonical hash, reader version). Unsure readings give the player a one-tap
  choice.
- **Server authority.** Rooms fetch recipes from the Reader by hash, recompute
  ink cost, and charge each player's own ink. Duels and ladder results come only
  from the server's own simulation. Exactly one player wins each First
  Discovery (an insert-if-absent on the species signature).
- **People stay in the loop.** Guardian blocks and player reports go to a review
  queue. Moderators' decisions override the Guardian and are written to an
  audit log. The Director's Page manifests and the Chronicler's prose are drafts
  until a person approves them. Chronicle sentences that cite a name or number
  not in the fact table are dropped.

## Environment

| Variable | Used by | Purpose |
| --- | --- | --- |
| `DATABASE_URL` | api, worker | PostgreSQL (api falls back to an in-memory store) |
| `ANTHROPIC_API_KEY` | api, worker | Vision Reader, Guardian, Chronicler and Director prose |
| `INK_READER_MODEL`, `INK_WRITER_MODEL` | api, worker | Override `claude-opus-5-5` |
| `INK_TOKEN_SECRET` | api | 32+ chars; signs access tokens (random per process if unset) |
| `INK_ADMIN_TOKEN` | api | 24+ chars; enables the moderation routes |
| `INK_API_URL` | room | The Reader service rooms take recipes from |
| `VITE_INK_API`, `VITE_INK_ROOM` | client, admin | Service URLs for production builds |
| `STEAM_APP_ID` | shell-steam | Steamworks app id |

## Not built yet

These parts of the plan are still to do, roughly in roadmap order:

- **Transport and offline play:** WebTransport (rooms speak WebSocket today; the
  protocol is transport-independent), snapshot delta compression, and server
  re-simulation of offline sessions for rewards.
- **Accounts:** platform sign-in (passkeys, Apple, Google, Steam) and age
  assurance. Accounts are guests today.
- **Economy and progression:** the Studio (kept creatures, ink producers, offline
  growth), the Market, Commerce (RevenueCat, Steam, Stripe receipts and
  entitlements), and party services.
- **Reader distillation (`ml/`):** a training set from Quick, Draw! and stored
  vision readings, and an ONNX on-device model.
- **The Titan in rooms:** the weekly boss drawing is composited and read, but
  rooms don't spawn it yet.
- **Game content:** water volumes, yellow ink, audio, and the paper-grain ink
  shader.
- **Phones and clips:** a portrait camera for phones, and WebCodecs video export
  of clips.
- **Unverified here:** CI (written, never run on GitHub), the Terraform and Helm
  files (never planned or applied), and the iOS and Android builds (configured,
  never built: no Xcode or Android SDK on this machine). The Claude paths are
  tested against a mock of the Messages API; a live call has not been made.
