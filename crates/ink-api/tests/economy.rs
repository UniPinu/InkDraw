//! The Studio and the Market against PostgreSQL (skipped without DATABASE_URL).

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use http_body_util::BodyExt;
use ink_api::store::Store;
use ink_api::{app, AppState};
use ink_geom::{encode_strokes, stroke, Ink};
use ink_reader::samples::quadruped;
use serde_json::{json, Value};
use tower::ServiceExt;

async fn call(app: &Router, method: &str, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(if body.is_null() { Body::empty() } else { Body::from(body.to_string()) })
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let st = res.status();
    (st, serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap_or(Value::Null))
}

fn creature(ink: Ink, salt: i16) -> String {
    let mut s = quadruped(ink, 1000, 1000);
    s.push(stroke(ink, &[(1090, 990), (1100 + salt, 950)]));
    B64.encode(encode_strokes(&s))
}

fn w(v: &Value, ink: &str) -> i64 {
    v["wallet"][ink].as_i64().unwrap()
}

#[tokio::test]
async fn studio_growth_market_matching_and_a_balanced_ledger() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let store = Store::connect(&url).await.unwrap();
    let Store::Pg(pool) = store.clone() else { unreachable!() };
    let app = app(Arc::new(AppState { store, claude: None }));
    // A shared dev database may hold open orders from earlier runs: cancel
    // them properly (refunding escrow) so this run's book starts empty.
    async fn clear_books(pool: &sqlx::PgPool) {
        let open: Vec<i64> = sqlx::query_scalar("select id from orders where status = 'open'").fetch_all(pool).await.unwrap();
        for id in open {
            ink_api::economy::cancel_order(pool, None, id).await.unwrap();
        }
    }
    clear_books(&pool).await;
    let salt = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() % 800) as i16;

    let mut tok = Vec::new();
    let mut ids = Vec::new();
    for n in ["Seller", "Buyer"] {
        let req = Request::post("/v1/accounts/guest").header("content-type", "application/json").body(Body::from(json!({ "name": n }).to_string())).unwrap();
        let v: Value = serde_json::from_slice(&app.clone().oneshot(req).await.unwrap().into_body().collect().await.unwrap().to_bytes()).unwrap();
        tok.push(v["accessToken"].as_str().unwrap().to_string());
        ids.push(v["account"]["id"].as_i64().unwrap());
    }
    let (a, b) = (&tok[0], &tok[1]);

    // The Studio: a red creature for the seller, a graphite one for the buyer.
    let (st, v) = call(&app, "POST", "/v1/studio/keep", a, json!({ "strokes": creature(Ink::Red, salt) })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["kept"].as_array().unwrap().len(), 1);
    call(&app, "POST", "/v1/studio/keep", b, json!({ "strokes": creature(Ink::Graphite, salt) })).await;
    assert_eq!(call(&app, "POST", "/v1/studio/keep", a, json!({ "strokes": B64.encode(encode_strokes(&[stroke(Ink::Red, &[(0, 0), (300, 0)])])) })).await.0, StatusCode::BAD_REQUEST, "planks can't be kept");

    // Away for five hours: 5 x 0.25 ink. Away for twenty: capped at twelve.
    sqlx::query("update studios set collected_at = now() - interval '5 hours' where account_id = $1").bind(ids[0]).execute(&pool).await.unwrap();
    sqlx::query("update studios set collected_at = now() - interval '20 hours' where account_id = $1").bind(ids[1]).execute(&pool).await.unwrap();
    let (_, sa) = call(&app, "GET", "/v1/studio", a, Value::Null).await;
    let (_, sb) = call(&app, "GET", "/v1/studio", b, Value::Null).await;
    let red = w(&sa, "red");
    assert!((1_249_000..=1_251_000).contains(&red), "five hours of one red creature: {red}");
    assert_eq!(w(&sb, "graphite"), 3_000_000, "growth is capped at 12 hours");
    let (_, again) = call(&app, "GET", "/v1/studio", a, Value::Null).await;
    assert!(w(&again, "red") - red < 2_000, "collecting twice doesn't double-pay");

    // The Market is closed below the level gate.
    unsafe { std::env::remove_var("INK_MARKET_MIN_LEVEL") };
    assert_eq!(call(&app, "POST", "/v1/market/orders", a, json!({ "ink": "red", "side": "sell", "price": 1000, "qty": 1000 })).await.0, StatusCode::FORBIDDEN);
    // SAFETY: this test binary has a single test.
    unsafe { std::env::set_var("INK_MARKET_MIN_LEVEL", "0") };

    // The buyer rests a bid; the seller's lower ask fills it at the bid's price.
    let (st, bid) = call(&app, "POST", "/v1/market/orders", b, json!({ "ink": "red", "side": "buy", "price": 1500, "qty": 500_000 })).await;
    assert_eq!(st, StatusCode::OK, "{bid}");
    assert_eq!(bid["remaining"], 500_000);
    assert_eq!(w(&bid, "graphite"), 3_000_000 - 750_000, "the bid escrows its cost");
    let (st, ask) = call(&app, "POST", "/v1/market/orders", a, json!({ "ink": "red", "side": "sell", "price": 1200, "qty": 800_000 })).await;
    assert_eq!(st, StatusCode::OK, "{ask}");
    assert_eq!(ask["fills"][0]["price"], 1500, "trades happen at the resting order's price");
    assert_eq!(ask["remaining"], 300_000);
    assert_eq!(w(&ask, "graphite"), 750_000);
    let (_, sb) = call(&app, "GET", "/v1/studio", b, Value::Null).await;
    assert_eq!(w(&sb, "red"), 500_000);

    // Price improvement: a bid above a resting ask pays the ask and gets the rest back.
    let (_, c) = call(&app, "DELETE", &format!("/v1/market/orders/{}", ask["order"]), a, Value::Null).await;
    assert!(w(&c, "red") >= red - 800_000 + 300_000 - 1, "cancelling returns the unfilled escrow");
    call(&app, "POST", "/v1/market/orders", a, json!({ "ink": "red", "side": "sell", "price": 1000, "qty": 100_000 })).await;
    let before = w(&call(&app, "GET", "/v1/studio", b, Value::Null).await.1, "graphite");
    let (_, imp) = call(&app, "POST", "/v1/market/orders", b, json!({ "ink": "red", "side": "buy", "price": 1400, "qty": 100_000 })).await;
    assert_eq!(imp["remaining"], 0);
    assert_eq!(before - w(&imp, "graphite"), 100_000, "paid 100 x 1000, not 100 x 1400");

    // You can't sell what you don't have; nothing is created.
    assert_eq!(call(&app, "POST", "/v1/market/orders", a, json!({ "ink": "blue", "side": "sell", "price": 1000, "qty": 1000 })).await.0, StatusCode::CONFLICT);

    // Two bids race for one ask: the ask fills once.
    call(&app, "POST", "/v1/market/orders", a, json!({ "ink": "red", "side": "sell", "price": 2000, "qty": 100_000 })).await;
    let order = json!({ "ink": "red", "side": "buy", "price": 2000, "qty": 100_000 });
    let (x, y) = tokio::join!(call(&app, "POST", "/v1/market/orders", b, order.clone()), call(&app, "POST", "/v1/market/orders", b, order));
    let filled = 200_000 - x.1["remaining"].as_i64().unwrap() - y.1["remaining"].as_i64().unwrap();
    assert_eq!(filled, 100_000, "{x:?} {y:?}");

    // Velocity limit: ten orders a minute.
    let mut last = StatusCode::OK;
    for _ in 0..12 {
        last = call(&app, "POST", "/v1/market/orders", b, json!({ "ink": "green", "side": "buy", "price": 1, "qty": 1000 })).await.0;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);

    clear_books(&pool).await;
    // Spike S8's check: every ink reconciles.
    let r = ink_api::economy::reconcile_pool(&pool).await.unwrap();
    assert_eq!(r["ok"], true, "{r:#}");
}
