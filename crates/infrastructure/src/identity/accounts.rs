use application::{
    Unavailable,
    identity::{
        Caller,
        credentials::{Credentials, Registered},
        password_reset::PasswordResets,
        sign_up::{Accounts, NewAccount, PasswordHash},
        verify_email::Verifications,
    },
};
use domain::identity::{Email, UserId, UserStatus};
use secrecy::ExposeSecret;
use uuid::Uuid;

use super::events::{Actor, Event};
use crate::{
    jobs::{
        Client,
        email::{SendAccountExists, SendPasswordResetCode, SendVerificationCode},
    },
    postgres::SystemPool,
};

#[derive(Clone)]
pub struct PostgresAccounts {
    pool: SystemPool,
    jobs: Client,
}

impl PostgresAccounts {
    #[must_use]
    pub fn new(pool: SystemPool, jobs: Client) -> Self {
        Self { pool, jobs }
    }
}

impl std::fmt::Debug for PostgresAccounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PostgresAccounts")
    }
}

impl Accounts for PostgresAccounts {
    async fn register(
        &self,
        account: &NewAccount,
        password: &PasswordHash,
        caller: &Caller,
    ) -> Result<(), Unavailable> {
        let mut tx = riverqueue::database::begin_postgres(self.pool.pool())
            .await
            .map_err(Unavailable::new)?;

        // One statement, so two sign-ups at the same moment can't both add the account.
        // It returns no id when the address already has an active or suspended account.
        let id: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO users (email, first_name, last_name) VALUES ($1, $2, $3)
             ON CONFLICT (email) DO UPDATE
                SET first_name = excluded.first_name,
                    last_name = excluded.last_name,
                    updated_at = now()
                WHERE users.status = 'pending'
             RETURNING id",
        )
        .bind(account.email.as_str())
        .bind(account.first_name.as_str())
        .bind(account.last_name.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        if let Some(id) = id {
            sqlx::query(
                "INSERT INTO user_credentials (user_id, password_hash) VALUES ($1, $2)
                 ON CONFLICT (user_id) DO UPDATE
                    SET password_hash = excluded.password_hash, changed_at = now()",
            )
            .bind(id)
            .bind(password.0.expose_secret())
            .execute(&mut *tx)
            .await
            .map_err(Unavailable::new)?;

            let event = Event {
                subject: Some(UserId(id)),
                email: Some(&account.email),
                caller: Some(caller),
                ..Event::success("registration_started", Actor::Anonymous)
            };
            event.record(&mut tx).await.map_err(Unavailable::new)?;

            self.jobs
                .insert(SendVerificationCode { user_id: id })
                .tx(&mut tx)
                .await
                .map_err(Unavailable::new)?;
        } else {
            self.tell_owner(&mut tx, account).await?;
        }

        tx.commit().await.map_err(Unavailable::new)
    }
}

impl PostgresAccounts {
    /// Email the owner of an active account. A suspended one hears nothing.
    async fn tell_owner(
        &self,
        tx: &mut sqlx::Transaction<'static, sqlx::Postgres>,
        account: &NewAccount,
    ) -> Result<(), Unavailable> {
        let owner: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM users WHERE email = $1 AND status = 'active'")
                .bind(account.email.as_str())
                .fetch_optional(&mut **tx)
                .await
                .map_err(Unavailable::new)?;

        if let Some(user_id) = owner {
            self.jobs
                .insert(SendAccountExists { user_id })
                .tx(&mut *tx)
                .await
                .map_err(Unavailable::new)?;
        }
        Ok(())
    }
}

impl Credentials for PostgresAccounts {
    async fn find(&self, email: &Email) -> Result<Option<Registered>, Unavailable> {
        let row: Option<(Uuid, String, String)> = sqlx::query_as(
            "SELECT id, status, password_hash
             FROM users JOIN user_credentials ON user_id = id WHERE email = $1",
        )
        .bind(email.as_str())
        .fetch_optional(self.pool.pool())
        .await
        .map_err(Unavailable::new)?;

        row.map(|(id, status, password)| {
            Ok(Registered {
                id: UserId(id),
                status: UserStatus::parse(&status).map_err(Unavailable::new)?,
                password: PasswordHash(password.into()),
            })
        })
        .transpose()
    }
}

