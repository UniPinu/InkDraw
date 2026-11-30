//! ink-wasm: the WASM facade the client loads in a Web Worker.
//!
//! A plain C ABI with no generated glue: the worker writes inputs into memory
//! obtained from `ink_alloc`, calls an export, and reads results back through
//! `ink_out_ptr`/`ink_out_len` (JSON) or `ink_snapshot_ptr` (f32s). One world
//! per instance.

use std::cell::RefCell;

use ink_core::duel::{self, Fighter};
use ink_core::log::{Log, LogError, Mode};
use ink_core::{golden, SpawnError, World, GRID_H, GRID_W};
use ink_geom::decode_strokes;
use ink_reader::{read, Kind, Recipe};

struct State {
    world: World,
    seed: u32,
    /// The player's own page, set aside while a duel or clip plays.
    saved: Option<(World, u32)>,
    out: Vec<u8>,
    snap: Vec<f32>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let st = s.get_or_insert_with(|| State { world: World::new(1), seed: 1, saved: None, out: Vec::new(), snap: Vec::new() });
        f(st)
    })
}

fn set_out(st: &mut State, s: String) -> u32 {
    st.out = s.into_bytes();
    st.out.len() as u32
}

fn input<'a>(ptr: *const u8, len: u32) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        return &[];
    }
    // SAFETY: the caller passes a region it obtained from `ink_alloc` and filled.
    unsafe { std::slice::from_raw_parts(ptr, len as usize) }
}

#[no_mangle]
pub extern "C" fn ink_alloc(len: u32) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len as usize);
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

#[no_mangle]
pub extern "C" fn ink_free(ptr: *mut u8, len: u32) {
    if !ptr.is_null() {
        // SAFETY: matches the allocation made by `ink_alloc` with the same length.
        unsafe { drop(Vec::from_raw_parts(ptr, 0, len as usize)) }
    }
}

#[no_mangle]
pub extern "C" fn ink_out_ptr() -> *const u8 {
    with(|s| s.out.as_ptr())
}

#[no_mangle]
pub extern "C" fn ink_out_len() -> u32 {
    with(|s| s.out.len() as u32)
}

fn info_json(world: &World, seed: u32, mode: &str) -> String {
    let terrain: Vec<String> = world.terrain.iter().map(|(x, y)| format!("[{x},{y}]")).collect();
    format!(
            "{{\"seed\":{seed},\"mode\":\"{mode}\",\"coreVersion\":\"{}\",\"readerVersion\":{},\"balanceHash\":\"{:016x}\",\"gridW\":{GRID_W},\"gridH\":{GRID_H},\"pageBudget\":{},\"canvasCap\":{},\"inkCost\":[{}],\"terrain\":[{}]}}",
            ink_core::CORE_VERSION,
            ink_reader::READER_VERSION,
            ink_core::balance::BALANCE_HASH,
            ink_core::balance::ECONOMY_PAGE_BUDGET,
            ink_core::balance::ECONOMY_CANVAS_CAP,
            ink_core::INK_COST.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(","),
            terrain.join(",")
    )
}

/// Start a fresh Page (recording its input log, for clips). Returns the JSON
/// length of the init info in the out buffer.
#[no_mangle]
pub extern "C" fn ink_world_new(seed: u32) -> u32 {
    with(|s| {
        s.saved = None;
        s.world = World::new(seed as u64);
        s.world.log = Some(Log::new(Mode::Page, seed as u64));
        s.seed = seed;
        let j = info_json(&s.world, seed, "page");
        set_out(s, j)
    })
}

/// The page's input log so far, as bytes in the out buffer.
#[no_mangle]
pub extern "C" fn ink_log_export() -> u32 {
    with(|s| {
        s.out = s.world.log.as_ref().map(|l| l.encode()).unwrap_or_default();
        s.out.len() as u32
    })
}

/// Replace the world with a replay of a log (a clip), setting the player's
/// page aside. Returns info JSON (or `{"error":…}`).
#[no_mangle]
pub extern "C" fn ink_load_log(ptr: *const u8, len: u32) -> u32 {
    let buf = input(ptr, len);
    with(|s| match Log::decode(buf) {
        Ok(log) => {
            let w = World::from_log(&log);
            let prev = std::mem::replace(&mut s.world, w);
            if s.saved.is_none() {
                s.saved = Some((prev, s.seed));
            }
            let mode = if log.mode == Mode::Arena { "arena" } else { "page" };
            let j = info_json(&s.world, log.seed as u32, mode);
            set_out(s, j)
        }
        Err(LogError::WrongBalance) => set_out(s, "{\"error\":\"recorded with a different game version\"}".into()),
        Err(LogError::Malformed) => set_out(s, "{\"error\":\"malformed log\"}".into()),
    })
}

