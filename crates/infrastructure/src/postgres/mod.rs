//! The Postgres connection pool, and the migrations for our tables and River's.

use std::time::Duration;

use riverqueue::migrate::PostgresMigrator;
use secrecy::{ExposeSecret, SecretString};
use sqlx::postgres::PgPoolOptions;
// Re-exported so `api` can name the pool without depending on sqlx.
pub use sqlx::PgPool;

#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    #[error("PaySplit migrations failed")]
    App(#[from] sqlx::migrate::MigrateError),
    #[error("River migrations failed")]
    River(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Prepare the pool. It's lazy, so the server can start, and answer
/// `/healthz` with 503, while the database is still down.
pub fn connect(url: &SecretString) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(10) // shared by web requests and background jobs
        .acquire_timeout(Duration::from_secs(3))
        .connect_lazy(url.expose_secret())
}

/// Apply pending migrations: ours (built into the binary), then River's.
pub async fn migrate(pool: &PgPool) -> Result<(), MigrateError> {
    sqlx::migrate!("../../migrations").run(pool).await?;
    PostgresMigrator::new(pool.clone())
        .migrate_up()
        .await
        .map_err(|err| MigrateError::River(Box::new(err)))?;
    Ok(())
}

/// Ask the database to answer. Used by the health check.
pub async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT 1").execute(pool).await.map(|_| ())
}
