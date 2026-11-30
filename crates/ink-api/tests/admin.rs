//! Moderation: the review queue, decisions, reports and the audit log.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use ink_api::store::{GuardianDecision, Store};
use ink_api::{app, AppState};
use ink_geom::{canonical_hash, encode_strokes, Ink};
use ink_reader::samples::quadruped;
use serde_json::{json, Value};
use tower::ServiceExt;

const TOKEN: &str = "test-admin-token-0123456789abcdef";

async fn call(app: &Router, method: &str, path: &str, auth: Option<&str>, body: Body) -> (StatusCode, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(t) = auth {
        req = req.header("authorization", format!("Bearer {t}")).header("x-admin-actor", "mod-alice");
    }
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    (status, res.into_body().collect().await.unwrap().to_bytes().to_vec())
}

fn json_of(b: &[u8]) -> Value {
    serde_json::from_slice(b).unwrap()
}

#[tokio::test]
async fn people_decide_contested_drawings() {
    // SAFETY: set once, before any request reads it; no other test changes it.
    unsafe { std::env::set_var("INK_ADMIN_TOKEN", TOKEN) };
    let store = Store::memory();
    let app = app(Arc::new(AppState { store: store.clone(), claude: None }));
    let strokes = quadruped(Ink::Graphite, 1000, 1000);
    let wire = encode_strokes(&strokes);
    let hash = canonical_hash(&strokes);

    // The Guardian blocked a drawing and queued it.
    store.put_drawing(hash, &wire).await.unwrap();
    store
        .put_guardian(hash, &GuardianDecision { verdict: "block".into(), categories: vec!["hateful_symbol".into()], reason: "x".into(), source: "model".into() })
        .await
        .unwrap();
    store.add_review(hash, "guardian block", "guardian", None).await.unwrap();
    let (_, b) = call(&app, "POST", "/v1/read", None, Body::from(wire.clone())).await;
    assert_eq!(json_of(&b)["blocked"], true);

    // Admin routes need the token.
    assert_eq!(call(&app, "GET", "/v1/admin/reviews", None, Body::empty()).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "GET", "/v1/admin/reviews", Some("wrong-token-wrong-token-wrong"), Body::empty()).await.0, StatusCode::UNAUTHORIZED);
    let (st, b) = call(&app, "GET", "/v1/admin/reviews", Some(TOKEN), Body::empty()).await;
    assert_eq!(st, StatusCode::OK);
    let queue = json_of(&b);
    assert_eq!(queue.as_array().unwrap().len(), 1);
    let id = queue[0]["id"].as_i64().unwrap();
    assert_eq!(queue[0]["verdict"], "block");

    // The moderator looks at it.
    let (st, png) = call(&app, "GET", &format!("/v1/admin/drawings/{hash:016x}"), Some(TOKEN), Body::empty()).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(&png[1..4], b"PNG");

    // ...and overturns it: the drawing may now come alive.
    let (st, _) = call(&app, "POST", &format!("/v1/admin/reviews/{id}"), Some(TOKEN), Body::from(json!({ "decision": "overturn", "note": "a cat" }).to_string())).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(call(&app, "POST", &format!("/v1/admin/reviews/{id}"), Some(TOKEN), Body::from(json!({ "decision": "uphold" }).to_string())).await.0, StatusCode::CONFLICT);
    let (_, b) = call(&app, "POST", "/v1/read", None, Body::from(wire)).await;
    assert_eq!(json_of(&b)["blocked"], false);

    // A player reports it again; it re-enters the queue.
    let (_, g) = call(&app, "POST", "/v1/accounts/guest", None, Body::from(json!({ "name": "Rae" }).to_string())).await;
    let player = json_of(&g)["accessToken"].as_str().unwrap().to_string();
    let rep = Request::post("/v1/reports")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {player}"))
        .body(Body::from(json!({ "hash": format!("{hash:016x}"), "reason": "rude" }).to_string()))
        .unwrap();
    assert_eq!(app.clone().oneshot(rep).await.unwrap().status(), StatusCode::OK);
    let (_, b) = call(&app, "GET", "/v1/admin/reviews", Some(TOKEN), Body::empty()).await;
    assert_eq!(json_of(&b)[0]["source"], "report");

    // Everything is in the audit log.
    let (_, b) = call(&app, "GET", "/v1/admin/audit", Some(TOKEN), Body::empty()).await;
    let audit = json_of(&b);
    let actions: Vec<&str> = audit.as_array().unwrap().iter().map(|a| a["action"].as_str().unwrap()).collect();
    assert_eq!(actions, vec!["report", "review.overturned"]);
    assert_eq!(audit[1]["actor"], "mod-alice");
}