/// Step the current world (headless, no snapshots) until `tick`.
#[no_mangle]
pub extern "C" fn ink_fast_forward(tick: u32) {
    with(|s| {
        while s.world.tick < tick {
            s.world.step();
        }
    })
}

/// Go back to the player's own page after a duel or clip. Returns info JSON
/// length, or 0 if there was nothing to restore.
#[no_mangle]
pub extern "C" fn ink_restore_page() -> u32 {
    with(|s| match s.saved.take() {
        Some((w, seed)) => {
            s.world = w;
            s.seed = seed;
            let j = info_json(&s.world, seed, "page");
            set_out(s, j)
        }
        None => 0,
    })
}

fn fighter(strokes: &[u8], recipe: &[u8]) -> Option<Fighter> {
    let strokes = decode_strokes(strokes).ok()?;
    let recipe = Recipe::decode(recipe)?;
    recipe.check_against(&strokes).then_some(Fighter { strokes, recipe })
}

/// Set up a duel arena (the page is set aside). Returns info JSON length.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn ink_duel_setup(seed: u32, a_s: *const u8, a_sl: u32, a_r: *const u8, a_rl: u32, b_s: *const u8, b_sl: u32, b_r: *const u8, b_rl: u32) -> u32 {
    let (a, b) = (fighter(input(a_s, a_sl), input(a_r, a_rl)), fighter(input(b_s, b_sl), input(b_r, b_rl)));
    with(|s| {
        let (Some(a), Some(b)) = (a, b) else { return set_out(s, "{\"error\":\"bad fighter\"}".into()) };
        let w = duel::setup(seed as u64, &a, &b);
        let prev = std::mem::replace(&mut s.world, w);
        if s.saved.is_none() {
            s.saved = Some((prev, s.seed));
        }
        let j = info_json(&s.world, seed, "arena");
        set_out(s, j)
    })
}

/// Duel status JSON: `{"done":false}` or the result.
#[no_mangle]
pub extern "C" fn ink_duel_status() -> u32 {
    with(|s| {
        let j = match duel::status(&s.world) {
            None => "{\"done\":false}".to_string(),
            Some(r) => format!(
                "{{\"done\":true,\"winner\":{},\"ticks\":{},\"hash\":\"{:016x}\",\"hp\":[{},{}]}}",
                r.winner.map(|w| w.to_string()).unwrap_or_else(|| "null".into()),
                r.ticks,
                r.hash,
                r.hp[0],
                r.hp[1]
            ),
        };
        set_out(s, j)
    })
}

/// Drawings that entered the world from a replay or duel since the last
/// call: `[{"id","origin","recipe","strokes":[{"ink","pts":[x,y,…]}]}]`.
#[no_mangle]
pub extern "C" fn ink_feed() -> u32 {
    with(|s| {
        let Some(feed) = s.world.feed.as_mut() else { return set_out(s, "[]".into()) };
        let items: Vec<(u32, Vec<u8>)> = std::mem::take(feed);
        let mut parts = Vec::new();
        for (id, bytes) in items {
            let Some(e) = s.world.entities.get(&id) else { continue };
            let strokes = decode_strokes(&bytes).unwrap_or_default();
            let st: Vec<String> = strokes
                .iter()
                .map(|st| {
                    let pts: Vec<String> = st.pts.iter().map(|p| format!("{},{}", p.x, p.y)).collect();
                    format!("{{\"ink\":{},\"pts\":[{}]}}", st.ink as u8, pts.join(","))
                })
                .collect();
            parts.push(format!(
                "{{\"id\":{id},\"owner\":{},\"origin\":[{},{}],\"recipe\":{},\"strokes\":[{}]}}",
                e.owner,
                e.origin.0,
                e.origin.1,
                e.recipe.to_json(),
                st.join(",")
            ));
        }
        set_out(s, format!("[{}]", parts.join(",")))
    })
}

/// Read a drawing without placing it (the on-device guess shown while drying).
/// Returns JSON `{cost, recipe}` length, or 0 if the strokes are malformed.
#[no_mangle]
pub extern "C" fn ink_read(ptr: *const u8, len: u32) -> u32 {
    let buf = input(ptr, len);
    with(|s| match decode_strokes(buf) {
        Ok(strokes) => {
            let cost = World::cost_of(&strokes);
            let r = read(&strokes);
            set_out(s, format!("{{\"cost\":{cost},\"recipe\":{}}}", r.to_json()))
        }
        Err(_) => set_out(s, String::new()),
    })
}

