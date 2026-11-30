//! The economy: the Studio and the Market. Needs PostgreSQL.
//!
//! Every wallet change goes through `credit`, which also writes the ledger, so
//! the sum of wallets always equals the sum of the ledger, and minted ink
//! equals wallets plus escrow (spike S8: "the ink ledger reconciles to zero").
//!
//! - **Studio**: kept creatures produce their own ink. Growth is computed when
//!   the player opens the Studio, from elapsed time, capped; nothing ticks.
//! - **Market**: an order book per coloured ink, priced in graphite. Orders
//!   escrow what they offer; matching happens under row locks at the resting
//!   order's price. Quantities are milli-ink (1000 micro) and prices graphite
//!   micro per milli-ink, so every settlement is exact integer arithmetic.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ink_core::balance::*;
use ink_geom::decode_strokes;
use ink_reader::Kind;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Row, Transaction};

use crate::admin::Admin;
use crate::arena::recipe_for;
use crate::identity::{level, Auth};
use crate::store::{key, Store};
use crate::{bad, ApiError, Shared};

pub const INKS: [&str; 5] = ["graphite", "red", "blue", "green", "white"];
pub const MILLI: i64 = 1000;

fn pg(s: &Shared) -> Result<&PgPool, ApiError> {
    match &s.store {
        Store::Pg(p) => Ok(p),
        Store::Mem(_) => Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "the economy needs PostgreSQL".into())),
    }
}

fn db(e: sqlx::Error) -> ApiError {
    ApiError::from(anyhow::Error::from(e))
}

/// Change a wallet and record it in the ledger, in the caller's transaction.
/// Fails (rolling the transaction back) if it would go negative.
pub async fn credit(tx: &mut Transaction<'_, Postgres>, account: i64, ink: &str, delta: i64, reason: &str, r#ref: &str) -> Result<(), ApiError> {
    if delta == 0 {
        return Ok(());
    }
    if delta > 0 {
        sqlx::query(
            "insert into wallets (account_id, ink, micro) values ($1, $2, $3)              on conflict (account_id, ink) do update set micro = wallets.micro + excluded.micro",
        )
        .bind(account)
        .bind(ink)
        .bind(delta)
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    } else {
        // A debit is an UPDATE: an upsert would check `micro >= 0` against the
        // negative insert row before merging. No row changed: not enough ink.
        let res = sqlx::query("update wallets set micro = micro + $3 where account_id = $1 and ink = $2")
            .bind(account)
            .bind(ink)
            .bind(delta)
            .execute(&mut **tx)
            .await;
        let changed = match res {
            Err(sqlx::Error::Database(e)) if e.is_check_violation() => 0,
            r => r.map_err(db)?.rows_affected(),
        };
        if changed == 0 {
            return Err(ApiError(StatusCode::CONFLICT, format!("not enough {ink}")));
        }
    }
    sqlx::query("insert into ledger (account_id, ink, delta, reason, ref) values ($1, $2, $3, $4, $5)")
        .bind(account)
        .bind(ink)
        .bind(delta)
        .bind(reason)
        .bind(r#ref)
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    Ok(())
}

async fn wallet(p: &PgPool, account: i64) -> Result<Value, ApiError> {
    let rows = sqlx::query("select ink, micro from wallets where account_id = $1").bind(account).fetch_all(p).await.map_err(db)?;
    let mut w = serde_json::Map::new();
    for ink in INKS {
        let m: i64 = rows.iter().find(|r| r.get::<String, _>(0) == ink).map(|r| r.get(1)).unwrap_or(0);
        w.insert(ink.into(), json!(m));
    }
    Ok(Value::Object(w))
}

// ------------------------------------------------------------------ Studio

/// Credit offline growth since the last visit (capped) and reset the clock.
async fn collect(tx: &mut Transaction<'_, Postgres>, account: i64) -> Result<Value, ApiError> {
    sqlx::query("insert into studios (account_id) values ($1) on conflict do nothing").bind(account).execute(&mut **tx).await.map_err(db)?;
    let elapsed: f64 = sqlx::query("select extract(epoch from now() - collected_at)::float8 from studios where account_id = $1 for update")
        .bind(account)
        .fetch_one(&mut **tx)
        .await
        .map_err(db)?
        .get(0);
    let secs = elapsed.clamp(0.0, (STUDIO_CAP_HOURS * 3600) as f64) as i64;
    let kept = sqlx::query("select ink, count(*) from kept_creatures where account_id = $1 and released_at is null group by ink")
        .bind(account)
        .fetch_all(&mut **tx)
        .await
        .map_err(db)?;
    let mut got = serde_json::Map::new();
    for r in kept {
        let (ink, n): (String, i64) = (r.get(0), r.get(1));
        let amount = STUDIO_RATE_PER_HOUR * n * secs / 3600;
        credit(tx, account, &ink, amount, "studio", "").await?;
        got.insert(ink, json!(amount));
    }
    sqlx::query("update studios set collected_at = now() where account_id = $1").bind(account).execute(&mut **tx).await.map_err(db)?;
    Ok(json!({ "seconds": secs, "ink": got }))
}

async fn studio_view(p: &PgPool, account: i64, collected: Value) -> Result<Json<Value>, ApiError> {
    let kept: Vec<Value> = sqlx::query("select id, hash, species, ink from kept_creatures where account_id = $1 and released_at is null order by id")
        .bind(account)
        .fetch_all(p)
        .await
        .map_err(db)?
        .into_iter()
        .map(|r| json!({ "id": r.get::<i64, _>(0), "hash": format!("{:016x}", r.get::<i64, _>(1) as u64), "species": r.get::<String, _>(2), "ink": r.get::<String, _>(3) }))
        .collect();
    Ok(Json(json!({
        "kept": kept,
        "maxKept": STUDIO_MAX_KEPT,
        "ratePerHour": STUDIO_RATE_PER_HOUR,
        "capHours": STUDIO_CAP_HOURS,
        "collected": collected,
        "wallet": wallet(p, account).await?,
    })))
}

/// GET /v1/studio — collect what kept creatures made while you were away.
pub async fn studio(State(s): State<Shared>, Auth(account): Auth) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    let mut tx = p.begin().await.map_err(db)?;
    let got = collect(&mut tx, account).await?;
    tx.commit().await.map_err(db)?;
    studio_view(p, account, got).await
}

