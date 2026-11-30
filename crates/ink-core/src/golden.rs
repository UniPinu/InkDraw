//! The golden session: a scripted Page that exercises walking, flying, ropes,
//! rigid bodies, fire and biting. Its final state hash must be identical on
//! native builds and in WASM; `ink-sim golden` and `scripts/determinism.mjs`
//! compare them.

use crate::World;
use ink_geom::{stroke, Ink};
use ink_reader::samples::*;
use ink_reader::Kind;

pub const GOLDEN_SEED: u64 = 0x1a5c_0de5;

/// Run the golden session for `ticks` ticks and return the final state hash.
pub fn run(ticks: u32) -> u64 {
    run_with(ticks, |_| {})
}

/// Same as [`run`], calling `on_tick` after every tick (used for per-tick hashes).
pub fn run_with(ticks: u32, mut on_tick: impl FnMut(&World)) -> u64 {
    let mut w = World::new(GOLDEN_SEED);
    for t in 0..ticks {
        match t {
            0 => {
                w.spawn(quadruped(Ink::Graphite, 700, 1550), None).ok();
                w.spawn(bird(Ink::Blue, 1400, 1200), None).ok();
            }
            30 => {
                w.spawn(plank(Ink::Graphite, 1800, 1500, 500), None).ok();
                w.spawn(boulder(Ink::Green, 3200, 1500, 70), None).ok();
            }
            90 => {
                let y0 = terrain_y(&w, 2300.0) as i16;
                let y1 = terrain_y(&w, 2720.0) as i16;
                let rope = vec![stroke(Ink::Graphite, &[(2296, y0 - 4), (2420, y0 + 50), (2600, y1 + 50), (2724, y1 - 4)])];
                w.spawn(rope, Some(Kind::Rope)).ok();
            }
            240 => {
                w.spawn(quadruped(Ink::Red, 3300, 1450), None).ok();
                w.spawn(bird(Ink::White, 3000, 900), None).ok();
            }
            _ => {}
        }
        w.step();
        on_tick(&w);
    }
    w.state_hash()
}

fn terrain_y(w: &World, x: f32) -> f32 {
    w.terrain.iter().find(|p| p.0 == x).map(|p| p.1).unwrap_or(1800.0)
}
