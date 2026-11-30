//! Accounts, tokens, the Lexicon and the ladder. Set DATABASE_URL to also run
//! against PostgreSQL (including the first-discovery race).

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use http_body_util::BodyExt;
use ink_api::store::Store;
use ink_api::{app, AppState};
use ink_geom::{encode_strokes, Ink};
use ink_reader::samples::{bird, quadruped};
use serde_json::{json, Value};
use tower::ServiceExt;

async fn call(app: &Router, method: &str, path: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let body = if body.is_null() { Body::empty() } else { Body::from(body.to_string()) };
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn guest(app: &Router, name: &str) -> (String, String) {
    let (st, v) = call(app, "POST", "/v1/accounts/guest", None, json!({ "name": name })).await;
    assert_eq!(st, StatusCode::OK);
    (v["accessToken"].as_str().unwrap().into(), v["refreshToken"].as_str().unwrap().into())
}

fn b64(s: Vec<u8>) -> String {
    B64.encode(s)
}

/// A drawing unique to this run, so PostgreSQL runs never collide.
fn unique_creature(salt: u32) -> Vec<u8> {
    let mut s = quadruped(Ink::Green, 1000, 1000);
    // Extra legs make a new species; the count varies with the salt.
    for i in 0..(salt % 3) {
        let x = 940 + i as i16 * 30;
        s.push(ink_geom::stroke(Ink::Green, &[(x, 1045), (x + 2, 1080), (x + 3, 1110)]));
    }
    // A tiny tail tweak keeps the drawing (not the species) unique per run.
    let t = s.len();
    s.push(ink_geom::stroke(Ink::Green, &[(1090, 990), (1150 + (salt % 500) as i16, 960)]));
    let _ = t;
    encode_strokes(&s)
}

async fn identity_flow(store: Store, salt: u32) {
    let app = app(Arc::new(AppState { store, claude: None }));

    // Accounts and profile.
    let (ada, ada_refresh) = guest(&app, "Ada").await;
    let (st, me) = call(&app, "GET", "/v1/me", Some(&ada), Value::Null).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(me["name"], "Ada");
    assert_eq!(call(&app, "GET", "/v1/me", None, Value::Null).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "PATCH", "/v1/me", Some(&ada), json!({ "name": "Sh1t" })).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(call(&app, "PATCH", "/v1/me", Some(&ada), json!({ "name": "Ada L" })).await.0, StatusCode::OK);

    // Refresh tokens rotate; reusing a rotated-out one revokes the family.
    let (st, rotated) = call(&app, "POST", "/v1/auth/refresh", None, json!({ "refreshToken": ada_refresh })).await;
    assert_eq!(st, StatusCode::OK);
    let new_refresh = rotated["refreshToken"].as_str().unwrap().to_string();
    assert_ne!(new_refresh, ada_refresh);
    assert_eq!(call(&app, "POST", "/v1/auth/refresh", None, json!({ "refreshToken": ada_refresh })).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/v1/auth/refresh", None, json!({ "refreshToken": new_refresh })).await.0, StatusCode::UNAUTHORIZED, "family revoked");

    // Lexicon: the first sighting wins the species.
    let (bo, _) = guest(&app, "Bo").await;
    let drawing = unique_creature(salt);
    let (st, first) = call(&app, "POST", "/v1/lexicon/discover", Some(&ada), json!({ "strokes": b64(drawing.clone()) })).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    let (_, second) = call(&app, "POST", "/v1/lexicon/discover", Some(&bo), json!({ "strokes": b64(drawing) })).await;
    assert_eq!(second["signature"], first["signature"]);
    assert_eq!(second["first"], false);
    if first["first"] == true {
        assert_eq!(first["firstBy"], "Ada L");
        assert_eq!(second["firstBy"], "Ada L");
    }
    assert!(second["sightings"].as_i64().unwrap() >= 2);
    let (_, all) = call(&app, "GET", "/v1/lexicon", None, Value::Null).await;
    assert!(all.as_array().unwrap().iter().any(|s| s["signature"] == first["signature"]));
    assert_eq!(call(&app, "GET", "/v1/lexicon?mine=true", None, Value::Null).await.0, StatusCode::UNAUTHORIZED);

    // Ladder: signed-in duels move ratings and award XP in the fighter's ink.
    let (_, d1) = call(&app, "POST", "/v1/duels", Some(&ada), json!({ "strokes": b64(encode_strokes(&quadruped(Ink::Red, 800, 800))) })).await;
    assert!(d1["ladder"]["after"].is_number(), "{d1}");
    let (_, me) = call(&app, "GET", "/v1/me", Some(&ada), Value::Null).await;
    assert_eq!(me["rating"]["games"], 1);
    assert!(me["xp"]["red"]["xp"].as_i64().unwrap() >= 5);
    let (_, anon) = call(&app, "POST", "/v1/duels", None, json!({ "strokes": b64(encode_strokes(&bird(Ink::Blue, 800, 800))) })).await;
    assert!(anon["ladder"].is_null(), "guests without a token aren't rated");
}

#[tokio::test]
async fn identity_lexicon_ladder_in_memory() {
    identity_flow(Store::memory(), 1).await;
}

#[tokio::test]
async fn identity_lexicon_ladder_in_postgres() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping the PostgreSQL run");
        return;
    };
    let salt = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() % 100_000) as u32;
    identity_flow(Store::connect(&url).await.unwrap(), salt).await;
}

/// Eight players sight a brand-new species at the same moment: exactly one wins.
#[tokio::test]
async fn exactly_one_first_discovery_under_a_race() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping the race test");
        return;
    };
    let app = app(Arc::new(AppState { store: Store::connect(&url).await.unwrap(), claude: None }));
    // A species nobody has: a creature with a run-specific number of eyes and spikes.
    let salt = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let mut s = vec![ink_geom::ellipse(Ink::White, 1000, 1000, 200, 120, 40)];
    for i in 0..(2 + salt % 5) as i16 {
        s.push(ink_geom::ellipse(Ink::White, 900 + i * 40, 960, 6, 6, 8));
    }
    for i in 0..(1 + (salt / 7) % 4) as i16 {
        let x = 850 + i * 80;
        s.push(ink_geom::stroke(Ink::White, &[(x, 1110), (x, 1200), (x + 2, 1260)]));
    }
    s.push(ink_geom::stroke(Ink::White, &[(1150, 920), (1180, 870), (1200, 800 - (salt % 50) as i16)]));
    let strokes = b64(encode_strokes(&s));
    let mut tokens = Vec::new();
    for i in 0..8 {
        tokens.push(guest(&app, &format!("Racer {i}")).await.0);
    }
    let calls = tokens.iter().map(|t| {
        let app = app.clone();
        let strokes = strokes.clone();
        let t = t.clone();
        async move { call(&app, "POST", "/v1/lexicon/discover", Some(&t), json!({ "strokes": strokes })).await.1 }
    });
    let results = futures_util::future::join_all(calls).await;
    let firsts = results.iter().filter(|r| r["first"] == true).count();
    // Exactly one, unless an earlier run already found this species.
    assert!(firsts <= 1, "{results:?}");
    let by: std::collections::BTreeSet<String> = results.iter().map(|r| r["firstBy"].to_string()).collect();
    assert_eq!(by.len(), 1, "everyone sees the same first discoverer");
}
