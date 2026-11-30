//! ink-sim: the headless runner. Replays, bots and determinism checks.
//!
//! ```text
//! ink-sim golden [ticks]         final state hash of the golden session
//! ink-sim trace [ticks] [every]  state hash every N ticks (for diffing drift)
//! ink-sim bench [creatures]      ms per tick with a crowded Page
//! ink-sim read <strokes.bin>     run the Reader on a wire-format drawing
//! ```

use std::time::Instant;

use ink_core::{golden, World};
use ink_geom::Ink;
use ink_reader::samples::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, d: u32| args.get(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    match args.first().map(String::as_str) {
        Some("golden") => {
            let ticks = num(1, 3600);
            println!("{:016x}", golden::run(ticks));
        }
        Some("trace") => {
            let (ticks, every) = (num(1, 3600), num(2, 600));
            golden::run_with(ticks, |w| {
                if w.tick % every == 0 {
                    println!("{:>6} {:016x}", w.tick, w.state_hash());
                }
            });
        }
        Some("bench") => bench(num(1, 40)),
        Some("read") => {
            let path = args.get(1).expect("usage: ink-sim read <strokes.bin>");
            let buf = std::fs::read(path).expect("read file");
            let strokes = ink_geom::decode_strokes(&buf).expect("valid strokes");
            println!("{}", ink_reader::read(&strokes).to_json());
        }
        _ => {
            eprintln!("usage: ink-sim golden [ticks] | trace [ticks] [every] | bench [creatures] | read <file>");
            std::process::exit(2);
        }
    }
}

/// Budget from the plan: <= 4 ms per tick for ~150 dynamic bodies and 40 creatures.
fn bench(creatures: u32) {
    let mut w = World::new(9);
    w.ink = u64::MAX / 2;
    for i in 0..creatures {
        let x = 200 + (i as i16 % 20) * 190;
        let y = 900 + (i as i16 / 20) * 260;
        let s = if i % 3 == 0 { bird(Ink::Graphite, x, y) } else { quadruped(Ink::Graphite, x, y) };
        w.spawn(s, None).ok();
    }
    for i in 0..30 {
        w.spawn(plank(Ink::Graphite, 150 + i * 120, 300, 90), None).ok();
        w.spawn(boulder(Ink::Graphite, 200 + i * 120, 500, 30), None).ok();
    }
    for i in 0..3 {
        w.spawn(rope(Ink::Graphite, 400 + i * 1100, 150, 700), None).ok();
    }
    let bodies = w.phys.bodies.len();
    for _ in 0..120 {
        w.step();
    }
    let n = 1200;
    let t = Instant::now();
    for _ in 0..n {
        w.step();
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
    println!("{} entities, {} rigid bodies: {:.3} ms/tick (budget 4 ms)", w.entities.len(), bodies, ms);
}
