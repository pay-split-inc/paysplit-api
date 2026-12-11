//! Connecting to Postgres, and the migrations for our tables and River's.

mod logins;

use std::time::Duration;

use application::Unavailable;
use domain::identity::UserId;
use riverqueue::migrate::PostgresMigrator;
use secrecy::{ExposeSecret, SecretString};
use sqlx::{Executor, PgConnection, postgres::PgPoolOptions};
// Re-exported so `api` can name the pool without depending on sqlx.
pub use sqlx::PgPool;

#[cfg(test)]
pub(crate) use logins::log_in;
pub use logins::{AppPool, LoginError, SystemPool};

#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    #[error("PaySplit migrations failed")]
    App(#[from] sqlx::migrate::MigrateError),
    #[error("River migrations failed")]
    River(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("can't let the system login use River's tables")]
    RiverAccess(#[source] sqlx::Error),
}

#[derive(Debug, Clone)]
pub struct PoolSettings {
    /// For each of the two logins.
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

/// Make this user's other requests that call this wait until our transaction ends, so
/// that two can't both act on what they saw before the other changed it.
pub(crate) async fn one_at_a_time(db: &mut PgConnection, user: UserId) -> Result<(), Unavailable> {
    sqlx::query("SELECT FROM users WHERE id = $1 FOR NO KEY UPDATE")
        .bind(user.0)
        .execute(db)
        .await
        .map(|_| ())
        .map_err(Unavailable::new)
}

/// Apply pending migrations: ours (built into the binary), then River's. `pool` must be
/// logged in as the database's owner.
pub async fn migrate(pool: &PgPool) -> Result<(), MigrateError> {
    sqlx::migrate!("../../migrations").run(pool).await?;
    PostgresMigrator::new(pool.clone())
        .migrate_up()
        .await
        .map_err(|err| MigrateError::River(Box::new(err)))?;
    pool.execute(include_str!("river_access.sql"))
        .await
        .map_err(MigrateError::RiverAccess)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::PgPool;

    const ADD_USER: &str = "INSERT INTO users (email, first_name, last_name)
                            VALUES ($1, 'Ada', 'Obi') RETURNING id::text";

    const ADD_EVENT: &str = "INSERT INTO auth_events (event_type, outcome, actor_type)
                             VALUES ($1, 'failure', $2)";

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
    async fn only_a_verified_email_makes_a_user_active(pool: PgPool) {
        let add = sqlx::query(ADD_USER).bind("ada@x.com");
        add.execute(&pool).await.expect("added");
        let status: String = sqlx::query_scalar("SELECT status FROM users")
            .fetch_one(&pool)
            .await
            .expect("one user");
        assert_eq!(status, "pending");

        for (change, allowed) in [
            ("status = 'active'", false),
            ("email_verified_at = now()", false), // still pending
            ("status = 'suspended'", true),
            ("status = 'pending'", true),
            ("status = 'active', email_verified_at = now()", true),
            ("email_verified_at = NULL", false), // still active
            ("status = 'suspended'", true),
            ("status = 'pending'", false), // already verified
        ] {
            let change_user = sqlx::AssertSqlSafe(format!("UPDATE users SET {change}"));
            let changed = sqlx::query(change_user).execute(&pool).await;
            assert_eq!(changed.is_ok(), allowed, "{change}");
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn only_hashed_passwords_can_be_saved(pool: PgPool) {
        let user: String = sqlx::query_scalar(ADD_USER)
            .bind("ada@x.com")
            .fetch_one(&pool)
            .await
            .expect("added");
        let save = "INSERT INTO user_credentials (user_id, password_hash) VALUES ($1::uuid, $2)";

        let plain = sqlx::query(save).bind(&user).bind("hunter2");
        assert!(plain.execute(&pool).await.is_err());
        let hashed = sqlx::query(save).bind(&user).bind("$argon2id$v=19$example");
        assert!(hashed.execute(&pool).await.is_ok());
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn auth_events_refuse_what_makes_no_sense(pool: PgPool) {
        for (event, actor, rule) in [
            ("made_up", "anonymous", "auth_events_event_type_check"),
            ("logout", "stranger", "auth_events_actor_type_check"),
            ("logout", "user", "auth_events_actor_is_named"), // but which user?
        ] {
            let query = sqlx::query(ADD_EVENT).bind(event).bind(actor);
            let error = query.execute(&pool).await.expect_err(rule);
            let broken = error.as_database_error().and_then(|e| e.constraint());
            assert_eq!(broken, Some(rule));
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn auth_events_cannot_be_changed(pool: PgPool) {
        sqlx::query(ADD_EVENT)
            .bind("login_failure")
            .bind("anonymous")
            .execute(&pool)
            .await
            .expect("added");

        for change in [
            "UPDATE auth_events SET outcome = 'success'",
            "DELETE FROM auth_events",
            "TRUNCATE auth_events",
        ] {
            let error = sqlx::query(change).execute(&pool).await.expect_err(change);
            assert!(error.to_string().contains("append-only"), "{error}");
        }
    }
}
