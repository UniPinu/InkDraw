//! Duels: two drawings fight in an arena. A duel is a pure function of the
//! two recipes and a seed, so the server's verdict for the ladder and both
//! players' playback are the same simulation, with no netcode.

use ink_geom::{Stroke, P};
use ink_reader::{Kind, Recipe};

use crate::log::{Log, Mode};
use crate::World;

/// 45 seconds at 60 Hz.
pub const DUEL_TICKS: u32 = 45 * 60;
const GROUND_Y: i16 = 1800;
const SLOTS: [i16; 2] = [1100, 2996];

#[derive(Clone, Debug)]
pub struct Fighter {
    pub strokes: Vec<Stroke>,
    pub recipe: Recipe,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DuelResult {
    /// 0 or 1; `None` for a draw.
    pub winner: Option<u8>,
    pub ticks: u32,
    pub hash: u64,
    /// Health left, 0..=1, per side.
    pub hp: [f32; 2],
}

/// Move a fighter so it stands centred on `cx` with its feet on the arena
/// floor. Anchors move with the strokes; the canonical hash is unchanged.
pub fn place(f: &Fighter, cx: i16) -> Fighter {
    let (min, max) = ink_geom::bbox_all(&f.strokes);
    let dx = cx as i32 - (min.x as i32 + max.x as i32) / 2;
    let dy = (GROUND_Y as i32 - 30) - max.y as i32;
    let mv = |p: P| P::new((p.x as i32 + dx).clamp(0, 4096) as i16, (p.y as i32 + dy).clamp(0, 2304) as i16);
    let strokes = f.strokes.iter().map(|s| Stroke { ink: s.ink, pts: s.pts.iter().map(|p| mv(*p)).collect() }).collect();
    let mut recipe = f.recipe.clone();
    for m in &mut recipe.marks {
        m.anchor = mv(m.anchor);
        m.tip = mv(m.tip);
    }
    Fighter { strokes, recipe }
}

/// Build the arena with both fighters placed at tick 0, recording a log.
pub fn setup(seed: u64, a: &Fighter, b: &Fighter) -> World {
    let mut w = World::arena(seed);
    w.log = Some(Log::new(Mode::Arena, seed));
    w.feed = Some(Vec::new());
    for (side, f) in [a, b].into_iter().enumerate() {
        let p = place(f, SLOTS[side]);
        // A fighter that fails to spawn (over the canvas cap) simply forfeits.
        let _ = w.spawn_recipe_as(Some(side as u8), p.strokes, p.recipe);
    }
    w
}

/// The duel's result once it is decided, or `None` while it's running.
pub fn status(w: &World) -> Option<DuelResult> {
    let side = |s: u8| w.entities.values().find(|e| e.owner == s && w.ledgers.contains_key(&s));
    let (a, b) = (side(0), side(1));
    let frac = |e: Option<&crate::Entity>| e.map(|e| e.hp.max(0) as f32 / e.max_hp.max(1) as f32).unwrap_or(0.0);
    let hp = [frac(a), frac(b)];
    let done = a.is_none() || b.is_none() || w.tick >= DUEL_TICKS;
    if !done {
        return None;
    }
    let alive = |e: Option<&crate::Entity>| e.is_some_and(|e| e.kind == Kind::Creature);
    let winner = match (a.is_some(), b.is_some()) {
        (true, false) => Some(0),
        (false, true) => Some(1),
        (false, false) => None,
        // Time: a creature beats an object; otherwise more health left wins.
        (true, true) => match (alive(a), alive(b)) {
            (true, false) => Some(0),
            (false, true) => Some(1),
            _ if (hp[0] - hp[1]).abs() < 0.01 => None,
            _ => Some(if hp[0] > hp[1] { 0 } else { 1 }),
        },
    };
    Some(DuelResult { winner, ticks: w.tick, hash: w.state_hash(), hp })
}

/// Run a whole duel headless.
pub fn run(seed: u64, a: &Fighter, b: &Fighter) -> (DuelResult, Log) {
    let mut w = setup(seed, a, b);
    loop {
        if let Some(r) = status(&w) {
            return (r, w.log.take().unwrap());
        }
        w.step();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_geom::Ink;
    use ink_reader::{read, samples::*};

    fn fighter(s: Vec<Stroke>) -> Fighter {
        let recipe = read(&s);
        Fighter { strokes: s, recipe }
    }

    #[test]
    fn duels_are_deterministic_and_decided() {
        let biter = fighter(bird(Ink::Graphite, 500, 500));
        let walker = fighter(quadruped(Ink::Green, 700, 700));
        let (r1, log) = run(42, &biter, &walker);
        let (r2, _) = run(42, &biter, &walker);
        assert_eq!(r1, r2);
        assert!(r1.ticks <= DUEL_TICKS);
        // Replaying the log reproduces the exact final state.
        let mut w = World::from_log(&Log::decode(&log.encode()).unwrap());
        while w.tick < r1.ticks {
            w.step();
        }
        assert_eq!(w.state_hash(), r1.hash);
        assert_eq!(status(&w).unwrap(), r1);
    }

    #[test]
    fn placement_keeps_the_recipe_valid() {
        let f = fighter(quadruped(Ink::Red, 3000, 400));
        let p = place(&f, 1100);
        assert!(p.recipe.check_against(&p.strokes));
        let (min, max) = ink_geom::bbox_all(&p.strokes);
        assert!(max.y < GROUND_Y && (min.x as i32 + max.x as i32) / 2 - 1100 <= 1);
    }

    #[test]
    fn a_creature_beats_a_plank_on_time() {
        let (r, _) = run(1, &fighter(quadruped(Ink::Graphite, 500, 500)), &fighter(plank(Ink::Graphite, 100, 100, 300)));
        assert_eq!(r.winner, Some(0));
    }
}
