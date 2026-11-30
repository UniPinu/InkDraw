//! ink-worker server.
//!
//! ```text
//! ink-worker            run the queue forever (recurring jobs self-schedule)
//! ink-worker once KIND  run one job now: chronicle | director | titan
//! ```
//! Environment: `DATABASE_URL` (required), `ANTHROPIC_API_KEY` and
//! `INK_WRITER_MODEL` (optional; default claude-opus-5-5).

use std::time::Duration;

use ink_api::claude::Claude;
use ink_api::store::Store;
use ink_worker::{claim, ensure_scheduled, finish, period_for, run, Job, KINDS};

fn main() -> anyhow::Result<()> {
    // Load local dev settings before the runtime starts any threads.
    ink_api::devenv::load();
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(serve())
}

async fn serve() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let url = std::env::var("DATABASE_URL").map_err(|_| anyhow::anyhow!("DATABASE_URL is required"))?;
    let Store::Pg(pool) = Store::connect(&url).await? else { unreachable!() };
    let claude = std::env::var("ANTHROPIC_API_KEY").ok().filter(|k| !k.is_empty()).map(|k| {
        let model = std::env::var("INK_WRITER_MODEL").unwrap_or_else(|_| "claude-opus-5-5".into());
        Claude::new(k, std::env::var("ANTHROPIC_BASE_URL").ok(), model, Duration::from_secs(120))
    });
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("once") {
        let kind = args.get(1).cloned().unwrap_or_default();
        let out = run(&pool, claude.as_ref(), &Job { id: 0, kind, payload: serde_json::json!({}) }).await?;
        println!("{out}");
        return Ok(());
    }
    for k in KINDS {
        ensure_scheduled(&pool, k, Duration::from_secs(60)).await?;
    }
    tracing::info!("ink-worker running");
    loop {
        match claim(&pool).await? {
            Some(job) => {
                tracing::info!(job = job.id, kind = %job.kind, "running");
                let res = run(&pool, claude.as_ref(), &job).await;
                match &res {
                    Ok(v) => tracing::info!(job = job.id, result = %v, "done"),
                    Err(e) => tracing::warn!(job = job.id, "failed: {e:#}"),
                }
                finish(&pool, job.id, res.err().map(|e| format!("{e:#}"))).await?;
                ensure_scheduled(&pool, &job.kind, period_for(&job.kind)).await?;
            }
            None => tokio::time::sleep(Duration::from_secs(5)).await,
        }
    }
}
