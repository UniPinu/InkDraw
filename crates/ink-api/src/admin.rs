//! Moderation: the review queue, decisions, player reports and the audit log.
//!
//! Automated systems decide fast; people decide what's contested. Admin
//! routes require `Authorization: Bearer $INK_ADMIN_TOKEN` (production puts
//! single sign-on with hardware keys in front of this); without the variable
//! set, admin routes are disabled. Every decision is written to the audit log.

use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use ink_geom::decode_strokes;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;

use crate::identity::Auth;
use crate::render;
use crate::store::{key, GuardianDecision, Store};
use crate::{bad, ApiError, Shared};

pub struct Admin(pub String);

impl<S: Send + Sync> FromRequestParts<S> for Admin {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let Ok(expected) = std::env::var("INK_ADMIN_TOKEN") else {
            return Err(ApiError(StatusCode::FORBIDDEN, "admin is disabled (INK_ADMIN_TOKEN unset)".into()));
        };
        if expected.len() < 24 {
            return Err(ApiError(StatusCode::FORBIDDEN, "INK_ADMIN_TOKEN must be at least 24 characters".into()));
        }
        let got = parts.headers.get("authorization").and_then(|h| h.to_str().ok()).and_then(|h| h.strip_prefix("Bearer "));
        // Constant-time comparison.
        let ok = got.is_some_and(|g| g.len() == expected.len() && g.bytes().zip(expected.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0);
        if !ok {
            return Err(ApiError(StatusCode::UNAUTHORIZED, "admin token required".into()));
        }
        let actor = parts.headers.get("x-admin-actor").and_then(|h| h.to_str().ok()).unwrap_or("admin").chars().take(64).collect();
        Ok(Admin(actor))
    }
}

#[derive(Clone, Debug)]
pub struct Review {
    pub id: i64,
    pub hash: u64,
    pub reason: String,
    pub source: String,
    pub status: String,
}

impl Store {
    pub async fn reviews(&self, status: &str) -> anyhow::Result<Vec<Review>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("select id, hash, reason, source, status from review_queue where status = $1 order by id limit 200")
                .bind(status)
                .fetch_all(p)
                .await?
                .into_iter()
                .map(|r| Review { id: r.get(0), hash: r.get::<i64, _>(1) as u64, reason: r.get(2), source: r.get(3), status: r.get(4) })
                .collect(),
            Store::Mem(m) => m
                .lock()
                .unwrap()
                .admin
                .reviews
                .iter()
                .filter(|r| r.status == status)
                .cloned()
                .collect(),
        })
    }

    pub async fn add_review(&self, hash: u64, reason: &str, source: &str, reporter: Option<i64>) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query("insert into review_queue (hash, reason, source, reporter) values ($1, $2, $3, $4)")
                    .bind(key(hash))
                    .bind(reason)
                    .bind(source)
                    .bind(reporter)
                    .execute(p)
                    .await?;
            }
            Store::Mem(m) => {
                let mut m = m.lock().unwrap();
                let id = m.admin.reviews.len() as i64 + 1;
                m.admin.reviews.push(Review { id, hash, reason: reason.into(), source: source.into(), status: "open".into() });
            }
        }
        Ok(())
    }

    /// Close a review and set the drawing's verdict, in one step.
    pub async fn decide_review(&self, id: i64, status: &str, actor: &str) -> anyhow::Result<Option<u64>> {
        match self {
            Store::Pg(p) => {
                let row = sqlx::query("update review_queue set status = $2, decided_at = now(), decided_by = $3 where id = $1 and status = 'open' returning hash")
                    .bind(id)
                    .bind(status)
                    .bind(actor)
                    .fetch_optional(p)
                    .await?;
                Ok(row.map(|r| r.get::<i64, _>(0) as u64))
            }
            Store::Mem(m) => {
                let mut m = m.lock().unwrap();
                Ok(m.admin.reviews.iter_mut().find(|r| r.id == id && r.status == "open").map(|r| {
                    r.status = status.into();
                    r.hash
                }))
            }
        }
    }

    /// A person's verdict replaces the automated one.
    pub async fn set_verdict(&self, hash: u64, d: &GuardianDecision) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query(
                    "insert into guardian_decisions (hash, verdict, categories, reason, source) values ($1, $2, $3, $4, $5) \
                     on conflict (hash) do update set verdict = $2, categories = $3, reason = $4, source = $5, created_at = now()",
                )
                .bind(key(hash))
                .bind(&d.verdict)
                .bind(&d.categories)
                .bind(&d.reason)
                .bind(&d.source)
                .execute(p)
                .await?;
            }
            Store::Mem(m) => {
                m.lock().unwrap().admin.verdicts.insert(hash, d.clone());
            }
        }
        Ok(())
    }

    pub async fn audit(&self, actor: &str, action: &str, target: &str, detail: &str) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query("insert into audit_log (actor, action, target, detail) values ($1, $2, $3, $4)")
                    .bind(actor)
                    .bind(action)
                    .bind(target)
                    .bind(detail)
                    .execute(p)
                    .await?;
            }
            Store::Mem(m) => m.lock().unwrap().admin.audit.push((actor.into(), action.into(), target.into(), detail.into())),
        }
        Ok(())
    }

    pub async fn audit_entries(&self) -> anyhow::Result<Vec<Value>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query(
                "select id, actor, action, target, detail, to_char(at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') from audit_log order by id desc limit 200",
            )
            .fetch_all(p)
            .await?
            .into_iter()
            .map(|r| json!({ "id": r.get::<i64, _>(0), "actor": r.get::<String, _>(1), "action": r.get::<String, _>(2), "target": r.get::<String, _>(3), "detail": r.get::<String, _>(4), "at": r.get::<String, _>(5) }))
            .collect(),
            Store::Mem(m) => m.lock().unwrap().admin.audit.iter().rev().map(|a| json!({ "actor": a.0, "action": a.1, "target": a.2, "detail": a.3 })).collect(),
        })
    }
}

