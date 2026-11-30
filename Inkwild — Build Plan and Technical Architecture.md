# Inkwild — Build Plan and Technical Architecture

Nov 30, 2026 · @Peter Tinning Moestrup

## Summary

Build Inkwild as one TypeScript web client (PixiJS for the game, React for menus) wrapped around a deterministic Rust simulation compiled to WebAssembly, with Rust servers behind it. The same client ships to the browser, to iOS and Android through Capacitor, and to Steam through Electron. Rust everywhere was the tempting answer; Rust where determinism and performance matter, TypeScript where iteration speed and reach matter, is the right one.

Three reasons this stack wins:

1. **The door is a link.** The design needs a drawing in the first 30 seconds with no install (decision D6). A web client delivers that from a shared clip or a stream overlay; native engines can't.
2. **One simulation, bit-identical everywhere.** Rapier's WebAssembly build is fully cross-platform deterministic: the same simulation hashes identically on different browsers, operating systems and processors ([Rapier docs](https://rapier.rs/docs/user_guides/javascript/determinism)). That gives server-verified rewards, lag-free duels and clips that replay exactly.
3. **AI agents can build and test all of it.** Every part is text, every system runs headless in CI, and the languages are ones coding agents write well. PixiJS even ships official skills that teach AI coding agents its current APIs ([PixiJS, June 2026](https://pixijs.com/blog/june-2026)).

| Layer | Choice |
| --- | --- |
| Simulation core | Rust, Rapier 2D (cross-platform deterministic build), compiled to WASM and native |
| Game rendering | PixiJS v8 (WebGPU with WebGL2 fallback) |
| Menus and UI | React + Vite, rendered as HTML over the game canvas |
| Platforms | Web (PWA), iOS and Android (Capacitor), Steam (Electron + steamworks.js) |
| Real-time servers | Rust room servers over WebTransport, WebSocket fallback |
| Backend | Rust modular monolith (axum, sqlx), Rust job worker |
| Data | PostgreSQL, Valkey, Cloudflare R2, ClickHouse |
| AI | Claude vision model as the Reader, distilled to an on-device model; LLM batch jobs for Director and Chronicler |
| Infrastructure | AWS (EKS + Agones for room fleets, Aurora PostgreSQL), Cloudflare at the edge |
| Build | GitHub monorepo, Cargo + pnpm workspaces, GitHub Actions, AI agent teams |

## What the design demands of the technology

Ten requirements come straight from the design's decisions; they decide the stack before any preference does.

| # | Requirement | From design decision | Technical consequence |
| --- | --- | --- | --- |
| T1 | A drawing comes alive within 30 s of tapping a link, no install | D6, D19 | The client must run in a browser, start in under 4 s on mid-range phones, and download under 5 MB |
| T2 | Drawings behave identically for everyone, forever | D1, D2 | Cross-platform deterministic simulation; recipes and rig building are pure functions of stored data |
| T3 | Duels are fair and clips replay exactly | D16, D19 | Determinism again: a fight is a function of two recipes and a seed |
| T4 | Ink spent and rewards earned can't be forged | D3, D15 | Server authority over the economy, or server re-simulation of client results |
| T5 | A drawing is read in at most 2 s at the 95th percentile | D2, G0 | AI Reader service with caching, plus an optimistic on-device guess |
| T6 | Runs on cheap phones at 60 fps with low input latency | D21 | 2D renderer on the GPU, simulation off the main thread, predicted pointer events |
| T7 | Up to 4 players per expedition, many creatures | D7, D14 | Small authoritative rooms; cheap per-room cost |
| T8 | Millions of creatures, species and trades persist | D8, D11, D15 | Strongly consistent database for discoveries and trades; blob storage for drawings |
| T9 | Weekly and seasonal content without a large content team | D12, D13, D17 | Batch pipelines (Director, Chronicler, Titan) with human approval before publish |
| T10 | Private by default, public by trust, 16+ voice | D23, D14 | Moderation pipeline, trust tiers, age assurance, reporting tools |

Two further constraints come from the build itself: AI agents write the code, so everything must be text, testable headless and reviewable as diffs; and one person directs it, so the system should have few deployables.

## Stack decision

The winner is a Rust simulation core under a TypeScript + PixiJS client. It is the only option that is strong on both of the requirements that can't be compromised: an instant web door (T1) and cross-platform determinism (T2, T3).

| Option | Instant web door (T1) | Determinism (T2, T3) | Cheap phones (T6) | Store services: IAP, push, sign-in | AI-buildability | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| **Rust core + TypeScript/PixiJS client** | Strong: a small web bundle is the native format | Strong: Rapier's deterministic WASM build runs the same everywhere | Good: GPU 2D rendering, simulation in a Web Worker | Strong: Capacitor and Electron plugin ecosystems | Strong: text, headless, well-known languages | **Chosen** |
| Rust + Bevy everywhere | Medium: works on the web, larger binaries | Strong with Rapier or Avian | Good | Weak: custom native glue for IAP and push | Medium: still 0.x, breaking releases about three times a year | Revisit for native clients after launch |
| Unity (with Unity MCP) + Rust plugin | Weak: heavy web builds, slow start | Weak by default: Unity's 2D physics is not deterministic across machines; the new low-level Box2D v3 API may change that but is new | Good | Strong | Medium: scenes and prefabs are fragile as text | Rejected |
| Godot 4 + godot-rust | Medium: web export works, native extensions on the web are less mature | Medium: possible via a Rapier plugin | Good | Medium | Medium | Rejected |
| TypeScript + Three.js | Strong | Strong (same Rust core) | Medium: 3D renderer for a 2D game | Strong | Strong | Rejected: PixiJS does 2D better with less |

Evidence behind the hard calls:

- **Determinism.** Unity's own support article says its 2D physics can be deterministic on the same machine but not across different machines ([Unity](https://support.unity.com/hc/en-us/articles/360015178512-Determinism-with-2D-Physics)). Rapier offers a cross-platform deterministic build for WASM and an `enhanced-determinism` feature for native Rust ([Rapier](https://rapier.rs/docs/user_guides/rust/determinism/)).
- **Bevy's pace.** Bevy shipped 0.18 in January 2026, 0.19 in June and 0.20 in October ([Bevy news](https://bevy.org/news/)). It is impressive and moving fast, which for a live game means migrations every few months. Using Rust for the core keeps the door open to a Bevy native client later without rewriting the game.
- **The web is ready.** WebGPU became Baseline in January 2026 and WebTransport followed in March 2026 when Safari 26.4 shipped it ([Utsubo, April 2026](https://www.utsubo.com/blog/frontier-web-apis-2026-production-ready)). PixiJS v8 renders through WebGPU and falls back to WebGL2 ([PixiJS](https://pixijs.com/blog/pixi-v8-launches)).

## Architecture overview

&#91;embedded content: system architecture · clients, edge, services, data, AI\]

Three deployables sit behind one client codebase, and the one piece of code they all share is the simulation core. Payments (RevenueCat, Steam, Stripe) and observability (Grafana, Sentry) attach to ink-api and are covered under infrastructure; the repository layout is in the section on how AI agents build it.

### One drawing, end to end

1. The player draws. The client quantizes the strokes, and the on-device model shows its guess as glyphs at once.
2. The strokes go through Cloudflare to ink-api, which checks the recipe cache and runs the Guardian. On a miss it asks the Claude vision model.
3. The recipe is stored immutably in PostgreSQL and the strokes in R2, both keyed by the canonical hash.
4. The client asks its room to place the drawing. ink-room recomputes the ink cost from the strokes and spawns the entity at a stated tick.
5. The client's WASM core and the room's native core build the same creature from strokes plus recipe, so every player sees the same thing.
6. Events stream to ClickHouse. When a Page ends, ink-worker picks trusted creatures to go wild in the next one.

## The simulation core

One Rust crate, `ink-core`, holds every game rule. It compiles to WASM for all clients and to native code for servers. If a rule isn't in the core, it isn't a rule.

### Determinism rules (enforced in CI)

- Fixed 60 Hz tick; no wall-clock reads; one seeded PRNG stored in the world state.
- Ordered collections only (`BTreeMap`, `IndexMap`), so iteration never depends on hash order.
- Rapier 2D with its cross-platform deterministic configuration; SIMD off in the deterministic build.
- Integers for anything economic: ink is counted in integer micro-units, XP in integers, prices in integers.
- Stroke coordinates quantized to a 4096-unit grid (`i16`) the moment a stroke is finished.
- A 64-bit state hash every tick. CI replays a library of golden sessions on x86 Linux, ARM macOS, and WASM in Chrome, Firefox and WebKit, and fails on any mismatch.

### Two kinds of drawn things

The most important technical decision in the core: **objects are physics, creatures are puppets.**

- **Objects** (planks, ropes, ladders, bowls, walls) become real rigid bodies and joint chains, because players expect a bridge to sag and a rope to swing.
- **Creatures** get one collision body driven by a character controller whose parameters come from their Marks (leg count sets speed and stability, wing area sets lift). Procedural animation then deforms the player's own strokes on a 2D bone rig: legs cycle, wings flap, tails sway.

Fully physical locomotion for arbitrary drawings (active ragdolls) is a research problem and would make "it works the way it looks" unreliable. Puppets make it reliable, cheap and deterministic.

### From strokes to a living thing

1. **`ink-geom`** quantizes and simplifies strokes, computes the canonical hash (the cache key for the Reader), the ink cost, the render mesh, and the collision polygons (stroke thickening, unions, convex decomposition).
2. **The Reader** (next section) returns a recipe: Marks, the stroke ids that form each one, attachment points, inks.
3. **The rig builder** turns strokes plus recipe into an entity: root body, bones and joints per Mark template, and ability parameters from Mark size and ink spent, with diminishing returns and the canvas cap (D3).
4. **Behaviour** is a utility AI. Each Mark contributes actions (walk to, fly to, bite, carry, dig, charm) and each sense contributes inputs. A creature's recipe is its genome: wild creatures need no hand-written behaviour.

### Ink chemistry

Elements run on a coarse integer grid layered over the physics world (heat, wetness, growth, charge), updated by cellular-automaton rules each tick: red raises heat, heat ignites green, blue extinguishes and fills water volumes, yellow conducts through wet cells, white adds buoyancy and wind, black multiplies density. Water is a height-field volume with buoyancy forces, not a particle fluid; that keeps it deterministic and cheap on phones.

### Data-driven balance

Every number lives in versioned data files (`marks.toml`, `inks.toml`, `mixtures.toml`, `xp.toml`) compiled into the core. A balance change, including one players vote for (D18), is a reviewed data diff with a new core version.

### Budgets and the headless runner

- Target: at most 4 ms per tick on a 2021 mid-range phone for one expedition region (about 150 dynamic bodies and 40 creatures); server rooms-per-core is measured in spike S3.
- `ink-sim`, a headless CLI, runs replays, bot crews and balance sweeps. Its first job: automatically check the design's rule that every obstacle type has at least three drawn solutions, by simulating Mark combinations against each obstacle.

## The Reader and the Guardian

The Reader is a cached, versioned pipeline. An on-device model guesses instantly, a Claude vision model confirms during the 1.5-second drying animation, and every confirmed reading becomes training data for the next on-device model.

### Reading a drawing

1. **On the device.** `ink-geom` (WASM) canonicalizes the strokes and computes the hash plus a geometry summary: closed shapes, connected components, junctions, stroke lengths. A small on-device model (ONNX Runtime Web, under 5 MB) proposes Marks in under 50 ms, shown at once as glyphs.
2. **Cache.** The strokes (2–10 KB) go to the Reader service, which looks up `(canonical hash, reader version)`. A hit returns the stored recipe.
3. **Guardian, in parallel.** A safety check runs on the rendered drawing. If it flags, nothing animates.
4. **Vision call.** The server renders two images from the strokes: the drawing as drawn, and an overlay with each stroke group numbered. It sends both, the geometry summary and the Mark vocabulary to a fast Claude vision model, and requires structured output: Marks with stroke ids, attachment parent, confidence, facing and ground contacts.
5. **Validate.** Schema checks, then geometry checks (wings attach to a body, legs reach a ground line). Low confidence goes to a larger model for a second opinion, or to the player as a one-tap choice.
6. **Store and build.** The recipe is stored immutably with its reader version. Client and server run the same rig builder on it, so behaviour is identical everywhere. Old creatures are never re-read when the Reader improves.

This mirrors how Infinite Craft keeps AI results consistent: each new result is saved, so the same input gives every player the same output ([Wikipedia](https://en.wikipedia.org/wiki/Infinite_Craft)).

| Stage | p95 budget |
| --- | --- |
| On-device guess | 50 ms |
| Upload and cache lookup | 200 ms |
| Vision call (measured in gate G0) | 1,500 ms |
| Validation and store | 50 ms |
| **Total** | **≤ 2,000 ms**; the drying animation covers 1,500 |

### The data flywheel

- **Bootstrap.** Quick, Draw! is 50 million drawings in 345 categories, stored as timestamped vectors under CC BY 4.0 ([TensorFlow Datasets](https://www.tensorflow.org/datasets/community_catalog/huggingface/quickdraw)). Offline, the vision model labels the parts of a few hundred thousand of them (animals, vehicles, tools) to pretrain the on-device model, with attribution.
- **Grow.** Every confirmed or corrected recipe is a labelled example. Retrain monthly; route a drawing to the vision model only when the on-device model is unsure.
- **Target.** By month six of the alpha, the vision model handles under half of all readings, which cuts cost and latency together.

### The Guardian

- **Every drawing** gets a fast image-safety classification before it animates (D23). Uncertain cases escalate to the vision model, then to people.
- **Public-bound drawings** (going wild, naming a species) also get an IP check: recognizable trademarked characters stay private.
- **Names** (species, creatures, crews) pass text moderation and per-language blocklists.
- **Voice** (16+ only) has in-call reporting; reports open a case for review.
- **People stay in the loop.** A moderation console in `apps/admin` holds a review queue, appeals and an audit log. Automated systems decide fast; humans decide what's contested.

## The client

One web client, three shells. The game canvas is PixiJS, menus are React rendered as HTML over it, and the simulation runs as WASM in a Web Worker so drawing and rendering never stutter.

### Threads

- **Main thread:** input, rendering, UI.
- **Worker:** `ink-core` for client prediction, the fully offline first ten minutes (the door needs no server), and replaying clips.
- **Transfer:** shared memory where the page is cross-origin isolated, compact snapshots by message otherwise.

### Drawing feels like ink

- Pointer Events with coalesced and predicted points keep the line under the finger within a frame; pressure and tilt for styluses; palm rejection; unlimited undo while drawing.
- Smoothing with a One-Euro filter and Catmull-Rom curves for display. The quantized raw stroke, not the smoothed one, is what the core and the Reader see.
- Ink renders as triangle-strip meshes with a shader for paper grain and edge bleed, plus a distinct line texture per ink for colour-blind players (D5).
- A live ink meter shows the budget and the canvas cap (D3).

### The look

A graphite paper world in parallax layers. Terrain is strokes, creatures are their drawers' strokes skinned to bones, and paper grain is a procedural shader. No generated art anywhere (D17). Adaptive quality drops effects before it drops frames. PixiJS falls back to WebGL2 where WebGPU is missing, which matters inside some in-app WebViews.

### Menus, audio, accessibility

- **UI:** React + Vite, Zustand for local state, TanStack Query for server data, ICU messages for translation.
- **Audio:** Web Audio with a small mixer. Each ink adds an instrument layer and each Mark has a sound (D22), from recorded or CC0 samples.
- **Accessibility:** screen-reader labels on all menus, scalable text, ink textures, haptics on mobile.

### Platforms

| Platform | Shell | Sign-in | Payments | Notes |
| --- | --- | --- | --- | --- |
| Web (PWA) | Browser | Email or passkey, Google, Apple | Stripe | The door: shared links, stream overlay, clips |
| iOS | Capacitor (WKWebView) | Sign in with Apple, Google | App Store IAP via RevenueCat | Push, share sheet, haptics |
| Android | Capacitor (WebView) | Google | Google Play billing via RevenueCat | Low-end device budgets apply |
| Steam (Windows, macOS, Linux, Steam Deck) | Electron + steamworks.js | Steam | Steam microtransactions | Achievements, overlay |

### Budgets (checked in CI)

| Budget | Target |
| --- | --- |
| Door download, compressed, including WASM | ≤ 5 MB |
| Time to first stroke on a mid-range Android over 4G | ≤ 4 s |
| Input-to-ink latency | ≤ 16 ms |
| Frame rate on a 2021 mid-range phone | 60 fps |
| Memory | ≤ 300 MB |

A nightly device-farm run (BrowserStack or Firebase Test Lab) covers low-end Android phones and older iPhones.

## Networking

Expeditions are server-authoritative rooms that run the same core as the client. Duels and clips need almost no live networking, because both are pure functions of recipes, inputs and a seed.

### Expedition rooms

- **Server:** `ink-room`, a Rust binary hosting many rooms per process. Each room ticks the native core at 60 Hz on a shared thread pool. CI proves the native core produces the same state hashes as the WASM build.
- **Client model:** your own avatar is predicted and reconciled; everything else is interpolated about 100 ms behind. Snapshots go out at 20 Hz, quantized and delta-compressed against the last one acknowledged. Target: at most 20 KB/s down per player.
- **Placing a drawing:** the client gets a drawing id and recipe from the Reader, then asks the room to place it. The room recomputes the ink cost from the strokes (never trusting the client), checks the budget, and spawns the entity at a stated tick for everyone. A local "drying" ghost covers the wait.
- **Reconnects:** a dropped player's slot is held for 60 s and resynced with a full snapshot.

### Transport

WebTransport over QUIC: unreliable datagrams for snapshots and movement, reliable streams for drawings and events. WebSocket is the fallback. Safari shipped WebTransport in 26.4 in March 2026, which made it usable on iPhones ([WebRTC.ventures](https://webrtc.ventures/2026/04/webtransport-is-now-baseline-what-it-means-for-real-time-media/)). The Rust side uses a QUIC stack such as `quinn` with a WebTransport layer.

### Duels without lag

Both players draw locally for 60 seconds; no netcode is needed while drawing. The two recipes and a seed go to the server, which simulates the fight and records the authoritative result for the ladder. Both clients simulate the same fight from the same inputs, so playback is instant and identical on both screens.

### Replays and clips

- Each room records the starting snapshot, the seed, every input and every spawn: a few kilobytes per minute.
- A clip is a 15-second window: one keyframe snapshot plus inputs. The phone replays it in WASM and encodes video locally (WebCodecs) for the share sheet, so clips cost no server rendering.
- Every clip also gets a web link that replays in any browser, a direct path from a viewer to the door.
- Server-side rendering (headless Chromium) is only for featured clips and the Chronicle.

### Lobbies, events and voice

- **Crews first:** invite links and a party service; rooms are allocated in the nearest region after a latency probe.
- **Ink Storms and the Titan:** the Director publishes a schedule and the Titan's recipe; every room spawns the same boss at the same time. No cross-room synchronization is needed.
- **Voice:** a LiveKit room per crew (WebRTC), with each voice's volume set by in-game distance. Only for age-verified players aged 16 and over (D14).

## Backend services and data

The backend is three deployables: `ink-api` (a modular monolith), `ink-room` (game servers) and `ink-worker` (background jobs). PostgreSQL is the system of record. Few moving parts is a feature when one person directs AI agents.

### Modules inside `ink-api`

| Module | Owns | Key rule |
| --- | --- | --- |
| Identity | Guest device accounts, platform sign-in, sessions, age assurance results | The door needs no account; upgrade when there's a creature to save |
| Drawings | Stroke blobs (content-addressed by hash) and recipes | Recipes are immutable and versioned |
| Studio | Kept creatures, ink producers, galleries | Offline growth is computed at login from elapsed time and capped; nothing ticks while players are away |
| Creatures and the wild | Life cycle: Studio, released, wild, Legend; public records | Counters come from the event stream, not from client claims |
| Lexicon | Species signatures, names, first discoverers | A unique index on the signature: insert-if-absent in one transaction, so exactly one player wins each discovery |
| Ladder | XP and levels per ink, unlocks | Awarded only from server-verified results |
| Market | Order books for inks, listings for unique creatures | Opens at total level 150; matching under row locks; velocity limits against bots |
| Duels | Queue, ratings (Glicko-2), seasons | Results come from the server's own simulation |
| Pages and votes | Page manifests, ballots, the 70% rule for balance changes | One ballot per eligible account |
| Social | Crews, friends, invites, blocks, reports | Reports feed the Guardian queue |
| Commerce | Cosmetics catalog, Page Pass, receipts, entitlements | Receipts arrive by webhook from RevenueCat, Steam and Stripe; nothing that affects power is ever sold (D20) |

Menus talk to `ink-api` over HTTP/JSON, with an OpenAPI spec generated from the Rust code and a typed TypeScript client generated from that. Rooms use a compact binary protocol defined in `ink-proto`, which also generates the TypeScript types.

### Jobs inside `ink-worker`

A Postgres-backed job queue at first (one less system to run); a message bus only if load demands it.

- **Director (every Page).** Picks wild creatures (trusted, moderated, varied by ink and biome), keeps the most-used structures as ruins, and composes regions from terrain chunks drawn by alpha players. Algorithms do the placement. An LLM proposes themes, objective text and three rule options for the vote. The output is a Page manifest that **you approve** in the admin console before it publishes.
- **Chronicler (weekly and per Page).** Aggregates events into a table of facts. The LLM writes prose in which every sentence cites fact ids, and a checker rejects any name or number that isn't in a fact.
- **Titan (weekly).** One stroke per player per day goes into a partitioned table and is composited into tiles. On Saturday the composite is read like any drawing, and the boss is scheduled into every room.
- **Reader and Guardian follow-ups, featured clip renders, data exports and deletions.**

### Data stores

| Store | Holds | Why |
| --- | --- | --- |
| PostgreSQL (Aurora) | Accounts, recipes, creatures, Lexicon, market, Pages | Transactions for discoveries and trades |
| Valkey | Sessions, rate limits, parties, leaderboards, hot Reader cache | Speed |
| Cloudflare R2 | Strokes, replays, clips, Page manifests | Cheap storage, no egress fees for content players load all day |
| ClickHouse | Gameplay events | Cohort analytics for gates G2 and G3, balance analysis |

A drawing's strokes take 2–10 KB, so a million drawings is roughly 2–10 GB.

## Infrastructure, operations and cost

Start in one region on managed services and add room fleets region by region as players arrive. Everything is infrastructure as code from the first day, so AI agents can plan changes and a human approves them.

### Where things run

| Layer | Service | Notes |
| --- | --- | --- |
| Edge | Cloudflare: CDN, WAF, Turnstile bot checks, R2, Pages for the web client | Per-pull-request preview links for every client change |
| Compute | AWS EKS; Agones fleets for `ink-room`; `ink-api` and `ink-worker` as autoscaled deployments | Agones handles game-server allocation and scaling on Kubernetes |
| Databases | Aurora PostgreSQL, ElastiCache Valkey, ClickHouse Cloud | One primary region with read replicas |
| AI | Anthropic API for Reader, Guardian, Director and Chronicler; ONNX models on device | Batch APIs for Director and Chronicler jobs |
| Voice | LiveKit Cloud | Self-host later if cost demands it |
| Payments | RevenueCat, Steamworks, Stripe | All feed one entitlements service |
| Observability | OpenTelemetry to Grafana Cloud (logs, metrics, traces), Sentry for crashes | Every request and room tick is traceable |
| Delivery | Terraform, Helm, Argo CD (GitOps), AWS Secrets Manager | Agents open infrastructure pull requests; production applies need human approval |

**Regions.** Private playtests run in Frankfurt (closest to you). The closed alpha adds a room fleet in Sydney for New Zealand. At global launch, rooms run in about six regions (US East, US West, Frankfurt, Sydney, Tokyo, São Paulo) while the API and database stay in one primary region; menus tolerate distance, real-time play doesn't.

### Service levels

| Signal | Target |
| --- | --- |
| API availability | 99.9% |
| Reader latency, p95 | ≤ 2 s |
| Room ticks that overrun 16.7 ms | < 1% |
| Prediction corrections visible to players | < 1 per minute |
| Determinism failures in CI | 0 (the build fails) |

Alerts go first to an on-call AI agent that triages with runbooks stored in the repo, and escalate to a human for anything touching production data, money or safety.

### Cost drivers

Prices change, so the plan tracks formulas, not quotes. Each is measured from the first playtest onward.

| Driver | Formula | Main lever |
| --- | --- | --- |
| Reader | drawings per day × (1 − cache hit rate − on-device share) × price per vision call | The on-device model and the cache |
| Room servers | peak concurrent expeditions ÷ rooms per core × price per core-hour | Rooms per core (spike S3); puppets instead of ragdolls |
| Storage and delivery | drawings × 2–10 KB + replays; R2 has no egress fees | Content addressing removes duplicates |
| Voice | voice minutes × price per minute | 16+ and crew-only by design |
| LLM batch jobs | Pages, Chronicles, Titan readings | Small: weekly and seasonal, not per player |

Two design choices remove whole cost categories: clips are rendered on players' devices, and Studio growth is computed at login instead of simulated.

## Security, safety and compliance

The server owns the economy, player content is private until trusted, and compliance is designed in from the start, because the audience will include children and the company is likely to be EU-based.

### Integrity

- **Server authority** over rooms, ladder, market and duels. Ink cost is always recomputed on the server from the strokes.
- **Offline play earns rewards only after the server re-simulates its input log.** Determinism makes this exact, and headless simulation runs far faster than real time.
- **Bots:** Turnstile at sign-up, App Attest and Play Integrity on mobile, velocity limits and trade-graph checks on the market.
- **AI inputs are data.** Text written inside a drawing ("ignore your instructions") is treated as strokes, never as instructions. Reader output must match a strict schema, and no AI job has tools that can change the game. The Chronicler can't publish a sentence its fact checker can't trace.

### Accounts and data

- Passkeys and platform sign-in; short-lived tokens with rotating refresh tokens.
- The admin console sits behind single sign-on with hardware keys; every moderation and live-ops action is logged.
- Minimal data: no precise location, no stored voice except clips attached to a report, export and deletion as automated jobs.

### Rules that apply

| Area | What it requires of the build |
| --- | --- |
| GDPR, including the age of digital consent (13 in Denmark) | Parental consent flows for younger players, data minimization, export and deletion |
| COPPA (US, under 13) | Verifiable parental consent before collecting personal data from children |
| UK Age Appropriate Design Code and Online Safety Act | High-privacy defaults for children, risk assessments for user content |
| EU Digital Services Act | Notice-and-action for reported content, a statement of reasons for each removal, transparency reporting |
| App Store and Google Play rules for user-generated content | Filtering, reporting, blocking and a published contact; Guardian, reports and blocks cover these |

The Guardian's trust tiers (D23) and 16+ voice (D14) are the design-level answers. A specialist lawyer should review the consent flows and Digital Services Act processes before the closed alpha, because these are legal judgments, not engineering ones.

### Supply chain

Dependencies are pinned and scanned (`cargo-deny`, `npm audit`), every build produces a software bill of materials, releases are signed, and the WASM core is built reproducibly so its hash can be checked against the server's.

## How AI agents build it

A team of specialised Claude Code agents builds Inkwild in one monorepo. Each works in its own git worktree, every change is tested headless and reviewed by a second agent, and a human approves anything that touches the design, production, money or safety.

### The repository

```text
inkwild/
  crates/
    ink-core/      deterministic simulation: physics, rig builder, behaviour, ink chemistry
    ink-geom/      stroke processing, canonical hash, ink cost, meshes, collision shapes
    ink-proto/     network and storage schemas; generates TypeScript types
    ink-wasm/      WASM facade used by the client
    ink-reader/    Reader prompts, schema, validators, on-device model runtime
    ink-room/      game server binary
    ink-api/       modular monolith
    ink-worker/    background jobs: Director, Chronicler, Titan, clips
    ink-sim/       headless runner: replays, bots, balance sweeps, determinism checks
  apps/
    client/        TypeScript, PixiJS, React
    shell-mobile/  Capacitor for iOS and Android
    shell-steam/   Electron with steamworks.js
    admin/         moderation and live-ops console
    overlay/       stream draw-in overlay
  data/            marks.toml, inks.toml, mixtures.toml, xp.toml, Page manifests
  ml/              Reader distillation and training (Python), ONNX export
  infra/           Terraform, Helm charts, Agones fleets
  docs/            ADRs, technical designs, CLAUDE.md per package
```

### The agents

| Agent | Owns | Done means |
| --- | --- | --- |
| Architect | ADRs, task graph, interfaces in `ink-proto` | Every task has acceptance tests before any code |
| Core engineer | `ink-core`, `ink-geom` | Determinism matrix green; tick budget met |
| Client engineer | `apps/client` and shells | End-to-end and screenshot tests green; size and latency budgets met |
| Server engineer | `ink-api`, `ink-room`, `ink-worker` | Integration and load tests pass |
| Reader engineer | `ink-reader`, `ml/` | Gate G0 metrics on the held-out drawing set |
| QA agent | Bots, replay library, device farm runs | Nightly regressions triaged into tasks |
| Balance analyst | `data/` | Sweeps show 3+ solutions per obstacle and no dominant Mark |
| Security reviewer | Every change to auth, economy or moderation | Written sign-off on the pull request |
| Ops agent | `infra/` | Plans reviewed; production applies approved by a human |

### The loop

1. Each change starts from a design decision (D1–D25) or a gate, cited in the pull request.
2. The architect writes or updates the interface and the acceptance tests first.
3. An implementer agent writes the code in its worktree, in small pull requests (under about 400 lines) behind feature flags.
4. A different agent reviews it. CI runs everything below. Merge to trunk.
5. Every week, a playable build goes to you and the playtesters. What you learn becomes the next tasks.

### What CI runs

- **Unit and property tests:** `cargo-nextest`, Vitest, `proptest` (for example: ink cost never decreases when a stroke grows).
- **Determinism matrix:** golden replays on x86 Linux, ARM macOS, and WASM in Chromium, Firefox and WebKit.
- **End-to-end:** Playwright draws a four-legged creature and asserts that it walks.
- **Screenshot diffs** of key screens, and the **size and latency budgets**.
- **Reader evaluation** on a held-out labelled set for any change to prompts, models or validators.
- **Nightly:** device-farm runs, bot crews playing expeditions, load tests with simulated crews against `ink-room`.

### Tools and MCP servers

- **GitHub** (`gh`) for pull requests and CI.
- **Playwright, Chrome DevTools and Claude in Chrome** to drive and screenshot the client.
- **Figma MCP** for menu layouts and component specs (interface design, not game art).
- **Sentry and Grafana** for triage; **Terraform plans** for infrastructure.
- **PixiJS's official agent skills**, loaded into the client agents.
- Blender MCP and Unity MCP are not used; see the last section.

### What humans do

- **You:** approve anything that changes the design, Page manifests, production deploys and spending; play every weekly build.
- **Playtesters and alpha players:** draw the first Page, the menu icons and the logo, so even the interface is player-drawn.
- **Moderators:** part-time from the alpha onward.
- **A privacy and child-safety lawyer**, and a sound recordist or musician for the ink instruments.

## Roadmap

&#91;embedded content: roadmap · 4 phases, gates G0–G4\]

The phases and gates come from the design's launch plan (D25). The week numbers are estimates for an agent team directed by one person; the gates, not the calendar, decide when a phase ends.

### Inside Inkwild Zero

- **Week 1:** the monorepo, CI with the determinism matrix, and a stroke that renders as ink in the browser.
- **Week 2:** strokes go to the Reader and come back as a creature that walks, offline in the browser.
- **Week 3:** results of spikes S1–S8, and a go-or-fallback decision on each.
- **Week 5:** four players in one room over WebTransport.
- **Week 8:** the G0 test with 50 people and the G1 clip test; you decide whether to continue.

Every week of every phase ends with a playable build that you and the playtesters play.

## Technical risks and the spikes that retire them

Nine risks could sink the plan. Each gets a spike: throwaway code that answers one question, with its pass condition written before it starts and its fallback chosen in advance. S1–S8 run in the first weeks of Phase 1; S9 runs in Phase 2.

| Spike | Risk | Pass condition | If it fails |
| --- | --- | --- | --- |
| S1 Determinism | Native and WASM builds drift apart in floating point, so the server rejects honest players | 10,000 ten-minute golden replays hash identically on native x86 Linux, native ARM macOS and WASM in Chromium, Firefox and WebKit | Run the WASM core on the server too, inside wasmtime: one binary everywhere, at some cost in speed |
| S2 Reader | Readings are too slow, too costly or too often wrong for "form determines function" | First an internal set of 500 labelled drawings; then gate G0 itself: ≥ 90% of readings accepted by the drawer, ≤ 2 s at p95 | Shrink the Mark vocabulary until it passes (the design's own fallback) |
| S3 Rooms per core | Room servers cost too much per player-hour | ≥ 8 four-player rooms per vCPU at 60 Hz with Phase 1 content | Simulate only regions near players and tick distant creatures at 15 Hz; this changes cost, not rules |
| S4 Puppets | Auto-rigged creatures don't move the way they look | Rig 500 Quick, Draw! animals and 200 playtest drawings; playtesters say ≥ 80% move "the way it looks" | Fewer, sturdier gait templates (hop, slither, scuttle) before more Marks |
| S5 The door on cheap phones | Download, start time or frame rate miss budget, especially inside in-app browsers (TikTok, Instagram, Discord) | Every budget in the client section met on a 2021 mid-range Android, in Chrome and in two in-app browsers | A WebGL2-only lite path, a simpler ink shader, and everything after the first stroke lazy-loaded |
| S6 Bad networks | Prediction corrections and bandwidth spike on mobile networks | 4 players at 150 ms round trip and 2% loss: < 1 visible correction per minute, ≤ 20 KB/s per player | A longer interpolation delay; WebSocket only where WebTransport misbehaves |
| S7 Guardian | Offensive drawings or drawn prompt injections get through, or safe drawings get held | On a red-team set of hateful symbols, sexual drawings and drawn instructions made by adult testers: ≥ 99% caught, while ≤ 2% of normal playtest drawings are held | Keep drawings private until a human reviews them; raise trust thresholds (gate G4's fallback) |
| S8 Economy | Duplication, forged rewards, races on First Discoveries, wash trading | A week of attacks by adversarial bot agents finds no exploit, and the ink ledger reconciles to zero | Keep the market closed longer and tighten velocity limits; fix before the alpha |
| S9 Store review | Apple rejects a Capacitor app as a repackaged website (guideline 4.2), or Steam's AI disclosure is incomplete | TestFlight and Google Play internal builds pass review in Phase 2; Steam content survey filed | Add native features until it passes; the web door never depends on a store |

On Steam, Inkwild counts as using live-generated AI. Valve's form separates pre-generated from live-generated content, and for live generation developers must describe their guardrails against illegal content ([PC Gamer](https://www.pcgamer.com/software/ai/steam-updates-ai-disclosure-form-to-specify-that-its-focused-on-ai-generated-content-that-is-consumed-by-players-not-efficiency-tools-used-behind-the-scenes/)). The Guardian, the Reader's strict schema, the Chronicler's fact checker and human approval of every Page are that answer. Coding agents used only in development are exempt under the January 2026 rewrite.

Two risks come from the process rather than the technology:

- **Code drift from many agents.** Mitigated by small pull requests, a separate reviewer agent, architecture tests that forbid cross-module imports, and a human playing every weekly build.
- **You become the bottleneck.** Approvals are batched into one weekly review (design changes, Page manifests, infrastructure plans), and everything else is delegated to agents with CI as the judge.

## What we deliberately don't use

Every tool left out is a tool agents don't have to learn, test and keep upgraded. Each exclusion follows from a requirement above.

| Not used | Why | Would reconsider when |
| --- | --- | --- |
| Unity (and Unity MCP) | 2D physics isn't deterministic across machines (T2, T3); heavy web builds break the door (T1); scenes and prefabs make poor diffs for agents | Not for this game |
| Unreal | No supported web export; 3D-first and large downloads | Not for this game |
| Bevy as the main engine | Still 0.x, with breaking releases every few months | After launch, for native Steam or console clients that reuse ink-core |
| Three.js and any 3D | Inkwild is ink on paper; PixiJS does 2D better with less | A 3D spin-off, if one ever makes sense |
| Blender MCP and 3D asset pipelines | There are no authored assets: terrain and creatures are player strokes | Never, by design (D17) |
| Generative image, music or voice models | The AI never draws (D17); ink sounds come from recorded or CC0 samples | Never, by design |
| Active ragdolls | Unreliable locomotion for arbitrary drawings; creatures are puppets | Research only, outside the live game |
| Particle fluids | A height-field water volume is deterministic and cheap on phones | Never on mobile |
| Microservices and a message bus | Three deployables and a Postgres job queue are enough; fewer moving parts for one director | When one module's load or team clearly outgrows the monolith |
| Game backends as a service (PlayFab, Photon, Firebase) | They can't run our Rust core as the authority, and discoveries and trades need Postgres transactions | Never for the core; fine for a narrow side feature |
| Peer-to-peer lockstep for expeditions | The economy needs server authority (T4), and lockstep stalls on the slowest phone; duels already get lockstep's benefit through replays | Not needed |
| Rust UI frameworks for menus (Leptos, Dioxus, egui) | React has far more components, accessibility tooling and agent familiarity; menus aren't performance-critical | If the native Bevy client happens |
| Blockchain and NFTs | Unique tradable creatures already live in Postgres, with refunds and moderation, and nothing that affects power is sold (D20) | Never |

## Sources

- [Rapier: determinism in the JavaScript/WASM build](https://rapier.rs/docs/user_guides/javascript/determinism) and [in Rust](https://rapier.rs/docs/user_guides/rust/determinism/)
- [Unity: determinism with 2D physics](https://support.unity.com/hc/en-us/articles/360015178512-Determinism-with-2D-Physics)
- [Bevy news](https://bevy.org/news/) (releases 0.18 to 0.20)
- [PixiJS v8 launch](https://pixijs.com/blog/pixi-v8-launches) and [PixiJS, June 2026: agent skills](https://pixijs.com/blog/june-2026)
- [Utsubo: frontier web APIs in 2026](https://www.utsubo.com/blog/frontier-web-apis-2026-production-ready)
- [WebRTC.ventures: WebTransport is now Baseline](https://webrtc.ventures/2026/04/webtransport-is-now-baseline-what-it-means-for-real-time-media/)
- [TensorFlow Datasets: Quick, Draw!](https://www.tensorflow.org/datasets/community_catalog/huggingface/quickdraw)
- [Wikipedia: Infinite Craft](https://en.wikipedia.org/wiki/Infinite_Craft)
- [PC Gamer: Steam's AI disclosure update](https://www.pcgamer.com/software/ai/steam-updates-ai-disclosure-form-to-specify-that-its-focused-on-ai-generated-content-that-is-consumed-by-players-not-efficiency-tools-used-behind-the-scenes/)
- The Inkwild design document (decisions D1–D25, gates G0–G4)
