//! ink-wasm: the WASM facade the client loads in a Web Worker.
//!
//! A plain C ABI with no generated glue: the worker writes inputs into memory
//! obtained from `ink_alloc`, calls an export, and reads results back through
//! `ink_out_ptr`/`ink_out_len` (JSON) or `ink_snapshot_ptr` (f32s). One world
//! per instance.

use std::cell::RefCell;

use ink_core::{golden, SpawnError, World, GRID_H, GRID_W};
use ink_geom::decode_strokes;
use ink_reader::{read, Kind, Recipe};

struct State {
    world: World,
    out: Vec<u8>,
    snap: Vec<f32>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let st = s.get_or_insert_with(|| State { world: World::new(1), out: Vec::new(), snap: Vec::new() });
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

/// Start a fresh Page. Returns the JSON length of the init info in the out buffer.
#[no_mangle]
pub extern "C" fn ink_world_new(seed: u32) -> u32 {
    with(|s| {
        s.world = World::new(seed as u64);
        let terrain: Vec<String> = s.world.terrain.iter().map(|(x, y)| format!("[{x},{y}]")).collect();
        let j = format!(
            "{{\"seed\":{seed},\"coreVersion\":\"{}\",\"readerVersion\":{},\"balanceHash\":\"{:016x}\",\"gridW\":{GRID_W},\"gridH\":{GRID_H},\"pageBudget\":{},\"canvasCap\":{},\"inkCost\":[{}],\"terrain\":[{}]}}",
            ink_core::CORE_VERSION,
            ink_reader::READER_VERSION,
            ink_core::balance::BALANCE_HASH,
            ink_core::balance::ECONOMY_PAGE_BUDGET,
            ink_core::balance::ECONOMY_CANVAS_CAP,
            ink_core::INK_COST.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(","),
            terrain.join(",")
        );
        set_out(s, j)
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