#[derive(Default)]
pub struct MemAdmin {
    reviews: Vec<Review>,
    pub(crate) verdicts: std::collections::BTreeMap<u64, GuardianDecision>,
    audit: Vec<(String, String, String, String)>,
}

/// GET /v1/admin/reviews — the open queue.
pub async fn queue(State(s): State<Shared>, Admin(_): Admin) -> Result<Json<Value>, ApiError> {
    let rows = s.store.reviews("open").await?;
    let mut out = Vec::new();
    for r in rows {
        let g = s.store.get_guardian(r.hash).await?;
        out.push(json!({
            "id": r.id,
            "hash": format!("{:016x}", r.hash),
            "reason": r.reason,
            "source": r.source,
            "verdict": g.as_ref().map(|g| g.verdict.clone()),
            "categories": g.map(|g| g.categories).unwrap_or_default(),
        }));
    }
    Ok(Json(json!(out)))
}

/// GET /v1/admin/drawings/{hash} — the drawing rendered as PNG.
pub async fn drawing_png(State(s): State<Shared>, Admin(_): Admin, Path(hash): Path<String>) -> Result<Response, ApiError> {
    let hash = u64::from_str_radix(&hash, 16).map_err(|_| bad("hash"))?;
    let Some(wire) = s.store.get_drawing(hash).await? else { return Err(ApiError(StatusCode::NOT_FOUND, "no such drawing".into())) };
    let strokes = decode_strokes(&wire).map_err(|_| bad("stored drawing is malformed"))?;
    Ok(([("content-type", "image/png")], render::drawing_png(&strokes)).into_response())
}

#[derive(Deserialize)]
pub struct DecideReq {
    /// "uphold" keeps the drawing out (blocked); "overturn" lets it live.
    pub decision: String,
    pub note: Option<String>,
}

/// POST /v1/admin/reviews/{id} — a person decides.
pub async fn decide(State(s): State<Shared>, Admin(actor): Admin, Path(id): Path<i64>, Json(req): Json<DecideReq>) -> Result<Json<Value>, ApiError> {
    let (status, verdict) = match req.decision.as_str() {
        "uphold" => ("upheld", "block"),
        "overturn" => ("overturned", "safe"),
        _ => return Err(bad("decision is uphold or overturn")),
    };
    let note = req.note.unwrap_or_default();
    let Some(hash) = s.store.decide_review(id, status, &actor).await? else {
        return Err(ApiError(StatusCode::CONFLICT, "already decided or no such review".into()));
    };
    s.store
        .set_verdict(hash, &GuardianDecision { verdict: verdict.into(), categories: vec![], reason: note.clone(), source: format!("human:{actor}") })
        .await?;
    s.store.audit(&actor, &format!("review.{status}"), &format!("drawing:{hash:016x}"), &note).await?;
    Ok(Json(json!({ "id": id, "status": status, "verdict": verdict })))
}

/// GET /v1/admin/audit — the audit log, newest first.
pub async fn audit(State(s): State<Shared>, Admin(_): Admin) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(s.store.audit_entries().await?)))
}

#[derive(Deserialize)]
pub struct ReportReq {
    pub hash: String,
    pub reason: String,
}

/// POST /v1/reports — a player reports a drawing; it joins the review queue.
pub async fn report(State(s): State<Shared>, Auth(account): Auth, Json(req): Json<ReportReq>) -> Result<Json<Value>, ApiError> {
    let hash = u64::from_str_radix(&req.hash, 16).map_err(|_| bad("hash"))?;
    if s.store.get_drawing(hash).await?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such drawing".into()));
    }
    let reason: String = req.reason.chars().filter(|c| !c.is_control()).take(200).collect();
    s.store.add_review(hash, &format!("report: {reason}"), "report", Some(account)).await?;
    s.store.audit(&format!("account:{account}"), "report", &format!("drawing:{hash:016x}"), &reason).await?;
    Ok(Json(json!({ "ok": true })))
}
