//! The Lexicon: every species ever drawn, and who drew it first.
//!
//! A species is the recipe's signature (kind, ink and the multiset of Marks).
//! Discovery is an insert-if-absent on that signature inside one
//! transaction, so exactly one player wins each First Discovery. The recipe
//! comes from the Reader's store, never from the client.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ink_geom::{canonical_hash, decode_strokes};
use ink_reader::{Kind, MarkKind, Recipe};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::arena::recipe_for;
use crate::identity::Auth;
use crate::store_identity::Species;
use crate::{bad, ApiError, Shared};

#[derive(Deserialize)]
pub struct DiscoverReq {
    /// The drawing, wire format, base64.
    pub strokes: String,
}

pub fn marks_summary(r: &Recipe) -> String {
    if r.kind != Kind::Creature {
        return String::new();
    }
    let names = [(MarkKind::Leg, "leg"), (MarkKind::Wing, "wing"), (MarkKind::Eye, "eye"), (MarkKind::Tail, "tail"), (MarkKind::Head, "head"), (MarkKind::Spike, "spike")];
    names
        .iter()
        .filter_map(|(k, n)| match r.count(*k) {
            0 => None,
            1 => Some(format!("1 {n}")),
            c => Some(format!("{c} {n}s")),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn species_json(s: &Species) -> Value {
    json!({
        "signature": format!("{:016x}", s.signature),
        "species": s.name,
        "kind": s.kind,
        "ink": s.ink,
        "marks": s.marks,
        "firstBy": s.first_name,
        "sightings": s.sightings,
        "discoveredAt": s.discovered_at,
    })
}

/// POST /v1/lexicon/discover — record a sighting; the first one wins the species.
pub async fn discover(State(s): State<Shared>, Auth(account): Auth, Json(req): Json<DiscoverReq>) -> Result<Json<Value>, ApiError> {
    let wire = B64.decode(req.strokes.as_bytes()).map_err(|_| bad("strokes must be base64"))?;
    let strokes = decode_strokes(&wire).map_err(|e| bad(format!("strokes: {e:?}")))?;
    let Some(recipe) = recipe_for(&s.store, &strokes, &wire).await? else {
        return Err(ApiError(StatusCode::FORBIDDEN, "blocked".into()));
    };
    // Public records need a clean Guardian verdict when the Guardian is on.
    let hash = canonical_hash(&strokes);
    if let Some(g) = s.store.get_guardian(hash).await? {
        if g.verdict != "safe" {
            return Ok(Json(json!({ "recorded": false, "reason": "waiting for review" })));
        }
    }
    let row = Species {
        signature: recipe.signature(),
        name: recipe.species_name(),
        kind: recipe.kind.name().into(),
        ink: recipe.ink.name().into(),
        marks: marks_summary(&recipe),
        first_account: Some(account),
        first_name: None,
        sightings: 1,
        discovered_at: String::new(),
    };
    let (first, stored) = s.store.discover(&row, hash).await?;
    let mut out = species_json(&stored);
    out["recorded"] = json!(true);
    out["first"] = json!(first);
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct ListQ {
    pub mine: Option<bool>,
    pub limit: Option<i64>,
}

/// GET /v1/lexicon — recent first discoveries (`?mine=true` for your own).
pub async fn list(State(s): State<Shared>, auth: crate::identity::MaybeAuth, Query(q): Query<ListQ>) -> Result<Json<Value>, ApiError> {
    let account = if q.mine.unwrap_or(false) {
        Some(auth.0.ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "sign in required".into()))?)
    } else {
        None
    };
    let rows = s.store.recent_species(account, q.limit.unwrap_or(50).clamp(1, 200)).await?;
    Ok(Json(json!(rows.iter().map(species_json).collect::<Vec<_>>())))
}
