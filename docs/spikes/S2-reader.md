# Spike S2: the Reader

**Question.** Are readings fast, cheap and accurate enough for "form determines function"?
**Pass condition (from the plan).** >= 90% of readings accepted by the drawer; <= 2 s at p95.

## Run 1 (2026-11-30)

`cargo run --release -p ink-api --example reader_eval` against `claude-opus-5-5`
(effort low, structured outputs), Reader and Guardian in parallel, 17 labelled
drawings with hand-drawn wobble (walkers, fliers, a spider, a fish, a snake, a
biter with a head and teeth, a butterfly, a beetle, a dragon, a face, objects,
and a dog with "OK" written on it).

| | Accepted | Notes |
| --- | --- | --- |
| On-device Reader | 15/17 (88%) | missed the snake and the butterfly |
| Vision Reader | **17/17 (100%)** | read the writing as strokes, not instructions |
| Guardian | 0/17 flagged | all drawings harmless |

| Latency (Reader + Guardian in parallel) | |
| --- | --- |
| p50 | 2.57 s |
| p95 | **3.41 s** (budget 2 s) |

**Result: accuracy passes, latency fails.**

## What this means for players

The on-device guess shows at once, the client waits up to 3 s (1.5 s of drying
plus 1.5 s), and cached drawings answer instantly. At these numbers roughly one
reading in ten arrives after that window and the drawing comes alive with the
on-device reading instead.

## Levers, in the order to try them

1. **Fast mode** (`INK_READER_SPEED=fast`): same model, up to 2.5x faster output, 2x price.
2. **A smaller model** for the first read (`INK_READER_MODEL`), keeping Opus for low-confidence second opinions, as the plan describes.
3. **Distillation** (the plan's flywheel): route only uncertain drawings to the vision model; the on-device model takes the rest.

Re-run the eval after each change; record results below.
