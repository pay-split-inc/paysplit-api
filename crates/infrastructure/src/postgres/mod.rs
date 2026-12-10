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

#[derive(Debug, Clone)]
pub struct PoolSettings {
    /// Shared by web requests and background jobs.
    pub max_connections: u32,
    /// How long to wait for a free connection.
    pub acquire_timeout: Duration,
}

/// Prepare the pool. It's lazy, so the server can start, and answer
/// `/healthz` with 503, while the database is still down.
pub fn connect(url: &SecretString, settings: &PoolSettings) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(settings.max_connections)
        .acquire_timeout(settings.acquire_timeout)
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

#[cfg(test)]
mod tests {
    use super::PgPool;

    const ADD_USER: &str = "INSERT INTO users (email, password_hash, first_name, last_name)
                            VALUES ($1, 'hash', 'Ada', 'Obi')";

    #[sqlx::test(migrations = "../../migrations")]
    async fn an_email_belongs_to_one_account_whatever_its_case(pool: PgPool) {
        let first = sqlx::query(ADD_USER).bind("ada@x.com");
        first.execute(&pool).await.expect("added");

        let second = sqlx::query(ADD_USER).bind("ADA@x.com");
        let error = second.execute(&pool).await.expect_err("refused");
        assert!(
            error
                .as_database_error()
                .expect("from Postgres")
                .is_unique_violation()
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn auth_events_cannot_be_changed(pool: PgPool) {
        sqlx::query("INSERT INTO auth_events (event) VALUES ('login_failed')")
            .execute(&pool)
            .await
            .expect("added");

        for change in [
            "UPDATE auth_events SET event = 'login'",
            "DELETE FROM auth_events",
            "TRUNCATE auth_events",
        ] {
            let error = sqlx::query(change).execute(&pool).await.expect_err(change);
            assert!(error.to_string().contains("append-only"), "{error}");
        }
    }
}
