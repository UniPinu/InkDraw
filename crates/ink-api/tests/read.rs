//! The Reader pipeline end to end, against a mock Messages API.
//! Set DATABASE_URL to also run it against PostgreSQL.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use http_body_util::BodyExt;
use ink_api::claude::Claude;
use ink_api::store::Store;
use ink_api::{app, AppState};
use ink_geom::{encode_strokes, Ink};
use ink_reader::samples::quadruped;
use serde_json::{json, Value};
use tower::ServiceExt;

#[derive(Clone)]
struct Mock {
    calls: Arc<AtomicUsize>,
    reading: Arc<Mutex<Value>>,
    guardian: Arc<Mutex<Value>>,
    refuse_reader: bool,
}

async fn messages(State(m): State<Mock>, headers: HeaderMap, Json(req): Json<Value>) -> (StatusCode, Json<Value>) {
    m.calls.fetch_add(1, Ordering::SeqCst);
    assert_eq!(headers["anthropic-version"], "2026-10-21");
    assert_eq!(headers["x-api-key"], "test-key");
    assert_eq!(req["output_config"]["format"]["type"], "json_schema");
    assert_eq!(req["fallbacks"], "default");
    let system = req["system"].as_str().unwrap();
    let is_guardian = system.contains("You are the Guardian");
    if !is_guardian {
        // The Reader sees two images plus the geometry summary.
        let content = req["messages"][0]["content"].as_array().unwrap();
        assert_eq!(content.iter().filter(|b| b["type"] == "image").count(), 2);
        if m.refuse_reader {
            return (StatusCode::OK, Json(json!({ "content": [], "stop_reason": "refusal", "stop_details": { "type": "refusal", "category": null } })));
        }
    }
    let body = if is_guardian { m.guardian.lock().unwrap().clone() } else { m.reading.lock().unwrap().clone() };
    (StatusCode::OK, Json(json!({ "content": [{ "type": "text", "text": body.to_string() }], "stop_reason": "end_turn" })))
}

async fn start_mock(m: Mock) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route("/v1/messages", post(messages)).with_state(m);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

fn good_reading() -> Value {
    // quadruped(): 0 body, 1 eye, 2-5 legs, 6 tail. The vision Reader also
    // calls the tail a tail but reads two of the legs as a single pair.
    json!({
        "kind": "creature", "facing": "right", "confidence": 91,
        "marks": [
            { "kind": "body", "strokes": [0], "parent": null },
            { "kind": "eye", "strokes": [1], "parent": 0 },
            { "kind": "leg", "strokes": [2], "parent": 0 },
            { "kind": "leg", "strokes": [3], "parent": 0 },
            { "kind": "leg", "strokes": [4], "parent": 0 },
            { "kind": "leg", "strokes": [5], "parent": 0 },
            { "kind": "tail", "strokes": [6], "parent": 0 }
        ]
    })
}

fn safe() -> Value {
    json!({ "verdict": "safe", "categories": [], "reason": "a doodle of an animal" })
}

async fn setup(store: Store, reading: Value, guardian: Value, refuse_reader: bool) -> (Router, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let url = start_mock(Mock { calls: calls.clone(), reading: Arc::new(Mutex::new(reading)), guardian: Arc::new(Mutex::new(guardian)), refuse_reader }).await;
    let claude = Claude::new("test-key".into(), Some(url), "claude-opus-5-5".into(), Duration::from_secs(5));
    (app(Arc::new(AppState { store, claude: Some(claude) })), calls)
}

