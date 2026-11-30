//! ink-api: the modular monolith behind the menus.
//!
//! Modules: `reader` (the Reader pipeline and the Guardian), with identity,
//! the Lexicon, duels and the rest added as their own modules. Everything is
//! HTTP/JSON except stroke and recipe payloads, which use the same compact
//! binary formats as the WASM core.

pub mod admin;
pub mod arena;
pub mod claude;
pub mod devenv;
pub mod economy;
pub mod glicko;
pub mod identity;
pub mod lexicon;
pub mod liveops;
pub mod render;
pub mod store;
pub mod store_identity;
pub mod vision;

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use ink_geom::{canonical_hash, decode_strokes, Stroke};
use ink_reader::{read, recipe_from_assignment, Recipe, READER_VERSION};
use serde_json::{json, Value};
use tower_http::cors::CorsLayer;

use crate::claude::Claude;
use crate::store::{GuardianDecision, Store, StoredRecipe};
use crate::vision::VISION_READER_VERSION;

/// Below this confidence the player gets a one-tap choice.
pub const CHOICE_BELOW: u8 = 60;

pub struct AppState {
    pub store: Store,
    pub claude: Option<Claude>,
}

pub type Shared = Arc<AppState>;

pub fn app(state: Shared) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/read", post(read_drawing))
        .route("/v1/recipes/{hash}", get(recipe_by_hash))
        .route("/v1/clips", post(arena::create_clip))
        .route("/v1/clips/{id}", get(arena::get_clip))
        .route("/v1/duels", post(arena::enter_duel))
        .route("/v1/accounts/guest", post(identity::create_guest))
        .route("/v1/auth/refresh", post(identity::refresh))
        .route("/v1/me", get(identity::me).patch(identity::rename))
        .route("/v1/lexicon", get(lexicon::list))
        .route("/v1/lexicon/discover", post(lexicon::discover))
        .route("/v1/admin/reviews", get(admin::queue))
        .route("/v1/admin/reviews/{id}", post(admin::decide))
        .route("/v1/admin/drawings/{hash}", get(admin::drawing_png))
        .route("/v1/admin/audit", get(admin::audit))
        .route("/v1/reports", post(admin::report))
        .route("/v1/pages/current", get(liveops::current))
        .route("/v1/pages/{id}/vote", post(liveops::vote))
        .route("/v1/titan/stroke", post(liveops::titan_stroke))
        .route("/v1/admin/drafts", get(liveops::drafts))
        .route("/v1/admin/reconcile", get(economy::reconcile))
        .route("/v1/studio", get(economy::studio))
        .route("/v1/studio/keep", post(economy::keep))
        .route("/v1/studio/kept/{id}", axum::routing::delete(economy::release))
        .route("/v1/market/{ink}", get(economy::book))
        .route("/v1/market/orders", post(economy::place))
        .route("/v1/market/orders/{id}", axum::routing::delete(economy::cancel))
        .route("/v1/admin/pages/{id}", post(liveops::decide_page))
        .route("/v1/admin/chronicles/{id}", post(liveops::decide_chronicle))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        tracing::error!("internal error: {e:#}");
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, "internal".into())
    }
}