impl Verifications for PostgresAccounts {
    async fn activate(
        &self,
        user: UserId,
        email: &Email,
        password: &PasswordHash,
        caller: &Caller,
    ) -> Result<bool, Unavailable> {
        let mut tx = self.pool.pool().begin().await.map_err(Unavailable::new)?;

        // Wait for anyone signing up with this address right now, so that the next
        // statement sees the password they chose.
        sqlx::query("SELECT FROM users WHERE id = $1 FOR UPDATE")
            .bind(user.0)
            .execute(&mut *tx)
            .await
            .map_err(Unavailable::new)?;

        let activated = sqlx::query(
            "UPDATE users SET status = 'active', email_verified_at = now(), updated_at = now()
             FROM user_credentials
             WHERE id = $1 AND user_id = id AND status = 'pending' AND password_hash = $2",
        )
        .bind(user.0)
        .bind(password.0.expose_secret())
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        if activated.rows_affected() == 0 {
            return Ok(false);
        }

        let event = Event {
            subject: Some(user),
            email: Some(email),
            caller: Some(caller),
            ..Event::success("email_verified", Actor::Anonymous)
        };
        event.record(&mut tx).await.map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)?;
        Ok(true)
    }

    async fn resend_code(&self, email: &Email) -> Result<(), Unavailable> {
        let user: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM users WHERE email = $1 AND status = 'pending'")
                .bind(email.as_str())
                .fetch_optional(self.pool.pool())
                .await
                .map_err(Unavailable::new)?;

        if let Some(user_id) = user {
            let job = self.jobs.insert(SendVerificationCode { user_id }).await;
            job.map_err(Unavailable::new)?;
        }
        Ok(())
    }
}

impl PasswordResets for PostgresAccounts {
    async fn request(&self, email: &Email, caller: &Caller) -> Result<(), Unavailable> {
        let user: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM users WHERE email = $1 AND status = 'active'")
                .bind(email.as_str())
                .fetch_optional(self.pool.pool())
                .await
                .map_err(Unavailable::new)?;
        let Some(user_id) = user else {
            return Ok(());
        };

        // The job and its record: both or neither.
        let mut tx = riverqueue::database::begin_postgres(self.pool.pool())
            .await
            .map_err(Unavailable::new)?;
        let event = Event {
            subject: Some(UserId(user_id)),
            email: Some(email),
            caller: Some(caller),
            ..Event::success("password_reset_requested", Actor::Anonymous)
        };
        event.record(&mut tx).await.map_err(Unavailable::new)?;
        let job = self
            .jobs
            .insert(SendPasswordResetCode { user_id })
            .tx(&mut tx)
            .await;
        job.map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)
    }

    async fn active_user(&self, email: &Email) -> Result<Option<UserId>, Unavailable> {
        sqlx::query_scalar("SELECT id FROM users WHERE email = $1 AND status = 'active'")
            .bind(email.as_str())
            .fetch_optional(self.pool.pool())
            .await
            .map(|user: Option<Uuid>| user.map(UserId))
            .map_err(Unavailable::new)
    }

    async fn reset(
        &self,
        user: UserId,
        email: &Email,
        password: &PasswordHash,
        caller: &Caller,
    ) -> Result<(), Unavailable> {
        let mut tx = self.pool.pool().begin().await.map_err(Unavailable::new)?;
        sqlx::query(
            "UPDATE user_credentials SET password_hash = $2, changed_at = now()
             WHERE user_id = $1",
        )
        .bind(user.0)
        .bind(password.0.expose_secret())
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        // Anyone signed in with the old password, perhaps the person it was stolen by, is
        // signed out. An ended session stops its tokens working.
        sqlx::query(
            "UPDATE sessions SET revoked_at = now(), revoked_reason = 'password_reset'
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user.0)
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        let event = Event {
            subject: Some(user),
            email: Some(email),
            caller: Some(caller),
            ..Event::success("password_reset_completed", Actor::Anonymous)
        };
        event.record(&mut tx).await.map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)
    }
}

