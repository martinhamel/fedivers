use anyhow::Result;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

pub mod config;
pub mod db;
pub mod federation;
pub mod routes;
pub mod store;

pub use fedivers_core::{httpsig, keys, markdown, proof};

/// Démarre le serveur HTTP (serveur ActivityPub + API client/PWA).
pub async fn serve() -> Result<()> {
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with(tracing_subscriber::fmt::layer())
        .init();

    let config = config::Config::from_env()?;
    let state = store::AppState::new(config.clone())?;

    {
        let state = state.clone();
        tokio::spawn(async move {
            routes::retry_pending_quote_requests(state.clone()).await;
            routes::repair_quote_mentions(state.clone()).await;
            routes::backfill_following(state).await;
        });
    }

    // Purge périodique (files, sessions, nonces, rejeux). Aucun log d'IP.
    {
        let state = state.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(300));
            loop {
                interval.tick().await;
                state.prune().await;
            }
        });
    }

    let app = routes::router(state);
    let listener = tokio::net::TcpListener::bind(config.bind).await?;

    tracing::info!(
        bind = %config.bind,
        domain = %config.domain,
        base_url = %config.base_url,
        "fedivers à l'écoute"
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("installation du handler Ctrl-C");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("installation du handler SIGTERM")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