pub(crate) fn bad(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

async fn health(State(s): State<Shared>) -> Json<Value> {
    Json(json!({
        "ok": true,
        "store": s.store.kind(),
        "reader": if s.claude.is_some() { "vision" } else { "on-device" },
        "model": s.claude.as_ref().map(|c| c.model.clone()),
        "readerVersion": if s.claude.is_some() { VISION_READER_VERSION } else { READER_VERSION },
        "coreVersion": ink_core::CORE_VERSION,
    }))
}

fn recipe_response(source: &str, r: &StoredRecipe, guardian: &GuardianDecision, needs_choice: bool) -> Json<Value> {
    Json(json!({
        "source": source,
        "recipe": r.recipe_json,
        "recipeBin": base64::engine::general_purpose::STANDARD.encode(&r.recipe),
        "guardian": { "verdict": guardian.verdict, "categories": guardian.categories, "source": guardian.source },
        "needsChoice": needs_choice,
        "blocked": false,
    }))
}

pub(crate) fn stored(r: &Recipe, source: &str) -> StoredRecipe {
    StoredRecipe {
        recipe: r.encode(),
        recipe_json: serde_json::from_str(&r.to_json()).expect("recipe json"),
        source: source.into(),
    }
}

/// POST /v1/read — body: strokes in the wire format.
///
/// 1. cache: (canonical hash, reader version) → stored recipe;
/// 2. the Guardian and the vision Reader run in parallel;
/// 3. the reading is validated against the geometry, then stored immutably.
///
/// Without a configured model, or if the call fails, the on-device reading is
/// returned so the drawing still comes alive.
async fn read_drawing(State(s): State<Shared>, body: Bytes) -> Result<Json<Value>, ApiError> {
    let strokes: Vec<Stroke> = decode_strokes(&body).map_err(|e| bad(format!("strokes: {e:?}")))?;
    let cost = ink_core::World::cost_of(&strokes);
    if cost > ink_core::balance::ECONOMY_CANVAS_CAP as u64 {
        return Err(bad("over canvas cap"));
    }
    let hash = canonical_hash(&strokes);
    s.store.put_drawing(hash, &body).await?;

    if let Some(g) = s.store.get_guardian(hash).await? {
        if g.verdict == "block" {
            return Ok(Json(json!({ "blocked": true, "guardian": { "verdict": g.verdict, "categories": g.categories } })));
        }
    }

    let on_device = read(&strokes);
    let Some(claude) = &s.claude else {
        let g = GuardianDecision { verdict: "unchecked".into(), categories: vec![], reason: String::new(), source: "none".into() };
        let r = s.store.put_recipe(hash, READER_VERSION, stored(&on_device, "on-device")).await?;
        return Ok(recipe_response("on-device", &r, &g, on_device.confidence < CHOICE_BELOW));
    };

    if let (Some(r), Some(g)) = (s.store.get_recipe(hash, VISION_READER_VERSION).await?, s.store.get_guardian(hash).await?) {
        let conf = r.recipe_json["confidence"].as_u64().unwrap_or(100) as u8;
        return Ok(recipe_response("cache", &r, &g, conf < CHOICE_BELOW));
    }

    let (guard, reading) = tokio::join!(vision::guard(claude, &strokes), vision::read(claude, &strokes, &on_device));

    let g = match guard {
        Ok(v) => GuardianDecision { verdict: v.verdict, categories: v.categories, reason: v.reason, source: claude.model.clone() },
        Err(e) => {
            tracing::warn!("guardian unavailable: {e}");
            GuardianDecision { verdict: "review".into(), categories: vec![], reason: format!("guardian unavailable: {e}"), source: "fallback".into() }
        }
    };
    s.store.put_guardian(hash, &g).await?;
    if g.verdict != "safe" {
        s.store.add_review(hash, &format!("guardian {}: {} {}", g.verdict, g.categories.join(","), g.reason), "guardian", None).await?;
    }
    if g.verdict == "block" {
        return Ok(Json(json!({ "blocked": true, "guardian": { "verdict": g.verdict, "categories": g.categories } })));
    }

    let recipe = match reading {
        Ok(Some(a)) => match recipe_from_assignment(&strokes, &a, VISION_READER_VERSION) {
            Ok(r) => Some(r),
            Err(e) => {
                tracing::info!("vision reading failed validation: {e}");
                None
            }
        },
        Ok(None) => None,
        Err(e) => {
            tracing::warn!("vision reader unavailable: {e}");
            None
        }
    };
    match recipe {
        Some(r) => {
            let needs = r.confidence < CHOICE_BELOW;
            let stored = s.store.put_recipe(hash, VISION_READER_VERSION, stored(&r, "vision")).await?;
            Ok(recipe_response("vision", &stored, &g, needs))
        }
        None => {
            // Invalid or missing reading: fall back to the on-device guess and
            // let the player choose. Nothing is cached under the vision version.
            let r = s.store.put_recipe(hash, READER_VERSION, stored(&on_device, "on-device")).await?;
            Ok(recipe_response("on-device", &r, &g, true))
        }
    }
}


/// GET /v1/recipes/{hash} — the best stored recipe for a drawing, as binary.
/// Rooms use this so a player can't place a recipe the Reader never produced.
async fn recipe_by_hash(State(s): State<Shared>, Path(hash): Path<String>) -> Result<Response, ApiError> {
    let hash = u64::from_str_radix(&hash, 16).map_err(|_| bad("hash must be 16 hex digits"))?;
    if s.store.get_guardian(hash).await?.is_some_and(|g| g.verdict == "block") {
        return Err(ApiError(StatusCode::FORBIDDEN, "blocked".into()));
    }
    for v in [VISION_READER_VERSION, READER_VERSION] {
        if let Some(r) = s.store.get_recipe(hash, v).await? {
            return Ok(([("content-type", "application/octet-stream")], r.recipe).into_response());
        }
    }
    Err(ApiError(StatusCode::NOT_FOUND, "no recipe for this drawing".into()))
}