#[cfg(test)]
mod tests {
    use application::identity::{
        Caller,
        credentials::Credentials,
        sign_up::{Accounts, NewAccount, PasswordHash, sign_up},
        verify_email::Verifications,
    };
    use domain::identity::{Email, PasswordPolicy, PersonName};
    use sqlx::Row;
    use uuid::Uuid;

    use super::PostgresAccounts;
    use crate::{
        identity::{Argon2Hasher, passwords::FOR_TESTS},
        jobs::Client,
        postgres::{self, PgPool, SystemPool},
    };

    async fn accounts(pool: &PgPool) -> PostgresAccounts {
        postgres::migrate(pool).await.expect("migrations");
        let system = SystemPool::for_tests(pool).await;
        let jobs = Client::builder(system.pool().clone()).build();
        PostgresAccounts::new(system, jobs.expect("valid client"))
    }

    fn ada(first_name: &str) -> NewAccount {
        NewAccount {
            email: Email::parse("ada@x.com").expect("valid"),
            first_name: PersonName::parse(first_name).expect("valid"),
            last_name: PersonName::parse("Obi").expect("valid"),
        }
    }

    fn hash(name: &str) -> PasswordHash {
        PasswordHash(format!("$argon2id${name}").into())
    }

    fn caller() -> Caller {
        Caller {
            ip: Some([127, 0, 0, 1].into()),
            user_agent: Some("x".repeat(600)),
            request_id: Uuid::new_v4(),
        }
    }

    /// (first name, password hash) of every user.
    async fn users(pool: &PgPool) -> Vec<(String, String)> {
        sqlx::query_as(
            "SELECT first_name, password_hash FROM users JOIN user_credentials ON id = user_id",
        )
        .fetch_all(pool)
        .await
        .expect("users")
    }

    async fn jobs(pool: &PgPool) -> Vec<String> {
        sqlx::query_scalar("SELECT kind FROM river_job ORDER BY id")
            .fetch_all(pool)
            .await
            .expect("jobs")
    }

    #[sqlx::test(migrations = false)]
    async fn signing_up_saves_everything_at_once(pool: PgPool) {
        let accounts = accounts(&pool).await;
        let hasher = Argon2Hasher::new(&FOR_TESTS).expect("valid");
        let account = ada("Ada");
        let policy = PasswordPolicy { min_characters: 12 };
        let password = policy.accept("plum-tiger-90".into(), &account.email);

        sign_up(
            &accounts,
            &hasher,
            &account,
            &password.expect("good"),
            &caller(),
        )
        .await
        .expect("signed up");

        let users = users(&pool).await;
        assert_eq!(users[0].0, "Ada");
        assert!(users[0].1.starts_with("$argon2id$"));
        assert_eq!(jobs(&pool).await, ["send_verification_code"]);

        let event = sqlx::query("SELECT event_type, identifier_masked FROM auth_events")
            .fetch_one(&pool)
            .await
            .expect("one event");
        assert_eq!(event.get::<String, _>(0), "registration_started");
        assert_eq!(event.get::<String, _>(1), "a***@x.com");

        let args: String = sqlx::query_scalar("SELECT args::text FROM river_job")
            .fetch_one(&pool)
            .await
            .expect("one job");
        assert!(args.contains("user_id") && !args.contains('@'), "{args}");
    }

