//! Start-up: settings, logging, database, server.

use std::net::{Ipv4Addr, SocketAddr};

use anyhow::Context;
use api::{AppState, config::Config, telemetry};
use infrastructure::{
    postgres,
    redis::{self, RateLimiter},
};
use tokio::{net::TcpListener, signal};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok(); // `.env` only exists on your machine

    let config = Config::load().context("invalid settings")?;
    telemetry::init(config.log_format);

    let pool = postgres::connect(&config.database_url).context("invalid DATABASE_URL")?;
    postgres::migrate(&pool).await.context("migrating")?;
    let redis = redis::connect(&config.redis_url).context("invalid REDIS_URL")?;

    let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, config.port));
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("can't listen on {addr}"))?;
    tracing::info!(%addr, "listening");

    let state = AppState {
        pool,
        limiter: RateLimiter::new(redis),
    };
    axum::serve(listener, api::app(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("server error")
}

/// Wait for Ctrl+C, or the SIGTERM a host sends before stopping us.
async fn shutdown_signal() {
    let terminate = async {
        match signal::unix::signal(signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };

    tokio::select! {
        _ = signal::ctrl_c() => {},
        () = terminate => {},
    }
    tracing::info!("shutting down");
}