#[derive(Deserialize)]
pub struct KeepReq {
    pub strokes: String,
}

/// POST /v1/studio/keep — keep a creature you drew.
pub async fn keep(State(s): State<Shared>, Auth(account): Auth, Json(req): Json<KeepReq>) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    let wire = B64.decode(req.strokes.as_bytes()).map_err(|_| bad("strokes must be base64"))?;
    let strokes = decode_strokes(&wire).map_err(|e| bad(format!("strokes: {e:?}")))?;
    let Some(recipe) = recipe_for(&s.store, &strokes, &wire).await? else { return Err(ApiError(StatusCode::FORBIDDEN, "blocked".into())) };
    if recipe.kind != Kind::Creature {
        return Err(bad("only creatures can be kept"));
    }
    let mut tx = p.begin().await.map_err(db)?;
    // Collect first so the new creature doesn't earn for time before it was kept.
    let got = collect(&mut tx, account).await?;
    let n: i64 = sqlx::query("select count(*) from kept_creatures where account_id = $1 and released_at is null").bind(account).fetch_one(&mut *tx).await.map_err(db)?.get(0);
    if n >= STUDIO_MAX_KEPT {
        return Err(ApiError(StatusCode::CONFLICT, format!("your Studio holds {STUDIO_MAX_KEPT} creatures; release one first")));
    }
    sqlx::query(
        "insert into kept_creatures (account_id, hash, species, ink) values ($1, $2, $3, $4) \
         on conflict (account_id, hash) do update set released_at = null, kept_at = now()",
    )
    .bind(account)
    .bind(key(ink_geom::canonical_hash(&strokes)))
    .bind(recipe.species_name())
    .bind(recipe.ink.name())
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    studio_view(p, account, got).await
}

/// DELETE /v1/studio/kept/{id} — release a creature back to the wild.
pub async fn release(State(s): State<Shared>, Auth(account): Auth, Path(id): Path<i64>) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    let mut tx = p.begin().await.map_err(db)?;
    let got = collect(&mut tx, account).await?;
    sqlx::query("update kept_creatures set released_at = now() where id = $1 and account_id = $2 and released_at is null")
        .bind(id)
        .bind(account)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    tx.commit().await.map_err(db)?;
    studio_view(p, account, got).await
}

// ------------------------------------------------------------------ Market

fn min_level() -> i64 {
    std::env::var("INK_MARKET_MIN_LEVEL").ok().and_then(|v| v.parse().ok()).unwrap_or(MARKET_MIN_TOTAL_LEVEL)
}

async fn total_level(s: &Shared, account: i64) -> Result<i64, ApiError> {
    Ok(s.store.get_xp(account).await?.into_iter().map(|(_, x)| level(x)).sum())
}

