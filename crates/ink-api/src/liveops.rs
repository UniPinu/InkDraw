//! Live ops: Pages and votes, the Titan, chronicles. Batch jobs that produce
//! content (`ink-worker`) only ever write drafts; people approve them here.
//!
//! These features need PostgreSQL; with the in-memory store they answer 503.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ink_geom::decode_strokes;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};

use crate::admin::Admin;
use crate::identity::{Auth, MaybeAuth};
use crate::store::Store;
use crate::{bad, ApiError, Shared};

/// A balance change passes only with at least this share of the ballots.
pub const PASS_SHARE: f64 = 0.70;

fn pg(s: &Shared) -> Result<&PgPool, ApiError> {
    match &s.store {
        Store::Pg(p) => Ok(p),
        Store::Mem(_) => Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "live ops need PostgreSQL".into())),
    }
}

/// Tally ballots and apply the 70% rule to each balance option.
pub async fn tally(p: &PgPool, page: i64, options: &Value) -> anyhow::Result<Value> {
    let rows = sqlx::query("select option, count(*) from ballots where page_id = $1 group by option").bind(page).fetch_all(p).await?;
    let total: i64 = rows.iter().map(|r| r.get::<i64, _>(1)).sum();
    let mut out = Vec::new();
    for o in options.as_array().cloned().unwrap_or_default() {
        let id = o["id"].as_str().unwrap_or_default().to_string();
        let votes: i64 = rows.iter().find(|r| r.get::<String, _>(0) == id).map(|r| r.get(1)).unwrap_or(0);
        let share = if total == 0 { 0.0 } else { votes as f64 / total as f64 };
        out.push(json!({ "id": id, "title": o["title"], "votes": votes, "share": share, "passes": total > 0 && share >= PASS_SHARE }));
    }
    Ok(json!({ "total": total, "options": out, "rule": "a balance change needs 70% of ballots" }))
}

/// GET /v1/pages/current — the published Page, its vote and the latest chronicle.
pub async fn current(State(s): State<Shared>, MaybeAuth(me): MaybeAuth) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    let page = sqlx::query("select id, manifest from pages where status = 'published' order by published_at desc limit 1").fetch_optional(p).await.map_err(anyhow::Error::from)?;
    let chronicle = sqlx::query("select period, sentences from chronicles where status = 'approved' order by id desc limit 1")
        .fetch_optional(p)
        .await
        .map_err(anyhow::Error::from)?
        .map(|r| json!({ "period": r.get::<String, _>(0), "sentences": r.get::<Value, _>(1) }));
    let Some(page) = page else { return Ok(Json(json!({ "page": null, "chronicle": chronicle }))) };
    let (id, manifest): (i64, Value) = (page.get(0), page.get(1));
    let mine = match me {
        Some(a) => sqlx::query("select option from ballots where page_id = $1 and account_id = $2")
            .bind(id)
            .bind(a)
            .fetch_optional(p)
            .await
            .map_err(anyhow::Error::from)?
            .map(|r| r.get::<String, _>(0)),
        None => None,
    };
    let votes = tally(p, id, &manifest["ruleOptions"]).await?;
    Ok(Json(json!({ "page": { "id": id, "manifest": manifest, "votes": votes, "myBallot": mine }, "chronicle": chronicle })))
}

#[derive(Deserialize)]
pub struct VoteReq {
    pub option: String,
}

/// POST /v1/pages/{id}/vote — one ballot per account, changeable until the Page closes.
pub async fn vote(State(s): State<Shared>, Auth(account): Auth, Path(id): Path<i64>, Json(req): Json<VoteReq>) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    let Some(row) = sqlx::query("select manifest from pages where id = $1 and status = 'published'").bind(id).fetch_optional(p).await.map_err(anyhow::Error::from)? else {
        return Err(ApiError(StatusCode::NOT_FOUND, "no open vote on that page".into()));
    };
    let manifest: Value = row.get(0);
    if !manifest["ruleOptions"].as_array().is_some_and(|o| o.iter().any(|o| o["id"] == req.option.as_str())) {
        return Err(bad("no such option"));
    }
    sqlx::query("insert into ballots (page_id, account_id, option) values ($1, $2, $3) on conflict (page_id, account_id) do update set option = $3, cast_at = now()")
        .bind(id)
        .bind(account)
        .bind(&req.option)
        .execute(p)
        .await
        .map_err(anyhow::Error::from)?;
    Ok(Json(tally(p, id, &manifest["ruleOptions"]).await?))
}

