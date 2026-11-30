//! Duels and clips.
//!
//! A duel is resolved by the server's own simulation, so results for the
//! ladder can't be forged. The response carries everything a client needs to
//! replay the identical fight (both fighters and the seed) and the final state
//! hash to verify it against. Each duel is also stored as a clip.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ink_core::duel::{self, Fighter};
use ink_core::log::Log;
use ink_geom::{canonical_hash, decode_strokes, encode_strokes, Ink, Stroke};
use ink_reader::{read, Recipe, READER_VERSION};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::store::{Clip, DuelRow, Store};
use crate::vision::VISION_READER_VERSION;
use crate::glicko::{self, Rating};
use crate::identity::MaybeAuth;
use crate::{bad, stored, ApiError, Shared};

/// Clips are 15-second windows; allow a little slack for timing.
pub const MAX_CLIP_TICKS: u32 = 20 * 60;

pub fn random_id() -> String {
    const A: &[u8] = b"23456789abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ";
    let mut b = [0u8; 10];
    getrandom::fill(&mut b).expect("os randomness");
    b.iter().map(|x| A[*x as usize % A.len()] as char).collect()
}

fn random_u32() -> u32 {
    let mut b = [0u8; 4];
    getrandom::fill(&mut b).expect("os randomness");
    u32::from_le_bytes(b)
}

/// The recipe a stored drawing plays with: the vision reading if there is
/// one, else the on-device reading (stored now if new).
pub async fn recipe_for(store: &Store, strokes: &[Stroke], wire: &[u8]) -> anyhow::Result<Option<Recipe>> {
    let hash = canonical_hash(strokes);
    store.put_drawing(hash, wire).await?;
    if store.get_guardian(hash).await?.is_some_and(|g| g.verdict == "block") {
        return Ok(None);
    }
    for v in [VISION_READER_VERSION, READER_VERSION] {
        if let Some(r) = store.get_recipe(hash, v).await? {
            return Ok(Recipe::decode(&r.recipe));
        }
    }
    let r = read(strokes);
    store.put_recipe(hash, READER_VERSION, stored(&r, "on-device")).await?;
    Ok(Some(r))
}

/// POST /v1/clips — body: `u32 start tick, u32 end tick, log bytes`.
pub async fn create_clip(State(s): State<Shared>, body: Bytes) -> Result<Json<Value>, ApiError> {
    if body.len() < 8 || body.len() > 2_000_000 {
        return Err(bad("clip size"));
    }
    let start = u32::from_le_bytes(body[0..4].try_into().unwrap());
    let end = u32::from_le_bytes(body[4..8].try_into().unwrap());
    let log = Log::decode(&body[8..]).map_err(|e| bad(format!("log: {e:?}")))?;
    if end <= start || end - start > MAX_CLIP_TICKS {
        return Err(bad("a clip is at most 20 seconds"));
    }
    if log.events.iter().any(|e| e.tick() > end) {
        return Err(bad("log runs past the clip"));
    }
    let id = random_id();
    let mode = if log.mode == ink_core::log::Mode::Arena { "arena" } else { "page" };
    s.store.put_clip(&id, &Clip { log: body[8..].to_vec(), start: start as i32, end: end as i32, mode: mode.into() }).await?;
    Ok(Json(json!({ "id": id })))
}

/// GET /v1/clips/{id} — `u32 start, u32 end, log bytes`.
pub async fn get_clip(State(s): State<Shared>, Path(id): Path<String>) -> Result<Response, ApiError> {
    let Some(c) = s.store.get_clip(&id).await? else { return Err(ApiError(StatusCode::NOT_FOUND, "no such clip".into())) };
    let mut out = Vec::with_capacity(8 + c.log.len());
    out.extend_from_slice(&(c.start as u32).to_le_bytes());
    out.extend_from_slice(&(c.end as u32).to_le_bytes());
    out.extend_from_slice(&c.log);
    Ok(([("content-type", "application/octet-stream")], out).into_response())
}

#[derive(Deserialize)]
pub struct DuelReq {
    pub name: Option<String>,
    /// Strokes in the wire format, base64.
    pub strokes: String,
}