/// GET /v1/market/{ink} — the order book (aggregated by price) and recent trades.
pub async fn book(State(s): State<Shared>, Auth(account): Auth, Path(ink): Path<String>) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    if !INKS[1..].contains(&ink.as_str()) {
        return Err(bad("books exist for red, blue, green and white"));
    }
    let side = |side: &'static str, order: &'static str| {
        let q = format!(
            "select price, sum(remaining)::bigint from orders where ink = $1 and side = '{side}' and status = 'open' group by price order by price {order} limit 10"
        );
        (side, q)
    };
    let mut out = serde_json::Map::new();
    for (name, q) in [side("buy", "desc"), side("sell", "asc")] {
        let rows = sqlx::query(sqlx::AssertSqlSafe(q)).bind(&ink).fetch_all(p).await.map_err(db)?;
        out.insert(name.into(), json!(rows.iter().map(|r| json!({ "price": r.get::<i64, _>(0), "qty": r.get::<i64, _>(1) })).collect::<Vec<_>>()));
    }
    let trades: Vec<Value> = sqlx::query("select price, qty, to_char(at at time zone 'utc', 'HH24:MI:SS') from trades where ink = $1 order by id desc limit 20")
        .bind(&ink)
        .fetch_all(p)
        .await
        .map_err(db)?
        .into_iter()
        .map(|r| json!({ "price": r.get::<i64, _>(0), "qty": r.get::<i64, _>(1), "at": r.get::<String, _>(2) }))
        .collect();
    let lvl = total_level(&s, account).await?;
    Ok(Json(json!({ "ink": ink, "book": out, "trades": trades, "open": lvl >= min_level(), "yourLevel": lvl, "opensAt": min_level(), "wallet": wallet(p, account).await? })))
}

#[derive(Deserialize)]
pub struct OrderReq {
    pub ink: String,
    pub side: String,
    /// Graphite micro per milli-ink (1 ink costs price * 1000 graphite micro).
    pub price: i64,
    /// Micro-ink, a multiple of 1000.
    pub qty: i64,
}

/// POST /v1/market/orders — place a limit order; it matches at once if it can.
pub async fn place(State(s): State<Shared>, Auth(account): Auth, Json(o): Json<OrderReq>) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    if !INKS[1..].contains(&o.ink.as_str()) || !matches!(o.side.as_str(), "buy" | "sell") {
        return Err(bad("ink is red/blue/green/white, side is buy/sell"));
    }
    if o.price <= 0 || o.qty <= 0 || o.qty % MILLI != 0 || o.qty > 1_000_000_000_000 || o.price > 1_000_000_000 {
        return Err(bad("qty is a positive multiple of 1000 micro-ink; price is positive"));
    }
    let lvl = total_level(&s, account).await?;
    if lvl < min_level() {
        return Err(ApiError(StatusCode::FORBIDDEN, format!("the Market opens at total level {} (you: {lvl})", min_level())));
    }
    let recent: i64 = sqlx::query("select count(*) from orders where account_id = $1 and created_at > now() - interval '1 minute'")
        .bind(account)
        .fetch_one(p)
        .await
        .map_err(db)?
        .get(0);
    if recent >= MARKET_MAX_ORDERS_PER_MINUTE {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "slow down: too many orders this minute".into()));
    }

    let mut tx = p.begin().await.map_err(db)?;
    // Escrow what the order offers.
    let id: i64 = sqlx::query("insert into orders (account_id, ink, side, price, qty, remaining) values ($1, $2, $3, $4, $5, $5) returning id")
        .bind(account)
        .bind(&o.ink)
        .bind(&o.side)
        .bind(o.price)
        .bind(o.qty)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?
        .get(0);
    let r = format!("order:{id}");
    if o.side == "sell" {
        credit(&mut tx, account, &o.ink, -o.qty, "escrow", &r).await?;
    } else {
        credit(&mut tx, account, "graphite", -(o.qty / MILLI) * o.price, "escrow", &r).await?;
    }

    // Match against the best resting orders, locking each one.
    let mut remaining = o.qty;
    let mut fills = Vec::new();
    while remaining > 0 {
        let q = if o.side == "buy" {
            "select id, account_id, price, remaining from orders where ink = $1 and side = 'sell' and status = 'open' and price <= $2 and account_id <> $3 \
             order by price asc, id asc limit 1 for update"
        } else {
            "select id, account_id, price, remaining from orders where ink = $1 and side = 'buy' and status = 'open' and price >= $2 and account_id <> $3 \
             order by price desc, id asc limit 1 for update"
        };
        let Some(m) = sqlx::query(q).bind(&o.ink).bind(o.price).bind(account).fetch_optional(&mut *tx).await.map_err(db)? else { break };
        let (mid, macct, mprice, mrem): (i64, i64, i64, i64) = (m.get(0), m.get(1), m.get(2), m.get(3));
        let fill = remaining.min(mrem);
        let (buyer, seller, buy_order, sell_order, buy_limit) = if o.side == "buy" { (account, macct, id, mid, o.price) } else { (macct, account, mid, id, mprice) };
        let paid = (fill / MILLI) * mprice; // trades happen at the resting order's price
        let reserved = (fill / MILLI) * buy_limit;
        credit(&mut tx, buyer, &o.ink, fill, "trade", &format!("order:{buy_order}")).await?;
        credit(&mut tx, seller, "graphite", paid, "trade", &format!("order:{sell_order}")).await?;
        // The buyer escrowed at their limit; refund any price improvement.
        credit(&mut tx, buyer, "graphite", reserved - paid, "refund", &format!("order:{buy_order}")).await?;
        sqlx::query("update orders set remaining = remaining - $2, status = case when remaining - $2 = 0 then 'filled' else status end where id = $1")
            .bind(mid)
            .bind(fill)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query("insert into trades (ink, buy_order, sell_order, price, qty) values ($1, $2, $3, $4, $5)")
            .bind(&o.ink)
            .bind(buy_order)
            .bind(sell_order)
            .bind(mprice)
            .bind(fill)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        remaining -= fill;
        fills.push(json!({ "with": mid, "price": mprice, "qty": fill }));
    }
    sqlx::query("update orders set remaining = $2, status = case when $2 = 0 then 'filled' else 'open' end where id = $1")
        .bind(id)
        .bind(remaining)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({ "order": id, "remaining": remaining, "fills": fills, "wallet": wallet(p, account).await? })))
}

