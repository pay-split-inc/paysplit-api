//! Emails waiting to be sent. Jobs are saved in Postgres, so they never hold a code.

use std::{sync::Arc, time::Duration};

use application::{
    Unavailable,
    identity::{emails, otp::OtpStore},
    notifications::Mailer,
};
use domain::identity::UserId;
use riverqueue::{Error, Job, JobArgs, WorkContext, WorkOutcome, Workers};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::identity::PostgresContacts;

/// Make a code and email it to a new user. Six attempts take about a quarter of an
/// hour; nobody waits for a code longer than that.
#[derive(Clone, Debug, Deserialize, JobArgs, Serialize)]
#[river(kind = "send_verification_code", max_attempts = 6)]
pub struct SendVerificationCode {
    pub user_id: Uuid,
}

/// Tell a user that someone tried to sign up with their address.
#[derive(Clone, Debug, Deserialize, JobArgs, Serialize)]
#[river(kind = "send_account_exists", max_attempts = 6)]
pub struct SendAccountExists {
    pub user_id: Uuid,
}

/// Make a code for choosing a new password, and email it. Six attempts take about a
/// quarter of an hour.
#[derive(Clone, Debug, Deserialize, JobArgs, Serialize)]
#[river(kind = "send_password_reset_code", max_attempts = 6)]
pub struct SendPasswordResetCode {
    pub user_id: Uuid,
}

/// What sending an email takes.
#[derive(Debug)]
pub struct Emailer<Otp, Mailer> {
    pub contacts: PostgresContacts,
    pub otps: Otp,
    pub mailer: Mailer,
    /// How long a code works for.
    pub code_lifetime: Duration,
}

/// Teach `workers` to send our emails.
pub fn add_workers<O, M>(workers: &mut Workers, emailer: Emailer<O, M>) -> Result<(), Error>
where
    O: OtpStore + 'static,
    M: Mailer + 'static,
{
    let emailer = Arc::new(emailer);

    let shared = Arc::clone(&emailer);
    workers.add_fn(move |_: WorkContext, job: Job<SendVerificationCode>| {
        let emailer = Arc::clone(&shared);
        async move {
            let sent = emails::send_verification_code(
                &emailer.contacts,
                &emailer.otps,
                &emailer.mailer,
                UserId(job.args.user_id),
                emailer.code_lifetime,
            );
            finish("send_verification_code", sent.await)
        }
    })?;

    let shared = Arc::clone(&emailer);
    workers.add_fn(move |_: WorkContext, job: Job<SendPasswordResetCode>| {
        let emailer = Arc::clone(&shared);
        async move {
            let sent = emails::send_password_reset_code(
                &emailer.contacts,
                &emailer.otps,
                &emailer.mailer,
                UserId(job.args.user_id),
                emailer.code_lifetime,
            );
            finish("send_password_reset_code", sent.await)
        }
    })?;

    workers.add_fn(move |_: WorkContext, job: Job<SendAccountExists>| {
        let emailer = Arc::clone(&emailer);
        async move {
            let user = UserId(job.args.user_id);
            let sent = emails::send_account_exists(&emailer.contacts, &emailer.mailer, user);
            finish("send_account_exists", sent.await)
        }
    })?;
    Ok(())
}

/// A job that fails is tried again later.
fn finish(kind: &str, result: Result<(), Unavailable>) -> Result<WorkOutcome, Unavailable> {
    if let Err(err) = &result {
        tracing::warn!(kind, error = ?err, "can't send an email");
    }
    result.map(|()| WorkOutcome::Complete)
}

#[cfg(test)]
mod tests {
    use application::identity::otp::{
        OtpPurpose::{ResetPassword, VerifyEmail},
        OtpStore,
    };
    use secrecy::SecretString;
    use serde_json::Value;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

    use super::{
        Duration, Emailer, JobArgs, PostgresContacts, SendAccountExists, SendPasswordResetCode,
        SendVerificationCode, UserId, Uuid, Workers, add_workers,
    };
    use crate::{
        email::{Brevo, BrevoSettings},
        jobs::{JobSettings, client},
        otp::{OtpSettings, RedisOtpStore},
        postgres::{self, PgPool, SystemPool},
        redis::connect_for_tests,
    };

    const PENDING: &str = "'pending', NULL";
    const ACTIVE: &str = "'active', now()";
    const SUSPENDED: &str = "'suspended', now()";

    fn otps() -> RedisOtpStore {
        let settings = OtpSettings {
            secret: SecretString::from("a test secret of thirty-two chars!!"),
            lifetime: Duration::from_mins(10),
            max_tries: 5,
        };
        RedisOtpStore::new(connect_for_tests(), settings).expect("valid settings")
    }

    async fn add_user(pool: &PgPool, state: &str) -> Uuid {
        postgres::migrate(pool).await.expect("migrations");
        let add = sqlx::AssertSqlSafe(format!(
            "INSERT INTO users (email, first_name, last_name, status, email_verified_at)
             VALUES ('ada@x.com', 'Ada', 'Obi', {state}) RETURNING id"
        ));
        let id = sqlx::query_scalar(add).fetch_one(pool).await;
        id.expect("added")
    }

