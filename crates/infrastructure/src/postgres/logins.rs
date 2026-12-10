//! The API's two database logins. Each has its own type, so using the wrong one
//! doesn't compile.

use domain::identity::UserId;
use sqlx::{PgPool, Postgres, Transaction};

/// For a signed-in user's requests. Postgres hides everyone else's rows.
///
/// There's no way to query it without first saying who the user is.
#[derive(Debug, Clone)]
pub struct AppPool(PgPool);

/// For signing in, background jobs and admin. **Sees every user's rows**, so each
/// query must be careful about whose it touches.
#[derive(Debug, Clone)]
pub struct SystemPool(PgPool);

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error("logged in to the database as {actual}, not {expected}")]
    Wrong {
        expected: &'static str,
        actual: String,
    },
    #[error("{0} can see every row, because it skips row-level security")]
    Unprotected(&'static str),
    #[error("can't check the database login")]
    Database(#[from] sqlx::Error),
}

impl AppPool {
    /// `pool` must be logged in as `paysplit_app`; `check` makes sure.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    /// Start a transaction that sees only `user`'s rows.
    pub async fn begin(&self, user: UserId) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        let mut tx = riverqueue::database::begin_postgres(&self.0).await?;
        // `true`: forgotten when the transaction ends, so the connection's next user
        // can't inherit it.
        sqlx::query("SELECT set_config('app.user_id', $1, true)")
            .bind(user.0.to_string())
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    /// Ask the database to answer. Used by the health check.
    pub async fn ping(&self) -> Result<(), sqlx::Error> {
        sqlx::query("SELECT 1").execute(&self.0).await.map(|_| ())
    }

    pub async fn check(&self) -> Result<(), LoginError> {
        check_login(&self.0, "paysplit_app").await
    }
}

impl SystemPool {
    /// `pool` must be logged in as `paysplit_system`; `check` makes sure.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    pub(crate) fn pool(&self) -> &PgPool {
        &self.0
    }

    pub async fn check(&self) -> Result<(), LoginError> {
        check_login(&self.0, "paysplit_system").await
    }
}

/// A superuser skips row-level security without a word, so refuse to run as one.
async fn check_login(pool: &PgPool, expected: &'static str) -> Result<(), LoginError> {
    let (actual, unprotected): (String, bool) = sqlx::query_as(
        "SELECT rolname::text, rolsuper OR rolbypassrls FROM pg_roles
         WHERE rolname = current_user",
    )
    .fetch_one(pool)
    .await?;

    if actual != expected {
        return Err(LoginError::Wrong { expected, actual });
    }
    if unprotected {
        return Err(LoginError::Unprotected(expected));
    }
    Ok(())
}

/// The same database as a test's `pool`, which is a superuser, under another login.
#[cfg(test)]
pub(crate) async fn log_in(pool: &PgPool, login: &str) -> PgPool {
    let options = (*pool.connect_options()).clone();
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .connect_with(options.options([("role", login)]))
        .await
        .expect("connected")
}

#[cfg(test)]
impl SystemPool {
    pub(crate) async fn for_tests(pool: &PgPool) -> Self {
        Self::new(log_in(pool, "paysplit_system").await)
    }
}

#[cfg(test)]
mod tests {
    use sqlx::{PgConnection, postgres::PgPoolOptions};
    use uuid::Uuid;

    use super::{AppPool, LoginError, PgPool, SystemPool, UserId, log_in};

    async fn app(pool: &PgPool) -> AppPool {
        AppPool::new(log_in(pool, "paysplit_app").await)
    }