    #[sqlx::test(migrations = false)]
    async fn signing_up_again_before_verifying_keeps_the_newest_details(pool: PgPool) {
        let accounts = accounts(&pool).await;
        for name in ["Old", "New"] {
            let registered = accounts.register(&ada(name), &hash(name), &caller()).await;
            registered.expect("registered");
        }

        let newest = ("New".to_owned(), "$argon2id$New".to_owned());
        assert_eq!(users(&pool).await, [newest]);
        assert_eq!(jobs(&pool).await.len(), 2);
    }

    #[sqlx::test(migrations = false)]
    async fn an_active_or_suspended_account_cannot_be_taken_over(pool: PgPool) {
        let accounts = accounts(&pool).await;
        let owner = accounts
            .register(&ada("Owner"), &hash("Owner"), &caller())
            .await;
        owner.expect("registered");

        for (state, expected_job) in [
            (
                "status = 'active', email_verified_at = now()",
                Some("send_account_exists"),
            ),
            ("status = 'suspended', email_verified_at = NULL", None),
        ] {
            let change = sqlx::AssertSqlSafe(format!("UPDATE users SET {state}"));
            sqlx::query(change).execute(&pool).await.expect("changed");
            let clear = sqlx::query("DELETE FROM river_job").execute(&pool).await;
            clear.expect("cleared");

            let thief = accounts
                .register(&ada("Thief"), &hash("Thief"), &caller())
                .await;
            thief.expect("looks the same as success");

            assert_eq!(users(&pool).await[0].0, "Owner");
            assert_eq!(users(&pool).await[0].1, "$argon2id$Owner");
            assert_eq!(jobs(&pool).await, Vec::from_iter(expected_job));
        }
    }

    #[sqlx::test(migrations = false)]
    async fn signing_up_twice_at_the_same_moment_makes_one_account(pool: PgPool) {
        let accounts = accounts(&pool).await;
        let (account, hash, caller) = (ada("Ada"), hash("Ada"), caller());

        let (first, second) = tokio::join!(
            accounts.register(&account, &hash, &caller),
            accounts.register(&account, &hash, &caller),
        );

        first.expect("registered");
        second.expect("registered");
        assert_eq!(users(&pool).await.len(), 1);
    }

    #[sqlx::test(migrations = false)]
    async fn a_password_replaced_at_the_last_moment_does_not_get_activated(pool: PgPool) {
        let accounts = accounts(&pool).await;
        let (owner, stranger) = (ada("Owner"), ada("Stranger"));
        let registered = accounts.register(&owner, &hash("Owner"), &caller()).await;
        registered.expect("registered");
        let checked = accounts.find(&owner.email).await.expect("looked");
        let checked = checked.expect("found");

        // The stranger's sign-up is under way, but not finished.
        let mut tx = pool.begin().await.expect("tx");
        for change in [
            "UPDATE users SET first_name = 'Stranger'",
            "UPDATE user_credentials SET password_hash = '$argon2id$Stranger'",
        ] {
            sqlx::query(change)
                .execute(&mut *tx)
                .await
                .expect("changed");
        }
        let caller = caller();
        let activate = accounts.activate(checked.id, &stranger.email, &checked.password, &caller);
        let finish = async {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            tx.commit().await
        };
        let (activated, finished) = tokio::join!(activate, finish);

        finished.expect("finished");
        assert!(!activated.expect("answered"));
        let status: String = sqlx::query_scalar("SELECT status FROM users")
            .fetch_one(&pool)
            .await
            .expect("one user");
        assert_eq!(status, "pending");
    }

    #[sqlx::test(migrations = false)]
    async fn nothing_is_saved_if_any_part_fails(pool: PgPool) {
        let accounts = accounts(&pool).await;
        let drop = sqlx::query("DROP TABLE river_job CASCADE")
            .execute(&pool)
            .await;
        drop.expect("dropped");

        let registered = accounts
            .register(&ada("Ada"), &hash("Ada"), &caller())
            .await;

        assert!(registered.is_err());
        assert_eq!(users(&pool).await, []);
    }
}