    async fn brevo(status: u16) -> MockServer {
        let brevo = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(status))
            .mount(&brevo)
            .await;
        brevo
    }

    /// Run one job. Returns how it ended, and the emails Brevo was asked to send.
    async fn run<J: JobArgs>(pool: &PgPool, brevo: &MockServer, job: J) -> (String, Vec<Value>) {
        let system = SystemPool::for_tests(pool).await;
        let emailer = Emailer {
            contacts: PostgresContacts(system.clone()),
            otps: otps(),
            mailer: Brevo::new(BrevoSettings::for_tests(&brevo.uri())).expect("valid"),
            code_lifetime: Duration::from_mins(10),
        };
        let mut workers = Workers::new();
        add_workers(&mut workers, emailer).expect("added");
        let settings = JobSettings {
            max_workers: 1,
            stop_timeout: Duration::from_secs(10),
        };
        let client = client(&system, workers, &settings).expect("valid client");
        client.insert(job).await.expect("inserted");
        let mut running = client.start().expect("started");

        let mut state = String::new();
        for _ in 0..100 {
            state = sqlx::query_scalar(
                "SELECT CASE WHEN attempt = 0 THEN 'waiting' ELSE state::text END FROM river_job",
            )
            .fetch_one(pool)
            .await
            .expect("one job");
            if !matches!(&*state, "waiting" | "running") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        running.stop().await.expect("stopped");

        let sent = brevo.received_requests().await.expect("recorded");
        let emails = sent.iter().map(|email| email.body_json().expect("JSON"));
        (state, emails.collect())
    }

    #[sqlx::test(migrations = false)]
    async fn a_new_user_is_emailed_a_code_that_works(pool: PgPool) {
        let user_id = add_user(&pool, PENDING).await;
        let job = SendVerificationCode { user_id };

        let (state, emails) = run(&pool, &brevo(201).await, job).await;

        assert_eq!(state, "completed");
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0]["to"][0]["email"], "ada@x.com");
        let html = emails[0]["htmlContent"].as_str().expect("text");
        assert!(html.contains("10 minutes"), "{html}");
        let (_, rest) = html.split_once("<strong>").expect("a code");
        let right = otps()
            .verify(VerifyEmail, UserId(user_id), &rest[..6])
            .await;
        assert!(right.expect("checked"), "{html}");

        let event: (String, String) =
            sqlx::query_as("SELECT event_type, identifier_masked FROM auth_events")
                .fetch_one(&pool)
                .await
                .expect("one event");
        assert_eq!(event, ("verification_sent".into(), "a***@x.com".into()));
    }

    #[sqlx::test(migrations = false)]
    async fn the_owner_of_an_account_is_told_someone_tried_to_sign_up(pool: PgPool) {
        let user_id = add_user(&pool, ACTIVE).await;
        let job = SendAccountExists { user_id };

        let (state, emails) = run(&pool, &brevo(201).await, job).await;

        assert_eq!(state, "completed");
        assert_eq!(emails[0]["subject"], "You already have a PaySplit account");
    }

    #[sqlx::test(migrations = false)]
    async fn an_active_user_is_emailed_a_code_for_a_new_password(pool: PgPool) {
        let user_id = add_user(&pool, ACTIVE).await;
        let (state, emails) =
            run(&pool, &brevo(201).await, SendPasswordResetCode { user_id }).await;

        assert_eq!(state, "completed");
        assert_eq!(emails[0]["subject"], "Reset your PaySplit password");
        let html = emails[0]["htmlContent"].as_str().expect("text");
        let (_, rest) = html.split_once("<strong>").expect("a code");
        // A code for a new password can't verify an email, and the other way round.
        let user = UserId(user_id);
        assert!(
            !otps()
                .verify(VerifyEmail, user, &rest[..6])
                .await
                .expect("checked")
        );
        let right = otps().verify(ResetPassword, user, &rest[..6]).await;
        assert!(right.expect("checked"), "{html}");

        // Nobody waiting to verify their email gets one.
        let pending: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, first_name, last_name, status)
             VALUES ('obi@x.com', 'Obi', 'Ada', 'pending') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("added");
        sqlx::query("DELETE FROM river_job")
            .execute(&pool)
            .await
            .expect("cleared");
        let brevo = brevo(201).await;
        let sent = run(&pool, &brevo, SendPasswordResetCode { user_id: pending }).await;
        assert_eq!(sent, ("completed".to_owned(), vec![]));
    }

    #[sqlx::test(migrations = false)]
    async fn an_email_that_is_no_longer_wanted_is_not_sent(pool: PgPool) {
        let user_id = add_user(&pool, SUSPENDED).await;
        let brevo = brevo(201).await;

        let code = run(&pool, &brevo, SendVerificationCode { user_id }).await;
        assert_eq!(code, ("completed".to_owned(), vec![]));

        let clear = sqlx::query("DELETE FROM river_job").execute(&pool).await;
        clear.expect("cleared");
        let exists = run(&pool, &brevo, SendAccountExists { user_id }).await;
        assert_eq!(exists, ("completed".to_owned(), vec![]));
    }

    #[sqlx::test(migrations = false)]
    async fn a_failed_email_is_tried_again_and_its_error_has_no_secrets(pool: PgPool) {
        let user_id = add_user(&pool, PENDING).await;
        let job = SendVerificationCode { user_id };

        let (state, emails) = run(&pool, &brevo(500).await, job).await;

        // River goes straight back to "available" when the next try is due soon.
        assert!(matches!(&*state, "retryable" | "available"), "{state}");
        let html = emails[0]["htmlContent"].as_str().expect("text");
        let (_, rest) = html.split_once("<strong>").expect("a code");
        let errors: String = sqlx::query_scalar("SELECT errors::text FROM river_job")
            .fetch_one(&pool)
            .await
            .expect("errors");
        assert!(errors.contains("Brevo refused"), "{errors}");
        assert!(!errors.contains(&rest[..6]) && !errors.contains("ada"));
    }
}
