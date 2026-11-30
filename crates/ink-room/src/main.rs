//! ink-room server. Environment: `INK_API_URL` (the Reader service; without
//! it rooms read drawings on-device) and `PORT` (default 8788).

#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let api = std::env::var("INK_API_URL").ok().filter(|s| !s.is_empty()).map(|s| s.trim_end_matches('/').to_string());
    if api.is_none() {
        tracing::warn!("INK_API_URL not set: rooms read drawings on-device");
    }
    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8788);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!("ink-room listening on :{port}");
    axum::serve(listener, ink_room::router(ink_room::Config { api })).await
}
