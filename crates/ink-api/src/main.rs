//! ink-api server.
//!
//! Environment:
//! - `DATABASE_URL`        PostgreSQL; without it an in-memory store is used.
//! - `ANTHROPIC_API_KEY`   enables the vision Reader and the Guardian.
//! - `INK_READER_MODEL`    model for both (default `claude-opus-5-5`).
//! - `ANTHROPIC_BASE_URL`  override for tests and proxies.
//! - `PORT`                default 8787.

use std::sync::Arc;
use std::time::Duration;

use ink_api::claude::Claude;
use ink_api::store::Store;
use ink_api::{app, AppState};

fn main() -> anyhow::Result<()> {
    // Load local dev settings before the runtime starts any threads.
    ink_api::devenv::load();
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(run())
}

async fn run() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let store = match std::env::var("DATABASE_URL") {
        Ok(url) => Store::connect(&url).await?,
        Err(_) => {
            tracing::warn!("DATABASE_URL not set: using an in-memory store (data is lost on restart)");
            Store::memory()
        }
    };
    let claude = std::env::var("ANTHROPIC_API_KEY").ok().filter(|k| !k.is_empty()).map(|key| {
        let model = std::env::var("INK_READER_MODEL").unwrap_or_else(|_| "claude-opus-5-5".into());
        let mut c = Claude::new(key, std::env::var("ANTHROPIC_BASE_URL").ok(), model, Duration::from_secs(20));
        c.speed = std::env::var("INK_READER_SPEED").ok().filter(|s| s == "fast");
        c
    });
    if claude.is_none() {
        tracing::warn!("ANTHROPIC_API_KEY not set: the Reader runs on-device only and the Guardian is off");
    }
    let state = Arc::new(AppState { store, claude });
    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8787);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!("ink-api listening on :{port}");
    axum::serve(listener, app(state)).await?;
    Ok(())
}
