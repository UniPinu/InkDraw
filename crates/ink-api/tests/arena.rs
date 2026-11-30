//! Duels and clips through the API. Set DATABASE_URL to also run against PostgreSQL.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use http_body_util::BodyExt;
use ink_api::store::Store;
use ink_api::{app, AppState};
use ink_core::duel::{self, Fighter};
use ink_core::log::{Log, Mode};
use ink_core::World;
use ink_geom::{decode_strokes, encode_strokes, Ink};
use ink_reader::samples::{bird, quadruped};
use ink_reader::Recipe;
use serde_json::{json, Value};
use tower::ServiceExt;

async fn call(app: &Router, req: Request<Body>) -> (StatusCode, Vec<u8>) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    (status, res.into_body().collect().await.unwrap().to_bytes().to_vec())
}

async fn duel(app: &Router, name: &str, strokes: Vec<u8>) -> Value {
    let body = json!({ "name": name, "strokes": B64.encode(strokes) }).to_string();
    let (status, b) = call(app, Request::post("/v1/duels").header("content-type", "application/json").body(Body::from(body)).unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    serde_json::from_slice(&b).unwrap()
}

/// Replays the duel from what the API returned, as a client would.
fn verify(d: &Value) {
    let f = |side: &str| {
        let strokes = decode_strokes(&B64.decode(d[side]["strokes"].as_str().unwrap()).unwrap()).unwrap();
        let recipe = Recipe::decode(&B64.decode(d[side]["recipeBin"].as_str().unwrap()).unwrap()).unwrap();
        Fighter { strokes, recipe }
    };
    let seed = d["seed"].as_u64().unwrap();
    let (r, _) = duel::run(seed, &f("you"), &f("opponent"));
    assert_eq!(format!("{:016x}", r.hash), d["result"]["hash"].as_str().unwrap(), "client replay matches the server's verdict");
    assert_eq!(r.winner.map(|w| w as u64), d["result"]["winner"].as_u64());
}

async fn arena_flow(store: Store) {
    let app = app(Arc::new(AppState { store, claude: None }));
    // First fighter meets a wild one or an earlier entry; second meets someone else's.
    let first = duel(&app, "Ada", encode_strokes(&quadruped(Ink::Red, 800, 900))).await;
    verify(&first);
    let second = duel(&app, "Bo", encode_strokes(&bird(Ink::Blue, 1200, 700))).await;
    verify(&second);
    assert_ne!(second["opponent"]["name"], "Bo");

    // The duel is also a clip that replays to the same verdict.
    let clip = second["clipId"].as_str().unwrap();
    let (status, bytes) = call(&app, Request::get(format!("/v1/clips/{clip}")).body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    let end = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let log = Log::decode(&bytes[8..]).unwrap();
    assert_eq!(log.mode, Mode::Arena);
    let mut w = World::from_log(&log);
    while w.tick < end {
        w.step();
    }
    assert_eq!(format!("{:016x}", w.state_hash()), second["result"]["hash"].as_str().unwrap());
}

#[tokio::test]
async fn duels_and_clips_in_memory() {
    arena_flow(Store::memory()).await;
}

#[tokio::test]
async fn duels_and_clips_in_postgres() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping the PostgreSQL run");
        return;
    };
    arena_flow(Store::connect(&url).await.unwrap()).await;
}

#[tokio::test]
async fn page_clips_roundtrip_and_are_bounded() {
    let app = app(Arc::new(AppState { store: Store::memory(), claude: None }));
    let mut w = World::new(5);
    w.log = Some(Log::new(Mode::Page, 5));
    for t in 0..600 {
        if t == 30 {
            w.spawn(quadruped(Ink::Graphite, 900, 1600), None).unwrap();
        }
        w.step();
    }
    let log = w.log.as_ref().unwrap().encode();
    let body = |start: u32, end: u32| {
        let mut b = start.to_le_bytes().to_vec();
        b.extend_from_slice(&end.to_le_bytes());
        b.extend_from_slice(&log);
        b
    };
    let (status, b) = call(&app, Request::post("/v1/clips").body(Body::from(body(0, 600))).unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    let id = serde_json::from_slice::<Value>(&b).unwrap()["id"].as_str().unwrap().to_string();
    let (status, got) = call(&app, Request::get(format!("/v1/clips/{id}")).body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&got[8..], log.as_slice());
    let (status, _) = call(&app, Request::post("/v1/clips").body(Body::from(body(0, 5000))).unwrap()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "clips are short");
    let (status, _) = call(&app, Request::post("/v1/clips").body(Body::from(vec![0u8; 20])).unwrap()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