/// Place a drawing. `kind` is 255 for "as read", else a Kind override.
/// Returns the JSON length; the JSON has `ok`, and either the spawn info or an error.
#[no_mangle]
pub extern "C" fn ink_spawn(ptr: *const u8, len: u32, kind: u32) -> u32 {
    let buf = input(ptr, len);
    with(|s| {
        let strokes = match decode_strokes(buf) {
            Ok(v) => v,
            Err(e) => return set_out(s, format!("{{\"ok\":false,\"error\":\"{e:?}\"}}")),
        };
        let ov = if kind == 255 { None } else { Kind::from_u8(kind as u8) };
        let res = s.world.spawn(strokes, ov);
        spawn_out(s, res)
    })
}

/// Place a drawing from a binary recipe (one confirmed by the vision Reader).
#[no_mangle]
pub extern "C" fn ink_spawn_recipe(sptr: *const u8, slen: u32, rptr: *const u8, rlen: u32) -> u32 {
    let sbuf = input(sptr, slen);
    let rbuf = input(rptr, rlen);
    with(|s| {
        let strokes = match decode_strokes(sbuf) {
            Ok(v) => v,
            Err(e) => return set_out(s, format!("{{\"ok\":false,\"error\":\"{e:?}\"}}")),
        };
        let Some(recipe) = Recipe::decode(rbuf) else {
            return set_out(s, "{\"ok\":false,\"error\":\"bad_recipe\"}".into());
        };
        let res = s.world.spawn_recipe(strokes, recipe);
        spawn_out(s, res)
    })
}

fn spawn_out(s: &mut State, res: Result<ink_core::SpawnInfo, SpawnError>) -> u32 {
    match res {
            Ok(info) => {
                let recipe = s.world.entities[&info.id].recipe.to_json();
                set_out(
                    s,
                    format!(
                        "{{\"ok\":true,\"id\":{},\"cost\":{},\"origin\":[{},{}],\"recipe\":{recipe}}}",
                        info.id, info.cost, info.origin.0, info.origin.1
                    ),
                )
            }
            Err(SpawnError::NotEnoughInk { need, have }) => {
                set_out(s, format!("{{\"ok\":false,\"error\":\"not_enough_ink\",\"need\":{need},\"have\":{have}}}"))
            }
            Err(SpawnError::OverCanvasCap { need, cap }) => {
                set_out(s, format!("{{\"ok\":false,\"error\":\"over_canvas_cap\",\"need\":{need},\"cap\":{cap}}}"))
            }
            Err(SpawnError::Empty) => set_out(s, "{\"ok\":false,\"error\":\"empty\"}".into()),
            Err(SpawnError::BadRecipe) => set_out(s, "{\"ok\":false,\"error\":\"bad_recipe\"}".into()),
    }
}

/// Erase the drawing at a world point. Returns its id, or 0.
#[no_mangle]
pub extern "C" fn ink_erase(x: f32, y: f32) -> u32 {
    with(|s| s.world.erase_at(x, y).unwrap_or(0))
}

#[no_mangle]
pub extern "C" fn ink_step(n: u32) {
    with(|s| {
        for _ in 0..n {
            s.world.step();
        }
    })
}

#[no_mangle]
pub extern "C" fn ink_tick() -> u32 {
    with(|s| s.world.tick)
}

#[no_mangle]
pub extern "C" fn ink_state_hash() -> u64 {
    with(|s| s.world.state_hash())
}

/// Build the render snapshot; returns its length in f32s.
#[no_mangle]
pub extern "C" fn ink_snapshot() -> u32 {
    with(|s| {
        let mut snap = std::mem::take(&mut s.snap);
        s.world.snapshot(&mut snap);
        s.snap = snap;
        s.snap.len() as u32
    })
}

#[no_mangle]
pub extern "C" fn ink_snapshot_ptr() -> *const f32 {
    with(|s| s.snap.as_ptr())
}

#[no_mangle]
pub extern "C" fn ink_heat_ptr() -> *const u8 {
    with(|s| s.world.heat.as_ptr())
}

#[no_mangle]
pub extern "C" fn ink_wet_ptr() -> *const u8 {
    with(|s| s.world.wet.as_ptr())
}

/// Drain gameplay events as a JSON array into the out buffer.
#[no_mangle]
pub extern "C" fn ink_events() -> u32 {
    with(|s| {
        let ev = s.world.drain_events();
        set_out(s, format!("[{}]", ev.join(",")))
    })
}

/// Run the golden session in a separate world; does not touch the Page.
#[no_mangle]
pub extern "C" fn ink_golden(ticks: u32) -> u64 {
    golden::run(ticks)
}