/// Cancel an open order and return its unfilled escrow. `account` limits it
/// to that player's orders; `None` is for operators and tests.
pub async fn cancel_order(p: &PgPool, account: Option<i64>, id: i64) -> Result<bool, ApiError> {
    let mut tx = p.begin().await.map_err(db)?;
    let Some(o) = sqlx::query("select account_id, ink, side, price, remaining from orders where id = $1 and ($2::bigint is null or account_id = $2) and status = 'open' for update")
        .bind(id)
        .bind(account)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?
    else {
        return Ok(false);
    };
    let (owner, ink, side, price, rem): (i64, String, String, i64, i64) = (o.get(0), o.get(1), o.get(2), o.get(3), o.get(4));
    let r = format!("order:{id}");
    if side == "sell" {
        credit(&mut tx, owner, &ink, rem, "cancel", &r).await?;
    } else {
        credit(&mut tx, owner, "graphite", (rem / MILLI) * price, "cancel", &r).await?;
    }
    sqlx::query("update orders set status = 'cancelled' where id = $1").bind(id).execute(&mut *tx).await.map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(true)
}

/// DELETE /v1/market/orders/{id} — cancel and return the unfilled escrow.
pub async fn cancel(State(s): State<Shared>, Auth(account): Auth, Path(id): Path<i64>) -> Result<Json<Value>, ApiError> {
    let p = pg(&s)?;
    if !cancel_order(p, Some(account), id).await? {
        return Err(ApiError(StatusCode::NOT_FOUND, "no open order of yours with that id".into()));
    }
    Ok(Json(json!({ "cancelled": id, "wallet": wallet(p, account).await? })))
}

/// The S8 reconciliation: per ink, wallets equal the ledger, and everything
/// ever minted is in a wallet or in open-order escrow.
pub async fn reconcile_pool(p: &PgPool) -> anyhow::Result<Value> {
    let mut out = Vec::new();
    let mut ok = true;
    for ink in INKS {
        let wallets: i64 = sqlx::query("select coalesce(sum(micro), 0)::bigint from wallets where ink = $1").bind(ink).fetch_one(p).await?.get(0);
        let ledger: i64 = sqlx::query("select coalesce(sum(delta), 0)::bigint from ledger where ink = $1").bind(ink).fetch_one(p).await?.get(0);
        let minted: i64 = sqlx::query("select coalesce(sum(delta), 0)::bigint from ledger where ink = $1 and reason = 'studio'").bind(ink).fetch_one(p).await?.get(0);
        let escrow_ink: i64 = sqlx::query("select coalesce(sum(remaining), 0)::bigint from orders where ink = $1 and side = 'sell' and status = 'open'")
            .bind(ink)
            .fetch_one(p)
            .await?
            .get(0);
        let escrow_graphite: i64 = if ink == "graphite" {
            sqlx::query("select coalesce(sum((remaining / 1000) * price), 0)::bigint from orders where side = 'buy' and status = 'open'").fetch_one(p).await?.get(0)
        } else {
            0
        };
        let escrow = escrow_ink + escrow_graphite;
        let balanced = wallets == ledger && minted == wallets + escrow;
        ok &= balanced;
        out.push(json!({ "ink": ink, "wallets": wallets, "ledger": ledger, "minted": minted, "escrow": escrow, "balanced": balanced }));
    }
    Ok(json!({ "ok": ok, "inks": out }))
}

/// GET /v1/admin/reconcile — the ledger check, for the console and alerts.
pub async fn reconcile(State(s): State<Shared>, Admin(_): Admin) -> Result<Json<Value>, ApiError> {
    Ok(Json(reconcile_pool(pg(&s)?).await?))
}
