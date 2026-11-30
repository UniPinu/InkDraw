//! ink-core: the deterministic Inkwild simulation.
//!
//! One crate holds every game rule; it compiles to WASM for clients and to
//! native code for servers and tools. If a rule isn't in the core, it isn't a
//! rule.
//!
//! Determinism rules (checked by `ink-sim golden` against the WASM build):
//! - fixed 60 Hz tick, no wall-clock reads, one seeded PRNG in the world state;
//! - ordered collections only (`BTreeMap`, `Vec`);
//! - Rapier 2D built with `enhanced-determinism`, transcendental maths via `libm`;
//! - integers for anything economic (ink in micro-units, hp in integers);
//! - a 64-bit state hash every tick.
//!
//! Objects are physics, creatures are puppets: planks, ropes and boulders are
//! real rigid bodies and joint chains; creatures get one controlled body and
//! their strokes are animated on bones by the Marks the Reader found.

use std::collections::BTreeMap;

use ink_geom::{ink_cost, simplify, Fnv, Ink, Stroke, P, UNITS_PER_M, WORLD_H, WORLD_W};
use ink_reader::{read, Kind, MarkKind, Recipe};
use libm::{atan2f, sinf};
use rapier2d::prelude::*;

pub mod balance {
    include!(concat!(env!("OUT_DIR"), "/balance.rs"));
}
use balance::*;

pub mod duel;
pub mod golden;
pub mod log;

use crate::log::{Log, LogEvent, Mode};

pub const TICK_HZ: u32 = 60;
pub const DT: f32 = 1.0 / TICK_HZ as f32;
pub const GRAVITY: f32 = 18.0;
pub const GRID_W: usize = 64;
pub const GRID_H: usize = 36;
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
const U: f32 = UNITS_PER_M;
const WORLD_W_M: f32 = WORLD_W as f32 / U;
const STROKE_R: f32 = 0.09;

pub const INK_COST: [u64; 5] = [
    GRAPHITE_COST_PER_UNIT as u64,
    RED_COST_PER_UNIT as u64,
    BLUE_COST_PER_UNIT as u64,
    GREEN_COST_PER_UNIT as u64,
    WHITE_COST_PER_UNIT as u64,
];

fn ink_density(ink: Ink) -> f32 {
    match ink {
        Ink::Graphite => GRAPHITE_DENSITY,
        Ink::Red => RED_DENSITY,
        Ink::Blue => BLUE_DENSITY,
        Ink::Green => GREEN_DENSITY,
        Ink::White => WHITE_DENSITY,
    }
}
fn ink_gravity(ink: Ink) -> f32 {
    match ink {
        Ink::Graphite => GRAPHITE_GRAVITY_SCALE,
        Ink::Red => RED_GRAVITY_SCALE,
        Ink::Blue => BLUE_GRAVITY_SCALE,
        Ink::Green => GREEN_GRAVITY_SCALE,
        Ink::White => WHITE_GRAVITY_SCALE,
    }
}
fn ink_hp_bonus(ink: Ink) -> i32 {
    (match ink {
        Ink::Graphite => GRAPHITE_HP_BONUS,
        Ink::Red => RED_HP_BONUS,
        Ink::Blue => BLUE_HP_BONUS,
        Ink::Green => GREEN_HP_BONUS,
        Ink::White => WHITE_HP_BONUS,
    }) as i32
}

/// Diminishing returns: approaches `max` as `x` grows; half of it at `half`.
fn dim(max: f32, x: f32, half: f32) -> f32 {
    if x <= 0.0 {
        0.0
    } else {
        max * x / (x + half)
    }
}

/// splitmix64: the world's single seeded PRNG.
#[derive(Clone, Debug)]
pub struct Rng(pub u64);
impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.unit()
    }
    pub fn below(&mut self, n: u32) -> u32 {
        (self.next_u64() % n as u64) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Wander,
    Rest,
    Fly,
    Chase(u32),
    Flee,
}

