//! Start-up: settings, logging, database, server.

use std::net::{Ipv4Addr, SocketAddr};

use anyhow::Context;
use api::{AppState, config::Config, telemetry};
use infrastructure::{
    lockout::Lockout,
    otp::RedisOtpStore,
    postgres::{self, AppPool, SystemPool},
    rate_limit::RateLimiter,
    redis,
};
use tokio::{net::TcpListener, signal};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok(); // `.env` only exists on your machine

    let config = Config::load().context("invalid settings")?;
    telemetry::init(config.log_format);

    let owner =
        postgres::connect(&config.database_url, &config.pool()).context("invalid DATABASE_URL")?;
    postgres::migrate(&owner).await.context("migrating")?;
    owner.close().await;

    let db = postgres::connect(&config.database_app_url, &config.pool())
        .map(AppPool::new)
        .context("invalid DATABASE_APP_URL")?;
    db.check().await.context("DATABASE_APP_URL")?;

    let system = postgres::connect(&config.database_system_url, &config.pool())
        .map(SystemPool::new)
        .context("invalid DATABASE_SYSTEM_URL")?;
    system.check().await.context("DATABASE_SYSTEM_URL")?;

    let redis = redis::connect(&config.redis_url, &config.redis()).context("invalid REDIS_URL")?;
    let lockout = Lockout::new(redis.clone(), config.lockout()).context("invalid LOCKOUT_*")?;
    let otps = RedisOtpStore::new(redis.clone(), config.otp()).context("invalid OTP_*")?;

    let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, config.port));
    
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("can't listen on {addr}"))?;
    tracing::info!(%addr, "listening");

    let state = AppState {
        db,
        system,
        limiter: RateLimiter::new(redis),
        lockout,
        otps,
    };
    let app = api::app(state, config.http());
    // Handlers can see the address each connection comes from.
    let app = app.into_make_service_with_connect_info::<SocketAddr>();

    axum::serve(listener, app)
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
