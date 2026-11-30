//! The worker against PostgreSQL (skipped without DATABASE_URL): the queue,
//! the three jobs, approval by a person, and the 70% vote rule.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use http_body_util::BodyExt;
use ink_api::store::Store;
use ink_api::{app, AppState};
use ink_geom::{encode_strokes, stroke, Ink};
use ink_reader::samples::quadruped;
use ink_worker::{claim, ensure_scheduled, finish, run, Job};
use serde_json::{json, Value};
use sqlx::Row;
use tower::ServiceExt;

const ADMIN: &str = "worker-test-admin-token-0123456789";

async fn call(app: &axum::Router, method: &str, path: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let res = app.clone().oneshot(req.body(if body.is_null() { Body::empty() } else { Body::from(body.to_string()) }).unwrap()).await.unwrap();
    let st = res.status();
    (st, serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap_or(Value::Null))
}

#[tokio::test]
async fn jobs_drafts_approval_and_votes() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    // SAFETY: set before any request reads it; this test binary has one test.
    unsafe { std::env::set_var("INK_ADMIN_TOKEN", ADMIN) };
    let store = Store::connect(&url).await.unwrap();
    let Store::Pg(pool) = store.clone() else { unreachable!() };
    let app = app(Arc::new(AppState { store, claude: None }));

    // Players: three guests; two of them see a fresh species, so it is trusted.
    let mut tokens = Vec::new();
    for n in ["Ada", "Bo", "Cy"] {
        let (_, v) = call(&app, "POST", "/v1/accounts/guest", None, json!({ "name": n })).await;
        tokens.push(v["accessToken"].as_str().unwrap().to_string());
    }
    let salt = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() % 900) as i16;
    let mut drawing = quadruped(Ink::Blue, 1000, 1000);
    drawing.push(stroke(Ink::Blue, &[(1090, 990), (1100 + salt, 950)]));
    let wire = B64.encode(encode_strokes(&drawing));
    for t in &tokens[..2] {
        let (st, _) = call(&app, "POST", "/v1/lexicon/discover", Some(t), json!({ "strokes": wire })).await;
        assert_eq!(st, StatusCode::OK);
    }

    // Titan strokes: one per player per day.
    let one = B64.encode(encode_strokes(&[stroke(Ink::Red, &[(100, 100), (160, 140), (220, 90)])]));
    for t in &tokens {
        let (st, v) = call(&app, "POST", "/v1/titan/stroke", Some(t), json!({ "stroke": one })).await;
        assert!(st == StatusCode::OK, "{v}");
    }
    assert_eq!(call(&app, "POST", "/v1/titan/stroke", Some(&tokens[0]), json!({ "stroke": one })).await.0, StatusCode::CONFLICT);

    // The three jobs write drafts (templates: no model in tests).
    let job = |kind: &str| Job { id: 0, kind: kind.into(), payload: json!({}) };
    let c = run(&pool, None, &job("chronicle")).await.unwrap();
    assert!(c["sentences"].as_u64().unwrap() >= 2, "{c}");
    let d = run(&pool, None, &job("director")).await.unwrap();
    assert!(d["wild"].as_u64().unwrap() >= 1, "the twice-seen species is trusted: {d}");
    let t = run(&pool, None, &job("titan")).await.unwrap();
    assert!(t["contributors"].as_u64().unwrap() >= 3, "{t}");

    // Nothing publishes until a person approves it.
    let (_, drafts) = call(&app, "GET", "/v1/admin/drafts", Some(ADMIN), Value::Null).await;
    let page = drafts["pages"][0]["id"].as_i64().unwrap();
    let chron = drafts["chronicles"][0]["id"].as_i64().unwrap();
    assert_eq!(call(&app, "POST", &format!("/v1/admin/pages/{page}"), Some(ADMIN), json!({ "approve": true })).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", &format!("/v1/admin/chronicles/{chron}"), Some(ADMIN), json!({ "approve": true })).await.0, StatusCode::OK);
    let (_, cur) = call(&app, "GET", "/v1/pages/current", None, Value::Null).await;
    assert_eq!(cur["page"]["id"], page);
    assert!(cur["chronicle"]["sentences"].as_array().unwrap().len() >= 2);

    // Votes: a balance change needs 70% of ballots.
    let opts: Vec<String> = cur["page"]["manifest"]["ruleOptions"].as_array().unwrap().iter().map(|o| o["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(opts.len(), 3);
    call(&app, "POST", &format!("/v1/pages/{page}/vote"), Some(&tokens[0]), json!({ "option": opts[0] })).await;
    call(&app, "POST", &format!("/v1/pages/{page}/vote"), Some(&tokens[1]), json!({ "option": opts[0] })).await;
    let (_, tally) = call(&app, "POST", &format!("/v1/pages/{page}/vote"), Some(&tokens[2]), json!({ "option": opts[1] })).await;
    assert_eq!(tally["total"], 3);
    assert_eq!(tally["options"][0]["passes"], false, "2 of 3 is under 70%");
    let (_, tally) = call(&app, "POST", &format!("/v1/pages/{page}/vote"), Some(&tokens[2]), json!({ "option": opts[0] })).await;
    assert_eq!(tally["total"], 3, "one ballot per account; changing it doesn't add one");
    assert_eq!(tally["options"][0]["passes"], true);
    assert_eq!(call(&app, "POST", &format!("/v1/pages/{page}/vote"), Some(&tokens[0]), json!({ "option": "nope" })).await.0, StatusCode::BAD_REQUEST);

    // The queue: two concurrent claims never get the same job; failures retry.
    let kind_a = format!("test-a-{salt}");
    let kind_b = format!("test-b-{salt}");
    ensure_scheduled(&pool, &kind_a, Duration::ZERO).await.unwrap();
    ensure_scheduled(&pool, &kind_a, Duration::ZERO).await.unwrap();
    ensure_scheduled(&pool, &kind_b, Duration::ZERO).await.unwrap();
    let pending: i64 = sqlx::query("select count(*) from jobs where kind = $1 and done_at is null").bind(&kind_a).fetch_one(&pool).await.unwrap().get(0);
    assert_eq!(pending, 1, "one pending run per kind");
    let (x, y) = tokio::join!(claim(&pool), claim(&pool));
    let ids: Vec<i64> = [x.unwrap(), y.unwrap()].into_iter().flatten().filter(|j| j.kind.starts_with("test-")).map(|j| j.id).collect();
    if ids.len() == 2 {
        assert_ne!(ids[0], ids[1]);
    }
    for id in ids {
        finish(&pool, id, Some("boom".into())).await.unwrap();
        let (attempts, done): (i32, bool) = sqlx::query("select attempts, done_at is not null from jobs where id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .map(|r| (r.get(0), r.get(1)))
            .unwrap();
        assert_eq!((attempts, done), (1, false), "a failed job is retried later");
        sqlx::query("update jobs set done_at = now() where id = $1").bind(id).execute(&pool).await.unwrap();
    }
}