/// POST /v1/duels — send a fighter to the arena. The opponent is a recent
/// fighter drawn by someone else (or a wild one when the arena is empty); the
/// server simulates the fight and records the verdict.
pub async fn enter_duel(State(s): State<Shared>, MaybeAuth(me): MaybeAuth, Json(req): Json<DuelReq>) -> Result<Json<Value>, ApiError> {
    let wire = B64.decode(req.strokes.as_bytes()).map_err(|_| bad("strokes must be base64"))?;
    let strokes = decode_strokes(&wire).map_err(|e| bad(format!("strokes: {e:?}")))?;
    if ink_core::World::cost_of(&strokes) > ink_core::balance::ECONOMY_CANVAS_CAP as u64 {
        return Err(bad("over canvas cap"));
    }
    let name: String = req.name.unwrap_or_default().chars().filter(|c| !c.is_control()).take(24).collect();
    let Some(mine) = recipe_for(&s.store, &strokes, &wire).await? else {
        return Err(ApiError(StatusCode::FORBIDDEN, "this drawing can't enter the arena".into()));
    };
    let my_hash = canonical_hash(&strokes);
    let name = match me {
        Some(id) => s.store.get_account(id).await?.map(|a| a.name).unwrap_or(name),
        None => name,
    };
    let my_entry = s.store.add_duel_entry(my_hash, &name, None).await?;
    if let Some(id) = me {
        s.store.set_entry_account(my_entry, id).await?;
    }

    // Opponent: a random recent fighter from someone else, or a wild one.
    let pool = s.store.recent_entries(my_hash).await?;
    let (opp_entry, opp_wire, opp_name) = match pool.get(random_u32() as usize % pool.len().max(1)) {
        Some((id, hash, n)) if !pool.is_empty() => match s.store.get_drawing(*hash).await? {
            Some(w) => (Some(*id), w, if n.is_empty() { "A rival".to_string() } else { n.clone() }),
            None => (None, wild(), "Wild Quillwing".into()),
        },
        _ => (None, wild(), "Wild Quillwing".into()),
    };
    let opp_strokes = decode_strokes(&opp_wire).map_err(|_| anyhow::anyhow!("stored drawing is malformed"))?;
    let Some(theirs) = recipe_for(&s.store, &opp_strokes, &opp_wire).await? else {
        return Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "no opponent available".into()));
    };

    let seed = random_u32();
    let a = Fighter { strokes: strokes.clone(), recipe: mine.clone() };
    let b = Fighter { strokes: opp_strokes, recipe: theirs.clone() };
    let (result, log) = tokio::task::spawn_blocking(move || duel::run(seed as u64, &a, &b)).await.map_err(|e| anyhow::anyhow!(e))?;

    let ladder = rate(&s.store, me, opp_entry, result.winner, &mine, &theirs).await?;
    let clip_id = random_id();
    s.store
        .put_clip(&clip_id, &Clip { log: log.encode(), start: 0, end: result.ticks as i32, mode: "arena".into() })
        .await?;
    let id = random_id();
    s.store
        .put_duel(
            &id,
            &DuelRow {
                a_entry: my_entry,
                b_entry: opp_entry,
                seed: seed as i64,
                winner: result.winner.map(|w| w as i16),
                ticks: result.ticks as i32,
                final_hash: result.hash as i64,
                clip_id: Some(clip_id.clone()),
            },
        )
        .await?;
    Ok(Json(json!({
        "id": id,
        "seed": seed,
        "clipId": clip_id,
        "you": { "name": name, "strokes": req.strokes, "recipeBin": B64.encode(mine.encode()), "species": mine.species_name() },
        "opponent": { "name": opp_name, "strokes": B64.encode(&opp_wire), "recipeBin": B64.encode(theirs.encode()), "species": theirs.species_name() },
        "ladder": ladder,
        "result": {
            "winner": result.winner,
            "ticks": result.ticks,
            "hash": format!("{:016x}", result.hash),
            "hp": result.hp,
        }
    })))
}

/// The arena's resident fighter when nobody else has entered yet.
fn wild() -> Vec<u8> {
    encode_strokes(&ink_reader::samples::bird(Ink::Graphite, 1000, 1000))
}

/// The wild fighter's fixed rating.
const WILD: Rating = Rating { rating: 1500.0, rd: 50.0, vol: 0.06 };
const XP_WIN: i64 = 30;
const XP_DRAW: i64 = 15;
const XP_LOSS: i64 = 5;

/// Update Glicko-2 ratings and XP for the signed-in players in a duel. Only
/// server-simulated results reach here.
async fn rate(store: &Store, me: Option<i64>, opp_entry: Option<i64>, winner: Option<u8>, mine: &Recipe, theirs: &Recipe) -> anyhow::Result<Value> {
    let Some(me) = me else { return Ok(Value::Null) };
    let opp = match opp_entry {
        Some(e) => store.entry_account(e).await?.filter(|a| *a != me),
        None => None,
    };
    let score = |side: u8| match winner {
        None => 0.5,
        Some(w) if w == side => 1.0,
        Some(_) => 0.0,
    };
    let (my_r, my_games) = store.get_rating(me).await?;
    let (opp_r, opp_games) = match opp {
        Some(o) => store.get_rating(o).await?,
        None => (WILD, 0),
    };
    let my_new = glicko::update(my_r, &[(opp_r, score(0))]);
    store.put_rating(me, my_new, my_games + 1).await?;
    if let Some(o) = opp {
        store.put_rating(o, glicko::update(opp_r, &[(my_r, score(1))]), opp_games + 1).await?;
    }
    let xp = |side: u8| match winner {
        None => XP_DRAW,
        Some(w) if w == side => XP_WIN,
        Some(_) => XP_LOSS,
    };
    store.add_xp(me, mine.ink.name(), xp(0)).await?;
    if let Some(o) = opp {
        store.add_xp(o, theirs.ink.name(), xp(1)).await?;
    }
    Ok(json!({
        "before": my_r.rating.round(),
        "after": my_new.rating.round(),
        "rd": my_new.rd.round(),
        "xp": { "ink": mine.ink.name(), "gained": xp(0) },
        "opponentRated": opp.is_some(),
    }))
}
