use hitori::{api, config::Config, db, metadata, scanner, state::AppState};
use std::sync::{Arc, Mutex};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,tower_http=warn")))
        .init();

    let cfg = Config::from_env();
    std::fs::create_dir_all(cfg.artwork_dir())?;
    std::fs::create_dir_all(cfg.uploads_dir())?;
    let conn = db::open(&cfg.db_path())?;
    hitori::downloads::recover_interrupted_jobs(&conn);
    let bind = cfg.bind.clone();
    tracing::info!(
        "data: {}  library: {}  bind: {bind}",
        cfg.data_dir.display(),
        cfg.library_dir.display()
    );
    let state = AppState::new(Arc::new(Mutex::new(conn)), cfg);

    // Initial scan + watcher + enrichment worker run in the background.
    {
        let st = state.clone();
        tokio::spawn(async move {
            if let Err(e) = scanner::run_scan(&st).await {
                tracing::warn!("initial scan failed: {e}");
            }
        });
    }
    scanner::spawn_watcher(state.clone());
    metadata::spawn_worker(state.clone());
    hitori::audiomuse::spawn_worker(state.clone());
    tokio::spawn(hitori::romaji::backfill_search_romaji(state.clone()));

    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("Hitori listening on http://{}", listener.local_addr()?);
    axum::serve(listener, api::router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