#[derive(Clone, Debug)]
pub struct Creature {
    pub speed: f32,
    pub lift: f32,
    pub can_fly: bool,
    pub jump: f32,
    pub bite: i32,
    pub legs: u32,
    pub sense: f32,
    pub balance: f32,
    pub hx: f32,
    pub hy: f32,
    pub facing: i8,
    pub phase: f32,
    pub flap: f32,
    pub action: Action,
    pub target: (f32, f32),
    pub action_ticks: u32,
    pub stuck: u16,
    pub jumps: u8,
    pub stamina: i32,
    pub cooldown: u16,
    pub biting: u16,
    pub hop_timer: u16,
    pub grounded: bool,
    /// Per-Mark animation value: a bone angle, or eye openness for eyes.
    pub mark_values: Vec<f32>,
    /// Per-Mark bookkeeping: leg rank for legs, side (-1/1) for wings.
    pub mark_param: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct Entity {
    pub id: u32,
    pub kind: Kind,
    pub ink: Ink,
    pub recipe: Recipe,
    pub body: RigidBodyHandle,
    pub links: Vec<RigidBodyHandle>,
    pub link_half: f32,
    pub hp: i32,
    pub max_hp: i32,
    pub burning: i32,
    /// Half extents in metres, used for chemistry coverage and picking.
    pub half: (f32, f32),
    /// Spawn origin in world units: strokes are rendered relative to it.
    pub origin: (f32, f32),
    pub cost: u64,
    /// Player who drew it (0 in single-player).
    pub owner: u8,
    pub creature: Option<Creature>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SpawnError {
    NotEnoughInk { need: u64, have: u64 },
    OverCanvasCap { need: u64, cap: u64 },
    Empty,
    BadRecipe,
}

#[derive(Debug)]
pub struct SpawnInfo {
    pub id: u32,
    pub cost: u64,
    pub origin: (f32, f32),
}

pub struct World {
    pub tick: u32,
    pub rng: Rng,
    pub phys: PhysicsWorld,
    pub entities: BTreeMap<u32, Entity>,
    next_id: u32,
    pub heat: Vec<u8>,
    pub wet: Vec<u8>,
    /// Terrain polyline in world units (closed loop around the Page).
    pub terrain: Vec<(f32, f32)>,
    pub ground: RigidBodyHandle,
    pub ink: u64,
    /// Per-player ink in shared rooms (empty in single-player, where `ink` is used).
    pub ledgers: BTreeMap<u8, u64>,
    pub events: Vec<String>,
    /// Duel arena: every creature fights.
    pub arena: bool,
    /// When set, every spawn and erase is recorded (replays, clips, duels).
    pub log: Option<Log>,
    /// Inputs to apply at their ticks when replaying a log.
    scheduled: std::collections::VecDeque<LogEvent>,
    /// When set, the strokes of every new drawing are queued here so a viewer
    /// that didn't draw them (clip and duel playback) can render them.
    pub feed: Option<Vec<(u32, Vec<u8>)>>,
}

impl World {
    pub fn new(seed: u64) -> World {
        Self::build(seed, false)
    }

    /// A flat, walled arena for duels.
    pub fn arena(seed: u64) -> World {
        Self::build(seed, true)
    }

    /// Rebuild a world from a log; its inputs are applied at their ticks as
    /// the world steps.
    pub fn from_log(log: &Log) -> World {
        let mut w = Self::build(log.seed, log.mode == Mode::Arena);
        w.scheduled = log.events.iter().cloned().collect();
        w.feed = Some(Vec::new());
        w
    }

    fn build(seed: u64, arena: bool) -> World {
        let mut phys = PhysicsWorld::new();
        phys.gravity = Vector::new(0.0, GRAVITY);
        let mut rng = Rng(seed ^ 0x1a2b_3c4d_5e6f_7788);
        let terrain = if arena { arena_terrain() } else { gen_terrain(&mut rng) };
        let verts: Vec<Vector> = terrain.iter().map(|&(x, y)| Vector::new(x / U, y / U)).collect();
        let n = verts.len() as u32;
        let idx: Vec<[u32; 2]> = (0..n).map(|i| [i, (i + 1) % n]).collect();
        let (ground, _) = phys.insert(
            RigidBodyBuilder::fixed(),
            ColliderBuilder::polyline(verts, Some(idx)).friction(0.9).user_data(0),
        );
        // Prime the broad phase so the terrain is queryable before the first tick.
        phys.step();
        World {
            tick: 0,
            rng,
            phys,
            entities: BTreeMap::new(),
            next_id: 1,
            heat: vec![0; GRID_W * GRID_H],
            wet: vec![0; GRID_W * GRID_H],
            terrain,
            ground,
            ink: ECONOMY_PAGE_BUDGET as u64,
            ledgers: BTreeMap::new(),
            arena,
            log: None,
            scheduled: Default::default(),
            feed: None,
            events: Vec::new(),
        }
    }

    pub fn cost_of(strokes: &[Stroke]) -> u64 {
        ink_cost(strokes, &INK_COST)
    }

    /// Place a drawing, read on the spot by the on-device Reader. The ink cost
    /// is always recomputed here from the strokes, never taken from the caller.
    pub fn spawn(&mut self, strokes: Vec<Stroke>, kind_override: Option<Kind>) -> Result<SpawnInfo, SpawnError> {
        if strokes.is_empty() {
            return Err(SpawnError::Empty);
        }
        let mut recipe = read(&strokes);
        if let Some(k) = kind_override {
            recipe = apply_override(recipe, k, strokes.len());
        }
        self.spawn_recipe(strokes, recipe)
    }

    /// Place a drawing from a stored recipe (for example one confirmed by the
    /// vision Reader). Client and server both run this on the same strokes and
    /// recipe, so everyone sees the same creature.
    pub fn spawn_recipe(&mut self, strokes: Vec<Stroke>, recipe: Recipe) -> Result<SpawnInfo, SpawnError> {
        self.spawn_recipe_as(None, strokes, recipe)
    }

    /// Ink left for a player (`None`: the single-player pool).
    pub fn ink_of(&self, owner: Option<u8>) -> u64 {
        match owner {
            None => self.ink,
            Some(p) => self.ledgers.get(&p).copied().unwrap_or(ECONOMY_PAGE_BUDGET as u64),
        }
    }

    /// Place a drawing on behalf of a player in a shared room, charged to
    /// that player's own ink.
    pub fn spawn_recipe_as(&mut self, owner: Option<u8>, strokes: Vec<Stroke>, recipe: Recipe) -> Result<SpawnInfo, SpawnError> {
        if strokes.is_empty() {
            return Err(SpawnError::Empty);
        }
        if !recipe.check_against(&strokes) {
            return Err(SpawnError::BadRecipe);
        }
        let logged = self.log.as_ref().map(|_| (ink_geom::encode_strokes(&strokes), recipe.encode()));
        let fed = self.feed.as_ref().map(|_| ink_geom::encode_strokes(&strokes));
        let cost = Self::cost_of(&strokes);
        if cost > ECONOMY_CANVAS_CAP as u64 {
            return Err(SpawnError::OverCanvasCap { need: cost, cap: ECONOMY_CANVAS_CAP as u64 });
        }
        let have = self.ink_of(owner);
        if cost > have {
            return Err(SpawnError::NotEnoughInk { need: cost, have });
        }
        match owner {
            None => self.ink -= cost,
            Some(p) => {
                self.ledgers.insert(p, have - cost);
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        let ent = match recipe.kind {
            Kind::Creature => self.build_creature(id, &strokes, recipe, cost),
            Kind::Rigid => self.build_rigid(id, &strokes, recipe, cost, false),
            Kind::Boulder => self.build_rigid(id, &strokes, recipe, cost, true),
            Kind::Rope => self.build_rope(id, &strokes, recipe, cost),
        };
        let mut ent = ent;
        ent.owner = owner.unwrap_or(0);
        if let (Some(feed), Some(bytes)) = (self.feed.as_mut(), fed) {
            feed.push((id, bytes));
        }
        if let (Some(log), Some((strokes, recipe))) = (self.log.as_mut(), logged) {
            log.events.push(LogEvent::Spawn { tick: self.tick, owner, strokes, recipe });
        }
        let origin = ent.origin;
        self.events.push(format!(
            "{{\"type\":\"spawn\",\"id\":{id},\"kind\":\"{}\",\"species\":\"{}\",\"signature\":\"{:016x}\"}}",
            ent.kind.name(),
            ent.recipe.species_name(),
            ent.recipe.signature()
        ));
        self.entities.insert(id, ent);
        Ok(SpawnInfo { id, cost, origin })
    }

    fn base_entity(&self, id: u32, recipe: Recipe, cost: u64, body: RigidBodyHandle, origin: (f32, f32), half: (f32, f32)) -> Entity {
        let ink_spent = cost as f32 / 1_000_000.0;
        let max_hp = BODY_BASE_HP as i32 + dim(BODY_HP_PER_INK_MAX as f32, ink_spent, BODY_HP_PER_INK_HALF) as i32 + ink_hp_bonus(recipe.ink);
        Entity {
            id,
            kind: recipe.kind,
            ink: recipe.ink,
            recipe,
            body,
            links: vec![],
            link_half: 0.0,
            hp: max_hp,
            max_hp,
            burning: 0,
            half,
            origin,
            cost,
            owner: 0,
            creature: None,
        }
    }

    fn build_creature(&mut self, id: u32, strokes: &[Stroke], recipe: Recipe, cost: u64) -> Entity {
        // Collider box: body + head + legs + tail; wings are drawn but don't collide.
        let (mut min, mut max) = (P::new(i16::MAX, i16::MAX), P::new(i16::MIN, i16::MIN));
        for m in recipe.marks.iter().filter(|m| m.kind != MarkKind::Wing && m.kind != MarkKind::Spike) {
            for &si in &m.strokes {
                for p in &strokes[si as usize].pts {
                    min.x = min.x.min(p.x);
                    min.y = min.y.min(p.y);
                    max.x = max.x.max(p.x);
                    max.y = max.y.max(p.y);
                }
            }
        }
        let cx = (min.x as f32 + max.x as f32) / 2.0;
        let cy = (min.y as f32 + max.y as f32) / 2.0;
        let hx = ((max.x - min.x) as f32 / 2.0 / U).max(0.2);
        let hy = ((max.y - min.y) as f32 / 2.0 / U).max(0.2);
        let border = hx.min(hy) * 0.45;
        let ink = recipe.ink;
        let rb = RigidBodyBuilder::dynamic()
            .translation(Vector::new(cx / U, cy / U))
            .lock_rotations()
            .gravity_scale(if ink == Ink::White { 0.5 } else { 1.0 })
            .ccd_enabled(true);
        let col = ColliderBuilder::round_cuboid(hx - border, hy - border, border)
            .density(ink_density(ink).max(0.5))
            .friction(0.0)
            .restitution(0.0)
            .user_data(id as u128);
        let (body, _) = self.phys.insert(rb, col);

        let legs = recipe.count(MarkKind::Leg) as u32;
        let body_mark = recipe.body().unwrap();
        let wing_ratio = recipe.size_of(MarkKind::Wing) as f32 / (body_mark.size.max(1) as f32);
        let mut lift = dim(1.0, wing_ratio, WING_LIFT_HALF);
        if ink == Ink::White {
            lift += 0.3;
        }
        let spikes = recipe.count(MarkKind::Spike) as f32;
        let bite = dim(SPIKE_BITE_DAMAGE as f32 * 2.0, spikes, SPIKE_BITE_DAMAGE_HALF) as i32;
        let speed = if legs > 0 { LEG_BASE_SPEED + dim(LEG_SPEED_MAX, legs as f32, LEG_SPEED_HALF) } else { SLITHER_SPEED };

        // Leg ranks (left to right) so alternate legs swing in opposite phase.
        let mut leg_order: Vec<(i16, usize)> =
            recipe.marks.iter().enumerate().filter(|(_, m)| m.kind == MarkKind::Leg).map(|(i, m)| (m.anchor.x, i)).collect();
        leg_order.sort();
        let mut mark_param = vec![0.0; recipe.marks.len()];
        for (rank, &(_, i)) in leg_order.iter().enumerate() {
            mark_param[i] = rank as f32;
        }
        for (i, m) in recipe.marks.iter().enumerate() {
            if m.kind == MarkKind::Wing {
                mark_param[i] = if m.tip.x >= body_mark.anchor.x { 1.0 } else { -1.0 };
            }
        }
        let creature = Creature {
            speed,
            lift,
            can_fly: lift >= WING_LIFT_TO_FLY,
            jump: if legs >= 2 { LEG_JUMP_IMPULSE } else { 0.0 },
            bite,
            legs,
            sense: if recipe.count(MarkKind::Eye) > 0 { SENSES_EYE_RANGE } else { SENSES_BLIND_RANGE },
            balance: 1.0 + TAIL_BALANCE * recipe.count(MarkKind::Tail) as f32,
            hx,
            hy,
            facing: recipe.facing,
            phase: 0.0,
            flap: 0.0,
            action: Action::Rest,
            target: (cx / U, cy / U),
            action_ticks: 30,
            stuck: 0,
            jumps: 0,
            stamina: WING_STAMINA_TICKS as i32,
            cooldown: 0,
            biting: 0,
            hop_timer: 0,
            grounded: false,
            mark_values: vec![0.0; recipe.marks.len()],
            mark_param,
        };
        let mut e = self.base_entity(id, recipe, cost, body, (cx, cy), (hx, hy));
        e.creature = Some(creature);
        e
    }

    fn build_rigid(&mut self, id: u32, strokes: &[Stroke], recipe: Recipe, cost: u64, boulder: bool) -> Entity {
        let (ox, oy, (min, max)) = centroid(strokes);
        let ink = recipe.ink;
        let rb = RigidBodyBuilder::dynamic().translation(Vector::new(ox / U, oy / U)).gravity_scale(ink_gravity(ink)).ccd_enabled(true);
        let body = self.phys.insert_body(rb);
        let hull_stroke = if boulder { recipe.body().map(|m| m.strokes[0] as usize) } else { None };
        let density = ink_density(ink);
        let local = |p: &P| Vector::new((p.x as f32 - ox) / U, (p.y as f32 - oy) / U);
        for (si, s) in strokes.iter().enumerate() {
            if Some(si) == hull_stroke {
                let pts: Vec<Vector> = simplify(&s.pts, 3.0).iter().map(local).collect();
                if let Some(c) = ColliderBuilder::convex_hull(&pts) {
                    self.phys.insert_collider(c.density(density).friction(0.8).user_data(id as u128), Some(body));
                    continue;
                }
            }
            let pts = simplify(&s.pts, 4.0);
            if pts.len() == 1 {
                let c = ColliderBuilder::ball(STROKE_R * 1.5).translation(local(&pts[0]));
                self.phys.insert_collider(c.density(density).friction(0.7).user_data(id as u128), Some(body));
            }
            for w in pts.windows(2) {
                let c = ColliderBuilder::capsule_from_endpoints(local(&w[0]), local(&w[1]), STROKE_R);
                self.phys.insert_collider(c.density(density).friction(0.7).user_data(id as u128), Some(body));
            }
        }
        let half = ((max.x - min.x) as f32 / 2.0 / U, (max.y - min.y) as f32 / 2.0 / U);
        self.base_entity(id, recipe, cost, body, (ox, oy), half)
    }

    fn build_rope(&mut self, id: u32, strokes: &[Stroke], recipe: Recipe, cost: u64) -> Entity {
        // Resample the stroke into equal links.
        let pts: Vec<(f32, f32)> = strokes[0].pts.iter().map(|p| (p.x as f32 / U, p.y as f32 / U)).collect();
        let total: f32 = pts.windows(2).map(|w| dist(w[0], w[1])).sum();
        let n = ((total / 0.32) as usize).clamp(2, 80);
        let step = total / n as f32;
        let mut samples = vec![pts[0]];
        let (mut seg, mut acc) = (0usize, 0.0f32);
        for k in 1..n {
            let want = step * k as f32;
            while seg + 1 < pts.len() && acc + dist(pts[seg], pts[seg + 1]) < want {
                acc += dist(pts[seg], pts[seg + 1]);
                seg += 1;
            }
            let (a, b) = (pts[seg], pts[(seg + 1).min(pts.len() - 1)]);
            let l = dist(a, b).max(1e-6);
            let t = ((want - acc) / l).clamp(0.0, 1.0);
            samples.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
        }
        samples.push(*pts.last().unwrap());
        let half = step / 2.0;
        let ink = recipe.ink;
        let mut links = Vec::with_capacity(n);
        for w in samples.windows(2) {
            let mid = ((w[0].0 + w[1].0) / 2.0, (w[0].1 + w[1].1) / 2.0);
            let ang = atan2f(w[1].1 - w[0].1, w[1].0 - w[0].0);
            let rb = RigidBodyBuilder::dynamic()
                .translation(Vector::new(mid.0, mid.1))
                .rotation(ang)
                .gravity_scale(ink_gravity(ink))
                .linear_damping(0.3)
                .angular_damping(0.6);
            let col = ColliderBuilder::capsule_from_endpoints(Vector::new(-half, 0.0), Vector::new(half, 0.0), STROKE_R)
                .density(ink_density(ink) * 2.0)
                .friction(0.9)
                .user_data(id as u128);
            let (h, _) = self.phys.insert(rb, col);
            links.push(h);
        }
        for i in 0..links.len() - 1 {
            let j = RevoluteJointBuilder::new()
                .local_anchor1(Vector::new(half, 0.0))
                .local_anchor2(Vector::new(-half, 0.0))
                .contacts_enabled(false);
            self.phys.insert_impulse_joint(links[i], links[i + 1], j);
        }
        // Pin each end to whatever it touches: terrain or another drawing.
        let ends = [(samples[0], links[0], Vector::new(-half, 0.0)), (*samples.last().unwrap(), *links.last().unwrap(), Vector::new(half, 0.0))];
        for (p, link, local) in ends {
            let own = &links;
            let pred = |_h: ColliderHandle, c: &Collider| c.user_data != id as u128;
            let filter = QueryFilter::default().predicate(&pred);
            let hit = self.phys.project_point(Vector::new(p.0, p.1), 0.45, true, filter).and_then(|(ch, _)| self.phys.colliders.get(ch).and_then(|c| c.parent()));
            let _ = own;
            if let Some(other) = hit {
                let anchor_other = self.phys.bodies[other].position().inverse_transform_point(Vector::new(p.0, p.1));
                let j = RevoluteJointBuilder::new().local_anchor1(anchor_other).local_anchor2(local).contacts_enabled(false);
                self.phys.insert_impulse_joint(other, link, j);
            }
        }
        let (ox, oy, (min, max)) = centroid(strokes);
        let mut e = self.base_entity(id, recipe, cost, links[0], (ox, oy), ((max.x - min.x) as f32 / 2.0 / U, (max.y - min.y) as f32 / 2.0 / U));
        e.links = links;
        e.link_half = half;
        e
    }

    /// Remove the drawing under a point (world units). Returns its id.
    pub fn erase_at(&mut self, x: f32, y: f32) -> Option<u32> {
        self.erase_at_as(None, x, y)
    }

    /// Erase in a shared room: players may only erase their own drawings.
    pub fn erase_at_as(&mut self, owner: Option<u8>, x: f32, y: f32) -> Option<u32> {
        if let Some(log) = self.log.as_mut() {
            log.events.push(LogEvent::Erase { tick: self.tick, owner, x, y });
        }
        let p = Vector::new(x / U, y / U);
        let owners: BTreeMap<u32, u8> = self.entities.iter().map(|(id, e)| (*id, e.owner)).collect();
        let pred = |_h: ColliderHandle, c: &Collider| {
            c.user_data != 0 && owner.is_none_or(|o| owners.get(&(c.user_data as u32)) == Some(&o))
        };
        let filter = QueryFilter::default().predicate(&pred);
        let id = self.phys.project_point(p, 0.4, true, filter).and_then(|(ch, _)| self.phys.colliders.get(ch)).map(|c| c.user_data as u32)?;
        self.remove(id, "erased");
        Some(id)
    }

    fn remove(&mut self, id: u32, why: &str) {
        if let Some(e) = self.entities.remove(&id) {
            if e.links.is_empty() {
                self.phys.remove_body(e.body);
            } else {
                for l in e.links {
                    self.phys.remove_body(l);
                }
            }
            self.events.push(format!("{{\"type\":\"{why}\",\"id\":{id},\"species\":\"{}\"}}", e.recipe.species_name()));
        }
    }

    /// Advance one fixed 60 Hz tick.
    pub fn step(&mut self) {
        while self.scheduled.front().is_some_and(|e| e.tick() <= self.tick) {
            match self.scheduled.pop_front().unwrap() {
                LogEvent::Spawn { owner, strokes, recipe, .. } => {
                    if let (Ok(s), Some(r)) = (ink_geom::decode_strokes(&strokes), Recipe::decode(&recipe)) {
                        let _ = self.spawn_recipe_as(owner, s, r);
                    }
                }
                LogEvent::Erase { owner, x, y, .. } => {
                    self.erase_at_as(owner, x, y);
                }
            }
        }
        self.tick += 1;
        self.ink = (self.ink + ECONOMY_REFILL_PER_TICK as u64).min(ECONOMY_PAGE_BUDGET as u64);
        for v in self.ledgers.values_mut() {
            *v = (*v + ECONOMY_REFILL_PER_TICK as u64).min(ECONOMY_PAGE_BUDGET as u64);
        }
        self.think_and_move();
        self.bites();
        if self.tick % 4 == 0 {
            self.chemistry();
        }
        self.phys.step();
        self.cull();
    }

    fn cell_of(x: f32, y: f32) -> Option<usize> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (cx, cy) = (x as usize, y as usize);
        (cx < GRID_W && cy < GRID_H).then_some(cy * GRID_W + cx)
    }

    fn heat_at(&self, x: f32, y: f32) -> u8 {
        Self::cell_of(x, y).map(|i| self.heat[i]).unwrap_or(0)
    }

    fn think_and_move(&mut self) {
        let ids: Vec<u32> = self.entities.keys().copied().collect();
        // Positions of every creature, for senses.
        let others: Vec<(u32, f32, f32)> = self
            .entities
            .values()
            .filter(|e| e.creature.is_some())
            .map(|e| {
                let t = self.phys.bodies[e.body].translation();
                (e.id, t.x, t.y)
            })
            .collect();
        for id in ids {
            let tick = self.tick;
            let (body, ink) = {
                let e = &self.entities[&id];
                if e.creature.is_none() {
                    continue;
                }
                (e.body, e.ink)
            };
            let pos = self.phys.bodies[body].translation();
            let mut vel = self.phys.bodies[body].linvel();
            let mass = self.phys.bodies[body].mass();
            let hy = self.entities[&id].creature.as_ref().unwrap().hy;
            let ray = Ray::new(pos, Vector::new(0.0, 1.0));
            let filter = QueryFilter::default().exclude_rigid_body(body);
            let grounded = self.phys.cast_ray(&ray, hy + 0.18, true, filter).is_some();
            let heat_here = self.heat_at(pos.x, pos.y);
            let heat_l = self.heat_at(pos.x - 3.0, pos.y);
            let heat_r = self.heat_at(pos.x + 3.0, pos.y);

            // Utility AI: re-decide when the current action runs out.
            let mut c = self.entities.get_mut(&id).unwrap().creature.take().unwrap();
            c.grounded = grounded;
            if c.action_ticks == 0 {
                let mut best = (40 + self.rng.below(30) as i32, Action::Wander);
                let rest = if c.stamina < WING_STAMINA_TICKS as i32 / 3 { 75 } else { 15 + self.rng.below(30) as i32 };
                if rest > best.0 {
                    best = (rest, Action::Rest);
                }
                if c.can_fly && c.stamina > WING_STAMINA_TICKS as i32 / 2 {
                    let s = 45 + self.rng.below(40) as i32;
                    if s > best.0 {
                        best = (s, Action::Fly);
                    }
                }
                if c.bite > 0 {
                    let prey = others
                        .iter()
                        .filter(|o| o.0 != id)
                        .map(|o| (dist((o.1, o.2), (pos.x, pos.y)), o.0))
                        .filter(|(d, _)| *d < c.sense)
                        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                    if let Some((_, pid)) = prey {
                        let s = 55 + self.rng.below(30) as i32;
                        if s > best.0 {
                            best = (s, Action::Chase(pid));
                        }
                    }
                }
                if ink != Ink::Red && ink != Ink::Blue && heat_here as i64 > CHEMISTRY_HEAT_HURTS - 60 {
                    best = (100, Action::Flee);
                }
                if self.arena {
                    // Duels: always go for the nearest opponent.
                    let foe = others
                        .iter()
                        .filter(|o| o.0 != id)
                        .map(|o| (dist((o.1, o.2), (pos.x, pos.y)), o.0))
                        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                    if let Some((_, pid)) = foe {
                        best = (200, Action::Chase(pid));
                    }
                }
                c.action = best.1;
                c.jumps = 0;
                c.action_ticks = 60 + self.rng.below(120);
                c.target = match c.action {
                    Action::Wander => {
                        let d = self.rng.range(2.0, 10.0) * if self.rng.below(2) == 0 { -1.0 } else { 1.0 };
                        ((pos.x + d).clamp(1.5, WORLD_W_M - 1.5), pos.y)
                    }
                    Action::Fly => (self.rng.range(3.0, WORLD_W_M - 3.0), self.rng.range(4.0, 22.0)),
                    Action::Flee => (if heat_l < heat_r { pos.x - 6.0 } else { pos.x + 6.0 }, pos.y),
                    _ => (pos.x, pos.y),
                };
            }
            c.action_ticks = c.action_ticks.saturating_sub(1);
            if let Action::Chase(pid) = c.action {
                match others.iter().find(|o| o.0 == pid) {
                    Some(o) => c.target = (o.1, o.2),
                    None => c.action_ticks = 0,
                }
            }

            let flying = c.action == Action::Fly && c.stamina > 0;
            self.phys.bodies[body].set_gravity_scale(if flying { 0.0 } else if ink == Ink::White { 0.5 } else { 1.0 }, true);
            if flying {
                c.stamina -= 1;
                let (dx, dy) = (c.target.0 - pos.x, c.target.1 - pos.y);
                let d = (dx * dx + dy * dy).sqrt().max(0.001);
                let fs = WING_FLY_SPEED * (0.6 + c.lift);
                vel.x += (dx / d * fs - vel.x) * 0.06;
                vel.y += (dy / d * fs - vel.y) * 0.06 + sinf(c.flap) * 0.08;
                if dx.abs() > 0.2 {
                    c.facing = if dx > 0.0 { 1 } else { -1 };
                }
                if d < 0.8 {
                    c.target = (self.rng.range(3.0, WORLD_W_M - 3.0), self.rng.range(4.0, 22.0));
                }
                if c.stamina <= 0 {
                    c.action = Action::Rest;
                    c.action_ticks = 120;
                }
                c.flap += 0.45;
            } else {
                if grounded && c.action == Action::Rest {
                    c.stamina = (c.stamina + 3).min(WING_STAMINA_TICKS as i32);
                }
                let moving = matches!(c.action, Action::Wander | Action::Chase(_) | Action::Flee);
                let dx = c.target.0 - pos.x;
                let mut want = 0.0;
                if moving {
                    if dx.abs() < 0.4 && !matches!(c.action, Action::Chase(_)) {
                        c.action = Action::Rest;
                        c.action_ticks = 40 + self.rng.below(60);
                    } else {
                        c.facing = if dx > 0.0 { 1 } else { -1 };
                        want = c.facing as f32 * c.speed * if c.action == Action::Flee { 1.3 } else { 1.0 };
                    }
                }
                if (pos.x < 1.2 && want < 0.0) || (pos.x > WORLD_W_M - 1.2 && want > 0.0) {
                    c.action_ticks = 0;
                    want = 0.0;
                }
                if c.legs == 0 && want != 0.0 {
                    // Slither-hop: no legs, small regular hops.
                    c.hop_timer += 1;
                    if grounded && c.hop_timer as i64 >= SLITHER_HOP_EVERY {
                        c.hop_timer = 0;
                        vel.y = -SLITHER_HOP_IMPULSE;
                    }
                }
                let accel = LEG_ACCEL * if grounded { 1.0 } else { 0.25 };
                vel.x += (want - vel.x) * accel;
                // Stuck against something: jump, then give up and turn around.
                if grounded && want != 0.0 && vel.x.abs() < 0.2 * c.speed {
                    c.stuck += 1;
                    if c.stuck > 16 {
                        c.stuck = 0;
                        if c.jump > 0.0 && c.jumps < 2 {
                            vel.y = -c.jump;
                            c.jumps += 1;
                        } else {
                            c.target.0 = pos.x - c.facing as f32 * 6.0;
                            c.facing = -c.facing;
                            c.jumps = 0;
                        }
                    }
                } else {
                    c.stuck = 0;
                }
                if c.can_fly && !grounded {
                    c.flap += 0.3;
                    vel.y = vel.y.min(3.0 * (1.2 - c.lift).max(0.4));
                } else {
                    c.flap += 0.05;
                }
                if grounded {
                    c.phase += vel.x.abs() * 0.12;
                }
            }
            if c.cooldown > 0 {
                c.cooldown -= 1;
            }
            if c.biting > 0 {
                c.biting -= 1;
            }
            let _ = mass;
            self.phys.bodies[body].set_linvel(vel, true);
            self.animate(&mut c, id, tick, vel.x);
            self.entities.get_mut(&id).unwrap().creature = Some(c);
        }
    }

    fn animate(&self, c: &mut Creature, id: u32, tick: u32, vx: f32) {
        let e = &self.entities[&id];
        let walk = (vx.abs() / c.speed.max(0.1) * 1.4).min(1.0);
        let t = tick as f32;
        for (i, m) in e.recipe.marks.iter().enumerate() {
            c.mark_values[i] = match m.kind {
                MarkKind::Leg => {
                    if c.grounded {
                        sinf(c.phase + (c.mark_param[i] as i32 % 2) as f32 * core::f32::consts::PI) * 0.5 * walk
                    } else {
                        0.3 * if c.mark_param[i] as i32 % 2 == 0 { 1.0 } else { -1.0 }
                    }
                }
                MarkKind::Wing => {
                    let amp = if c.grounded && c.action != Action::Fly { 0.12 } else { 0.65 };
                    c.mark_param[i] * sinf(c.flap) * amp
                }
                MarkKind::Tail => sinf(t * 0.09 + id as f32) * 0.22,
                MarkKind::Head => sinf(c.phase * 2.0) * 0.05 + if c.biting > 0 { 0.25 * sinf(c.biting as f32 * 0.5) } else { 0.0 },
                MarkKind::Spike => if c.biting > 0 { 0.35 * sinf(c.biting as f32 * 0.8) } else { 0.0 },
                MarkKind::Eye => {
                    if (tick + id * 53) % 200 < 7 { 0.1 } else { 1.0 }
                }
                MarkKind::Body => sinf(c.phase * 2.0) * 0.025 * walk,
            };
        }
    }

    fn bites(&mut self) {
        let mut hits: Vec<(u32, u32, i32, i8)> = Vec::new();
        for (id, e) in &self.entities {
            let Some(c) = &e.creature else { continue };
            // In the arena, creatures without spikes still ram for a little damage.
            let bite = if self.arena { c.bite.max(5) } else { c.bite };
            if bite <= 0 || c.cooldown > 0 {
                continue;
            }
            let p = self.phys.bodies[e.body].translation();
            for (oid, o) in &self.entities {
                if oid == id {
                    continue;
                }
                let Some(oc) = &o.creature else { continue };
                let q = self.phys.bodies[o.body].translation();
                let (dx, dy) = (q.x - p.x, q.y - p.y);
                if dx.abs() < c.hx + oc.hx + SPIKE_BITE_REACH && dy.abs() < c.hy + oc.hy && (dx >= 0.0) == (c.facing > 0) {
                    hits.push((*id, *oid, bite, c.facing));
                    break;
                }
            }
        }
        for (a, b, dmg, facing) in hits {
            if let Some(c) = self.entities.get_mut(&a).and_then(|e| e.creature.as_mut()) {
                c.cooldown = SPIKE_BITE_COOLDOWN as u16;
                c.biting = 20;
            }
            if let Some(t) = self.entities.get_mut(&b) {
                t.hp -= dmg;
                let bal = t.creature.as_ref().map(|c| c.balance).unwrap_or(1.0);
                let body = t.body;
                let mut v = self.phys.bodies[body].linvel();
                v.x += facing as f32 * 4.0 / bal;
                v.y -= 3.0 / bal;
                self.phys.bodies[body].set_linvel(v, true);
                self.events.push(format!("{{\"type\":\"bite\",\"by\":{a},\"target\":{b},\"damage\":{dmg}}}"));
            }
        }
    }

    /// Ink chemistry on a coarse integer grid (1 cell = 1 m): red raises heat,
    /// heat ignites green, blue extinguishes, burning things spread heat.
    fn chemistry(&mut self) {
        // Emit.
        let mut covers: Vec<(u32, Ink, i32, Vec<usize>)> = Vec::new();
        for e in self.entities.values() {
            let mut cells = Vec::new();
            let bodies: Vec<RigidBodyHandle> = if e.links.is_empty() { vec![e.body] } else { e.links.clone() };
            let (hx, hy) = if e.links.is_empty() { e.half } else { (0.3, 0.3) };
            for b in bodies {
                let t = self.phys.bodies[b].translation();
                let (x0, x1) = ((t.x - hx).max(0.0) as usize, ((t.x + hx).max(0.0) as usize).min(GRID_W - 1));
                let (y0, y1) = ((t.y - hy).max(0.0) as usize, ((t.y + hy).max(0.0) as usize).min(GRID_H - 1));
                for y in y0..=y1.max(y0) {
                    for x in x0..=x1.max(x0) {
                        let i = y.min(GRID_H - 1) * GRID_W + x.min(GRID_W - 1);
                        if !cells.contains(&i) {
                            cells.push(i);
                        }
                    }
                }
            }
            covers.push((e.id, e.ink, e.burning, cells));
        }
        for (_, ink, burning, cells) in &covers {
            for &i in cells {
                match ink {
                    Ink::Red => self.heat[i] = self.heat[i].saturating_add(RED_HEAT_EMIT as u8),
                    Ink::Blue => {
                        self.wet[i] = BLUE_WET_EMIT as u8;
                        self.heat[i] = 0;
                    }
                    _ => {}
                }
                if *burning > 0 {
                    self.heat[i] = self.heat[i].saturating_add(40);
                }
            }
        }
        // Diffuse: heat spreads and rises, then decays; wetness damps it.
        let old = self.heat.clone();
        for y in 0..GRID_H {
            for x in 0..GRID_W {
                let at = |xx: isize, yy: isize| -> u32 {
                    if xx < 0 || yy < 0 || xx >= GRID_W as isize || yy >= GRID_H as isize { 0 } else { old[yy as usize * GRID_W + xx as usize] as u32 }
                };
                let (xi, yi) = (x as isize, y as isize);
                let sum = at(xi, yi) * 4 + at(xi - 1, yi) + at(xi + 1, yi) + at(xi, yi - 1) + at(xi, yi + 1) * 2;
                let i = y * GRID_W + x;
                let mut h = (sum / 9) as u8;
                h = h.saturating_sub(CHEMISTRY_HEAT_DECAY as u8);
                if self.wet[i] > 60 {
                    h /= 4;
                }
                self.heat[i] = h;
                self.wet[i] = self.wet[i].saturating_sub(CHEMISTRY_WET_DECAY as u8);
            }
        }
        // React.
        for (id, ink, _, cells) in covers {
            let hot = cells.iter().map(|&i| self.heat[i]).max().unwrap_or(0) as i64;
            let wet = cells.iter().map(|&i| self.wet[i]).max().unwrap_or(0);
            let e = self.entities.get_mut(&id).unwrap();
            if ink == Ink::Green && e.burning == 0 && hot >= GREEN_IGNITE_HEAT && wet < 60 {
                e.burning = GREEN_BURN_TICKS as i32;
                self.events.push(format!("{{\"type\":\"ignite\",\"id\":{id}}}"));
            }
            if e.burning > 0 {
                if wet >= 60 {
                    e.burning = 0;
                    self.events.push(format!("{{\"type\":\"extinguish\",\"id\":{id}}}"));
                } else {
                    e.burning -= 4;
                    e.hp -= 2;
                    if e.burning <= 0 {
                        e.hp = 0;
                    }
                }
            }
            if e.creature.is_some() && ink != Ink::Red && hot > CHEMISTRY_HEAT_HURTS {
                e.hp -= CHEMISTRY_BURN_DAMAGE as i32 * 4;
            }
        }
    }

    fn cull(&mut self) {
        let dead: Vec<(u32, bool)> = self
            .entities
            .values()
            .filter(|e| {
                let t = self.phys.bodies[e.body].translation();
                e.hp <= 0 || t.y > WORLD_H as f32 / U + 4.0 || !t.x.is_finite()
            })
            .map(|e| (e.id, e.ink == Ink::Green && e.hp <= 0))
            .collect();
        for (id, burned) in dead {
            self.remove(id, if burned { "burned" } else { "faded" });
        }
    }

    /// 64-bit hash of the whole simulation state.
    pub fn state_hash(&self) -> u64 {
        let mut h = Fnv::default();
        h.u32(self.tick);
        h.u64(self.rng.0);
        h.u64(self.ink);
        for (p, v) in &self.ledgers {
            h.byte(*p);
            h.u64(*v);
        }
        for e in self.entities.values() {
            h.u32(e.id);
            h.u32(e.hp as u32);
            h.u32(e.burning as u32);
            let bodies: Vec<RigidBodyHandle> = if e.links.is_empty() { vec![e.body] } else { e.links.clone() };
            for b in bodies {
                let rb = &self.phys.bodies[b];
                let t = rb.translation();
                let v = rb.linvel();
                h.f32(t.x);
                h.f32(t.y);
                h.f32(rb.rotation().angle());
                h.f32(v.x);
                h.f32(v.y);
            }
            if let Some(c) = &e.creature {
                h.f32(c.phase);
                h.u32(c.stamina as u32);
                h.byte(c.facing as u8);
            }
        }
        h.bytes(&self.heat);
        h.bytes(&self.wet);
        h.0
    }

    /// Render snapshot: `[tick, n, ink, then per entity: id, kind, ink, x, y,
    /// angle, hp_frac, flags, n_extra, extra…]`. Positions in world units.
    /// Creature extras are per-Mark values; rope extras are link points.
    /// flags: 1 burning, 2 flying, 4 facing flipped from the drawing.
    pub fn snapshot(&self, out: &mut Vec<f32>) {
        out.clear();
        out.push(self.tick as f32);
        out.push(self.entities.len() as f32);
        out.push(self.ink as f32 / 1_000_000.0);
        for e in self.entities.values() {
            let rb = &self.phys.bodies[e.body];
            let t = rb.translation();
            out.push(e.id as f32);
            out.push(e.kind as u8 as f32);
            out.push(e.ink as u8 as f32);
            out.push(t.x * U);
            out.push(t.y * U);
            out.push(rb.rotation().angle());
            out.push(e.hp.max(0) as f32 / e.max_hp.max(1) as f32);
            let mut flags = 0u32;
            if e.burning > 0 {
                flags |= 1;
            }
            if let Some(c) = &e.creature {
                if c.action == Action::Fly && !c.grounded {
                    flags |= 2;
                }
                if c.facing != e.recipe.facing {
                    flags |= 4;
                }
                out.push(flags as f32);
                out.push(c.mark_values.len() as f32);
                out.extend_from_slice(&c.mark_values);
            } else if !e.links.is_empty() {
                out.push(flags as f32);
                out.push(((e.links.len() + 1) * 2) as f32);
                for (k, l) in e.links.iter().enumerate() {
                    let b = &self.phys.bodies[*l];
                    let pose = b.position();
                    if k == 0 {
                        let a = pose.transform_point(Vector::new(-e.link_half, 0.0));
                        out.push(a.x * U);
                        out.push(a.y * U);
                    }
                    let z = pose.transform_point(Vector::new(e.link_half, 0.0));
                    out.push(z.x * U);
                    out.push(z.y * U);
                }
            } else {
                out.push(flags as f32);
                out.push(0.0);
            }
        }
    }

    pub fn drain_events(&mut self) -> Vec<String> {
        std::mem::take(&mut self.events)
    }
}

/// The player's one-tap correction of a reading. Invalid corrections (a rope
/// from several strokes, a creature without a body) leave the reading as is.
pub fn apply_override(mut recipe: Recipe, k: Kind, n_strokes: usize) -> Recipe {
    let valid = match k {
        Kind::Creature | Kind::Boulder => recipe.body().is_some(),
        Kind::Rope => n_strokes == 1,
        Kind::Rigid => true,
    };
    if valid {
        recipe.kind = k;
        if k == Kind::Rigid || k == Kind::Rope {
            recipe.marks.clear();
        }
    }
    recipe
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0) * (a.0 - b.0) + (a.1 - b.1) * (a.1 - b.1)).sqrt()
}

/// Average of all points (world units) and the bounding box.
fn centroid(strokes: &[Stroke]) -> (f32, f32, (P, P)) {
    let (mut sx, mut sy, mut n) = (0i64, 0i64, 0i64);
    for s in strokes {
        for p in &s.pts {
            sx += p.x as i64;
            sy += p.y as i64;
            n += 1;
        }
    }
    let bb = ink_geom::bbox_all(strokes);
    ((sx / n.max(1)) as f32, (sy / n.max(1)) as f32, bb)
}

/// The duel arena: a flat floor between two walls.
fn arena_terrain() -> Vec<(f32, f32)> {
    let w = WORLD_W as f32;
    let mut pts = vec![(0.0, 0.0), (0.0, 1800.0)];
    let mut x = 256.0;
    while x < w {
        pts.push((x, 1800.0));
        x += 256.0;
    }
    pts.push((w, 1800.0));
    pts.push((w, 0.0));
    pts
}

/// The Page's ground: rolling graphite hills with a chasm, walled in.
fn gen_terrain(rng: &mut Rng) -> Vec<(f32, f32)> {
    let (p1, p2, p3) = (rng.range(0.0, 6.28), rng.range(0.0, 6.28), rng.range(0.0, 6.28));
    let h = |x: f32| -> f32 {
        1840.0 + 80.0 * sinf(x / 4096.0 * 9.0 + p1) + 34.0 * sinf(x / 4096.0 * 23.0 + p2) + 10.0 * sinf(x / 4096.0 * 61.0 + p3)
    };
    let (gap0, gap1) = (2300.0f32, 2720.0f32);
    let w = WORLD_W as f32;
    let top = 0.0;
    let mut pts = vec![(0.0, top), (0.0, h(0.0))];
    let mut x = 48.0;
    while x < w {
        if x > gap0 && x < gap1 {
            pts.push((gap0, h(gap0)));
            pts.push((gap0 + 30.0, WORLD_H as f32 - 50.0));
            pts.push((gap1 - 30.0, WORLD_H as f32 - 50.0));
            pts.push((gap1, h(gap1)));
            x = gap1 + 48.0;
            continue;
        }
        pts.push((x, h(x)));
        x += 48.0;
    }
    pts.push((w, h(w)));
    pts.push((w, top));
    pts
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_reader::samples::*;

    fn run(w: &mut World, n: u32) {
        for _ in 0..n {
            w.step();
        }
    }

    #[test]
    fn a_four_legged_creature_walks() {
        let mut w = World::new(1);
        let info = w.spawn(quadruped(Ink::Graphite, 900, 1600), None).unwrap();
        let start = w.phys.bodies[w.entities[&info.id].body].translation();
        let mut max_dx: f32 = 0.0;
        for _ in 0..600 {
            w.step();
            let p = w.phys.bodies[w.entities[&info.id].body].translation();
            max_dx = max_dx.max((p.x - start.x).abs());
        }
        assert!(max_dx > 1.5, "creature barely moved: {max_dx}");
        let c = w.entities[&info.id].creature.as_ref().unwrap();
        assert_eq!(c.legs, 4);
    }

    #[test]
    fn a_bird_can_fly() {
        let mut w = World::new(2);
        let info = w.spawn(bird(Ink::Graphite, 900, 1500), None).unwrap();
        assert!(w.entities[&info.id].creature.as_ref().unwrap().can_fly);
        let mut min_y = f32::MAX;
        for _ in 0..900 {
            w.step();
            min_y = min_y.min(w.phys.bodies[w.entities[&info.id].body].translation().y);
        }
        assert!(min_y < 20.0, "bird never got airborne, min y {min_y}");
    }

    #[test]
    fn ink_is_spent_and_capped() {
        let mut w = World::new(3);
        let before = w.ink;
        let info = w.spawn(plank(Ink::Graphite, 200, 1500, 600), None).unwrap();
        assert_eq!(w.ink, before - info.cost);
        let huge = vec![ink_geom::stroke(Ink::White, &[(0, 0), (4000, 0), (4000, 2000), (0, 2000), (0, 10)])];
        assert!(matches!(w.spawn(huge, None), Err(SpawnError::OverCanvasCap { .. })));
    }

    #[test]
    fn red_ink_burns_green_ink() {
        let mut w = World::new(4);
        let g = w.spawn(boulder(Ink::Green, 1000, 1700, 60), None).unwrap();
        w.spawn(boulder(Ink::Red, 1060, 1700, 60), None).unwrap();
        run(&mut w, 900);
        assert!(!w.entities.contains_key(&g.id), "green boulder survived the fire");
        assert!(w.drain_events().iter().any(|e| e.contains("burned")));
    }

    #[test]
    fn rope_pins_across_the_chasm() {
        let mut w = World::new(5);
        let (gy0, gy1) = (w.terrain.iter().find(|p| p.0 == 2300.0).unwrap().1, w.terrain.iter().find(|p| p.0 == 2720.0).unwrap().1);
        let s = vec![ink_geom::stroke(Ink::Graphite, &[(2296, gy0 as i16 - 4), (2400, gy0 as i16 + 40), (2510, gy0 as i16 + 60), (2620, gy1 as i16 + 40), (2724, gy1 as i16 - 4)])];
        let info = w.spawn(s, Some(Kind::Rope)).unwrap();
        run(&mut w, 300);
        let e = &w.entities[&info.id];
        let mid = w.phys.bodies[e.links[e.links.len() / 2]].translation();
        assert!(mid.y * U < WORLD_H as f32 - 300.0, "bridge fell into the chasm: {}", mid.y * U);
    }

    #[test]
    fn a_logged_page_replays_to_the_same_state() {
        let mut live = World::new(77);
        live.log = Some(Log::new(Mode::Page, 77));
        for t in 0..900u32 {
            match t {
                10 => drop(live.spawn(quadruped(Ink::Graphite, 900, 1600), None)),
                200 => drop(live.spawn(boulder(Ink::Green, 1500, 1500, 60), None)),
                220 => drop(live.spawn(boulder(Ink::Red, 1600, 1500, 60), None)),
                400 => drop(live.erase_at(900.0, 1600.0)),
                _ => {}
            }
            live.step();
        }
        let log = Log::decode(&live.log.as_ref().unwrap().encode()).unwrap();
        assert!(log.events.len() >= 3);
        let mut replay = World::from_log(&log);
        while replay.tick < live.tick {
            replay.step();
        }
        assert_eq!(replay.state_hash(), live.state_hash());
    }

    #[test]
    fn simulation_is_deterministic() {
        let a = golden::run(1200);
        let b = golden::run(1200);
        assert_eq!(a, b);
    }
}