#[derive(Deserialize)]
pub struct StrokeReq {
    /// One stroke in the wire format, base64.
    pub stroke: String,
}

/// POST /v1/titan/stroke — today's single stroke toward the week's Titan.
pub async fn titan_stroke(State(s): State<Shared>, Auth(account): Auth, Json(req): Json<StrokeReq>) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    let wire = B64.decode(req.stroke.as_bytes()).map_err(|_| bad("stroke must be base64"))?;
    let strokes = decode_strokes(&wire).map_err(|e| bad(format!("stroke: {e:?}")))?;
    if strokes.len() != 1 {
        return Err(bad("exactly one stroke a day"));
    }
    let inserted = sqlx::query("insert into titan_strokes (day, account_id, stroke) values (current_date, $1, $2) on conflict do nothing")
        .bind(account)
        .bind(&wire)
        .execute(p)
        .await
        .map_err(anyhow::Error::from)?
        .rows_affected();
    if inserted == 0 {
        return Err(ApiError(StatusCode::CONFLICT, "you've given today's stroke; come back tomorrow".into()));
    }
    let n: i64 = sqlx::query("select count(*) from titan_strokes where day > current_date - 7").fetch_one(p).await.map_err(anyhow::Error::from)?.get(0);
    Ok(Json(json!({ "ok": true, "strokesThisWeek": n })))
}

/// GET /v1/admin/drafts — pages and chronicles waiting for approval.
pub async fn drafts(State(s): State<Shared>, Admin(_): Admin) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    let pages: Vec<Value> = sqlx::query("select id, manifest from pages where status = 'draft' order by id desc limit 20")
        .fetch_all(p)
        .await
        .map_err(anyhow::Error::from)?
        .into_iter()
        .map(|r| json!({ "id": r.get::<i64, _>(0), "manifest": r.get::<Value, _>(1) }))
        .collect();
    let chronicles: Vec<Value> = sqlx::query("select id, period, facts, sentences, source from chronicles where status = 'draft' order by id desc limit 20")
        .fetch_all(p)
        .await
        .map_err(anyhow::Error::from)?
        .into_iter()
        .map(|r| json!({ "id": r.get::<i64, _>(0), "period": r.get::<String, _>(1), "facts": r.get::<Value, _>(2), "sentences": r.get::<Value, _>(3), "source": r.get::<String, _>(4) }))
        .collect();
    Ok(Json(json!({ "pages": pages, "chronicles": chronicles })))
}

#[derive(Deserialize)]
pub struct DraftDecision {
    pub approve: bool,
}

/// POST /v1/admin/pages/{id} — approve (and publish) or reject a Page manifest.
pub async fn decide_page(State(s): State<Shared>, Admin(actor): Admin, Path(id): Path<i64>, Json(d): Json<DraftDecision>) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    let status = if d.approve { "published" } else { "rejected" };
    let n = sqlx::query("update pages set status = $2, decided_by = $3, published_at = case when $2 = 'published' then now() end where id = $1 and status = 'draft'")
        .bind(id)
        .bind(status)
        .bind(&actor)
        .execute(p)
        .await
        .map_err(anyhow::Error::from)?
        .rows_affected();
    if n == 0 {
        return Err(ApiError(StatusCode::CONFLICT, "not a draft".into()));
    }
    s.store.audit(&actor, &format!("page.{status}"), &format!("page:{id}"), "").await?;
    Ok(Json(json!({ "id": id, "status": status })))
}

/// POST /v1/admin/chronicles/{id} — approve or reject a chronicle draft.
pub async fn decide_chronicle(State(s): State<Shared>, Admin(actor): Admin, Path(id): Path<i64>, Json(d): Json<DraftDecision>) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    let status = if d.approve { "approved" } else { "rejected" };
    let n = sqlx::query("update chronicles set status = $2, decided_by = $3 where id = $1 and status = 'draft'")
        .bind(id)
        .bind(status)
        .bind(&actor)
        .execute(p)
        .await
        .map_err(anyhow::Error::from)?
        .rows_affected();
    if n == 0 {
        return Err(ApiError(StatusCode::CONFLICT, "not a draft".into()));
    }
    s.store.audit(&actor, &format!("chronicle.{status}"), &format!("chronicle:{id}"), "").await?;
    Ok(Json(json!({ "id": id, "status": status })))
}