    /// A user with one session and one event.
    async fn add_user(pool: &PgPool, email: &str) -> UserId {
        let id: Uuid = sqlx::query_scalar(
            "WITH new AS (
                INSERT INTO users (email, first_name, last_name)
                VALUES ($1, 'Ada', 'Obi') RETURNING id
             ), session AS (
                INSERT INTO sessions (user_id, expires_at, absolute_expires_at)
                SELECT id, now(), now() FROM new
             ), event AS (
                INSERT INTO auth_events (event_type, outcome, actor_type, subject_user_id)
                SELECT 'login_success', 'success', 'system', id FROM new
             )
             INSERT INTO user_credentials (user_id, password_hash)
             SELECT id, '$argon2id$example' FROM new RETURNING user_id",
        )
        .bind(email)
        .fetch_one(pool)
        .await
        .expect("added");
        UserId(id)
    }

    /// Who owns each row that `db` can see in `table`.
    async fn owners(db: &mut PgConnection, table: &str, column: &str) -> Vec<Uuid> {
        let select = sqlx::AssertSqlSafe(format!("SELECT {column} FROM {table}"));
        let rows = sqlx::query_scalar(select).fetch_all(db).await;
        rows.expect("allowed")
    }

    const TABLES: [(&str, &str); 3] = [
        ("users", "id"),
        ("sessions", "user_id"),
        ("auth_events", "subject_user_id"),
    ];

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_user_sees_only_their_own_rows(pool: PgPool) {
        let ada = add_user(&pool, "ada@x.com").await;
        let obi = add_user(&pool, "obi@x.com").await;
        let app = app(&pool).await;

        for user in [ada, obi] {
            let mut tx = app.begin(user).await.expect("begun");
            for (table, column) in TABLES {
                assert_eq!(owners(&mut tx, table, column).await, [user.0], "{table}");
            }
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn forgetting_the_user_shows_nothing(pool: PgPool) {
        let ada = add_user(&pool, "ada@x.com").await;
        // One connection, so it has just been used for Ada.
        let options = (*pool.connect_options()).clone();
        let one = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.options([("role", "paysplit_app")]))
            .await
            .expect("connected");
        let tx = AppPool::new(one.clone()).begin(ada).await.expect("begun");
        tx.commit().await.expect("committed");

        let mut db = one.acquire().await.expect("connection");
        for (table, column) in TABLES {
            assert_eq!(
                owners(&mut db, table, column).await,
                [] as [Uuid; 0],
                "{table}"
            );
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_user_can_change_their_own_profile_and_nothing_else(pool: PgPool) {
        let ada = add_user(&pool, "ada@x.com").await;
        add_user(&pool, "obi@x.com").await;
        let app = app(&pool).await;

        let mut tx = app.begin(ada).await.expect("begun");
        let renamed = sqlx::query("UPDATE users SET first_name = 'New'")
            .execute(&mut *tx)
            .await
            .expect("allowed");
        assert_eq!(
            renamed.rows_affected(),
            1,
            "only Ada, though it said everyone"
        );
        tx.commit().await.expect("committed");

        for forbidden in [
            "UPDATE users SET role = 'admin'",
            "UPDATE users SET status = 'suspended'",
            "UPDATE users SET email = 'new@x.com'",
            "UPDATE users SET id = gen_random_uuid()",
            "DELETE FROM users",
            "UPDATE sessions SET expires_at = now()",
            "INSERT INTO auth_events (event_type, outcome, actor_type)
             VALUES ('logout', 'success', 'system')",
            "SELECT password_hash FROM user_credentials",
            "ALTER TABLE users DISABLE ROW LEVEL SECURITY",
        ] {
            let mut tx = app.begin(ada).await.expect("begun");
            let result = sqlx::query(forbidden).execute(&mut *tx).await;
            assert!(result.is_err(), "{forbidden}");
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn the_system_sees_everyone_but_deletes_nothing(pool: PgPool) {
        add_user(&pool, "ada@x.com").await;
        add_user(&pool, "obi@x.com").await;
        let system = SystemPool::for_tests(&pool).await;

        let mut db = system.pool().acquire().await.expect("connection");
        for (table, column) in [&TABLES[..], &[("user_credentials", "user_id")]].concat() {
            assert_eq!(owners(&mut db, table, column).await.len(), 2, "{table}");
            let delete = sqlx::AssertSqlSafe(format!("DELETE FROM {table}"));
            assert!(
                sqlx::query(delete).execute(&mut *db).await.is_err(),
                "{table}"
            );
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn every_table_has_row_level_security(pool: PgPool) {
        let unprotected: Vec<String> = sqlx::query_scalar(
            "SELECT relname::text FROM pg_class
             WHERE relnamespace = 'public'::regnamespace AND relkind IN ('r', 'p')
               AND NOT relrowsecurity AND relname <> '_sqlx_migrations'",
        )
        .fetch_all(&pool)
        .await
        .expect("tables");

        assert_eq!(unprotected, Vec::<String>::new());
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn the_wrong_login_is_refused(pool: PgPool) {
        let superuser = AppPool::new(pool.clone());
        assert!(matches!(
            superuser.check().await,
            Err(LoginError::Wrong { .. })
        ));
        let swapped = AppPool::new(log_in(&pool, "paysplit_system").await);
        assert!(matches!(
            swapped.check().await,
            Err(LoginError::Wrong { .. })
        ));

        assert!(app(&pool).await.check().await.is_ok());
        assert!(SystemPool::for_tests(&pool).await.check().await.is_ok());
    }

    /// With real passwords, as in development, instead of a superuser's `SET ROLE`.
    #[sqlx::test(migrations = "../../migrations")]
    async fn the_local_logins_work_and_cannot_switch(pool: PgPool) {
        let logins = include_str!("../../../../docker/local_logins.sql");
        sqlx::raw_sql(logins).execute(&pool).await.expect("made");

        let options = (*pool.connect_options()).clone();
        let real = PgPoolOptions::new()
            .connect_with(options.username("paysplit_app").password("paysplit"))
            .await
            .expect("logged in");

        for other in ["paysplit_system", "paysplit"] {
            let switch = sqlx::AssertSqlSafe(format!("SET ROLE {other}"));
            assert!(sqlx::query(switch).execute(&real).await.is_err(), "{other}");
        }
        let app = AppPool::new(real);
        assert!(app.check().await.is_ok());
    }
}