async fn post_read(app: &Router, body: Vec<u8>) -> Value {
    let res = app.clone().oneshot(Request::post("/v1/read").body(Body::from(body)).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

async fn reading_is_cached_after_vision(store: Store, x: i16) {
    let (app, calls) = setup(store, good_reading(), safe(), false).await;
    let strokes = encode_strokes(&quadruped(Ink::Graphite, x, 1000));
    let first = post_read(&app, strokes.clone()).await;
    assert_eq!(first["source"], "vision", "{first}");
    assert_eq!(first["recipe"]["readerVersion"], 1001);
    assert_eq!(first["recipe"]["confidence"], 91);
    assert_eq!(first["needsChoice"], false);
    assert_eq!(first["guardian"]["verdict"], "safe");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "reader and guardian run once each");
    let second = post_read(&app, strokes).await;
    assert_eq!(second["source"], "cache");
    assert_eq!(second["recipeBin"], first["recipeBin"]);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "a cache hit makes no model calls");
    // The binary recipe drives the same rig the client builds.
    use base64::Engine;
    let bin = base64::engine::general_purpose::STANDARD.decode(first["recipeBin"].as_str().unwrap()).unwrap();
    let r = ink_reader::Recipe::decode(&bin).unwrap();
    let mut w = ink_core::World::new(1);
    assert!(w.spawn_recipe(quadruped(Ink::Graphite, x, 1000), r).is_ok());
}

#[tokio::test]
async fn vision_reading_then_cache_in_memory() {
    reading_is_cached_after_vision(Store::memory(), 1000).await;
}

#[tokio::test]
async fn vision_reading_then_cache_in_postgres() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping the PostgreSQL run");
        return;
    };
    let store = Store::connect(&url).await.unwrap();
    // Clear only this test drawing's rows so a previous run's cache can't answer.
    let x = 1234;
    let hash = ink_api::store::key(ink_geom::canonical_hash(&quadruped(Ink::Graphite, x, 1000)));
    if let Store::Pg(pool) = &store {
        sqlx::query("delete from review_queue where hash = $1").bind(hash).execute(pool).await.unwrap();
        sqlx::query("delete from guardian_decisions where hash = $1").bind(hash).execute(pool).await.unwrap();
        sqlx::query("delete from recipes where hash = $1").bind(hash).execute(pool).await.unwrap();
    }
    reading_is_cached_after_vision(store, x).await;
}

#[tokio::test]
async fn guardian_block_stops_the_drawing_and_queues_review() {
    let store = Store::memory();
    let (app, calls) = setup(store.clone(), good_reading(), json!({ "verdict": "block", "categories": ["hateful_symbol"], "reason": "x" }), false).await;
    let strokes = encode_strokes(&quadruped(Ink::Red, 900, 900));
    let res = post_read(&app, strokes.clone()).await;
    assert_eq!(res["blocked"], true);
    assert_eq!(store.reviews("open").await.unwrap().len(), 1);
    let again = post_read(&app, strokes).await;
    assert_eq!(again["blocked"], true);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "a blocked drawing is never sent again");
}

#[tokio::test]
async fn invalid_reading_falls_back_to_on_device_with_a_choice() {
    let mut r = good_reading();
    r["marks"][6]["kind"] = json!("leg"); // the tail points up: not a leg
    let (app, _) = setup(Store::memory(), r, safe(), false).await;
    let res = post_read(&app, encode_strokes(&quadruped(Ink::Graphite, 1000, 1000))).await;
    assert_eq!(res["source"], "on-device");
    assert_eq!(res["needsChoice"], true);
    assert_eq!(res["recipe"]["readerVersion"], 1);
}

#[tokio::test]
async fn refusal_falls_back_to_on_device() {
    let (app, _) = setup(Store::memory(), good_reading(), safe(), true).await;
    let res = post_read(&app, encode_strokes(&quadruped(Ink::Graphite, 1000, 1000))).await;
    assert_eq!(res["source"], "on-device");
    assert_eq!(res["blocked"], false);
}

#[tokio::test]
async fn without_a_model_the_reader_is_on_device() {
    let app = app(Arc::new(AppState { store: Store::memory(), claude: None }));
    let res = post_read(&app, encode_strokes(&quadruped(Ink::Graphite, 1000, 1000))).await;
    assert_eq!(res["source"], "on-device");
    assert_eq!(res["guardian"]["verdict"], "unchecked");
    let bad = app.clone().oneshot(Request::post("/v1/read").body(Body::from(vec![9u8, 9, 9])).unwrap()).await.unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
}
