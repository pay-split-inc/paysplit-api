//! Confirming payments into salary accounts with the provider.

use std::{sync::Arc, time::Duration};

use application::salary::{Confirmation, PaymentProvider, confirm_payment};
use domain::salary::PaymentId;
use riverqueue::{Error, Job, JobArgs, WorkContext, WorkOutcome, Workers};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::salary::PostgresSalary;

/// Ask the provider whether a payment has arrived, until it has or it expires. Waiting
/// doesn't use up attempts; only errors, such as the provider being down, do.
#[derive(Clone, Debug, Deserialize, JobArgs, Serialize)]
#[river(kind = "confirm_salary_payment", max_attempts = 10)]
pub struct ConfirmSalaryPayment {
    pub payment_id: Uuid,
}

#[derive(Debug)]
pub struct PaymentChecker<Provider> {
    pub store: PostgresSalary,
    pub provider: Provider,
    /// How long to wait between checks.
    pub every: Duration,
}

/// Teach `workers` to confirm payments.
pub fn add_workers<P>(workers: &mut Workers, checker: PaymentChecker<P>) -> Result<(), Error>
where
    P: PaymentProvider + 'static,
{
    let checker = Arc::new(checker);
    workers.add_fn(move |_: WorkContext, job: Job<ConfirmSalaryPayment>| {
        let checker = Arc::clone(&checker);
        async move {
            let payment = PaymentId(job.args.payment_id);
            let now = OffsetDateTime::now_utc();
            let confirmed = confirm_payment(&checker.store, &checker.provider, payment, now).await;
            match confirmed {
                Ok(Confirmation::Done) => Ok(WorkOutcome::Complete),
                Ok(Confirmation::NotYet) => Ok(WorkOutcome::Snooze(checker.every)),
                Err(err) => {
                    tracing::warn!(error = ?err, "can't confirm a salary payment");
                    Err(err)
                }
            }
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use application::salary::{CollectionAccount, SalaryAccounts};
    use domain::{
        identity::UserId,
        salary::PaymentStatus,
        shared::{amount::Amount, money::Money},
    };
    use serde_json::json;
    use sqlx::PgPool;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    use super::{Duration, PaymentChecker, Uuid, Workers, add_workers};
    use crate::{
        flutterwave::{Flutterwave, FlutterwaveSettings},
        jobs::{JobSettings, client, insert_only},
        postgres::{self, AppPool, SystemPool, log_in},
        redis::connect_for_tests,
        salary::PostgresSalary,
    };

    async fn store(pool: &PgPool, wait: Duration) -> PostgresSalary {
        let system = SystemPool::for_tests(pool).await;
        let app = AppPool::new(log_in(pool, "paysplit_app").await);
        PostgresSalary::new(
            app,
            system.clone(),
            insert_only(&system).expect("valid"),
            wait,
        )
    }

    /// A user with a salary account and one pending payment of ₦2,500.
    async fn pending(pool: &PgPool, wait: Duration) -> (PostgresSalary, UserId) {
        postgres::migrate(pool).await.expect("migrations");
        let id = sqlx::query_scalar(
            "INSERT INTO users (email, first_name, last_name)
             VALUES ($1, 'Ada', 'Obi') RETURNING id",
        )
        .bind(format!("{}@x.com", Uuid::new_v4()))
        .fetch_one(pool)
        .await;
        let user = UserId(id.expect("added"));
        let store = store(pool, wait).await;
        let account = CollectionAccount {
            account_number: "0067100155".to_owned(),
            bank_name: "Mock Bank".to_owned(),
        };
        store
            .save(user, &account, "account-1")
            .await
            .expect("saved");
        let amount = Amount::from_kobo(250_000).expect("valid");
        store.start_payment(user, amount).await.expect("started");
        (store, user)
    }

    /// Run the waiting job against a pretend Flutterwave until it stops running.
    async fn run(pool: &PgPool, store: PostgresSalary, flutterwave: &MockServer) -> String {
        let settings = FlutterwaveSettings {
            url: flutterwave.uri(),
            secret_key: "test-key".into(),
            timeout: Duration::from_millis(500),
            banks_lifetime: Duration::from_mins(1),
            transfer_reference_suffix: String::new(),
        };
        let checker = PaymentChecker {
            store,
            provider: Flutterwave::new(&settings, connect_for_tests()).expect("valid"),
            every: Duration::from_mins(1),
        };
        let mut workers = Workers::new();
        add_workers(&mut workers, checker).expect("added");
        let settings = JobSettings {
            max_workers: 1,
            stop_timeout: Duration::from_secs(10),
        };
        let system = SystemPool::for_tests(pool).await;
        let client = client(&system, workers, &settings).expect("valid");
        let mut running = client.start().expect("started");

        let mut state = String::new();
        for _ in 0..100 {
            // A snoozed job gets its attempt back, so only its state tells it has run.
            state = sqlx::query_scalar("SELECT state::text FROM river_job")
                .fetch_one(pool)
                .await
                .expect("one job");
            if !matches!(&*state, "available" | "running") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        running.stop().await.expect("stopped");
        state
    }

    /// Flutterwave has no such payment yet.
    async fn nothing_yet() -> MockServer {
        let server = MockServer::start().await;
        let none = json!({ "status": "error", "message": "No transaction was found for this id" });
        Mock::given(method("GET"))
            .and(path("/v3/transactions/verify_by_reference"))
            .respond_with(ResponseTemplate::new(400).set_body_json(none))
            .mount(&server)
            .await;
        server
    }

    /// Flutterwave says the payment named in the request arrived in full, less ₦35.
    async fn paid() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v3/transactions/verify_by_reference"))
            .respond_with(|request: &wiremock::Request| {
                let (_, reference) = request
                    .url
                    .query_pairs()
                    .find(|(name, _)| name == "tx_ref")
                    .expect("a reference");
                ResponseTemplate::new(200).set_body_json(json!({
                    "status": "success",
                    "data": {
                        "id": 10_670_223,
                        "tx_ref": reference,
                        "status": "successful",
                        "currency": "NGN",
                        "amount": 2500,
                        "amount_settled": 2465,
                    },
                }))
            })
            .mount(&server)
            .await;
        server
    }

    #[sqlx::test(migrations = false)]
    async fn a_confirmed_payment_reaches_the_salary_account(pool: PgPool) {
        let (store, ada) = pending(&pool, Duration::from_hours(1)).await;
        let state = run(&pool, store.clone(), &paid().await).await;

        assert_eq!(state, "completed");
        let payments = store.payments(ada).await.expect("listed");
        assert_eq!(payments[0].status, PaymentStatus::Received);
        let account = store.find(ada).await.expect("found").expect("there");
        assert_eq!(account.balance, Money::from_kobo(250_000).expect("valid"));
    }

    #[sqlx::test(migrations = false)]
    async fn a_payment_not_there_yet_is_checked_again_later(pool: PgPool) {
        let (store, ada) = pending(&pool, Duration::from_hours(1)).await;
        let state = run(&pool, store.clone(), &nothing_yet().await).await;

        // Snoozed: waiting for its next check, with no attempt used up.
        assert_eq!(state, "scheduled");
        let payments = store.payments(ada).await.expect("listed");
        assert_eq!(payments[0].status, PaymentStatus::Pending);
    }

    #[sqlx::test(migrations = false)]
    async fn a_payment_that_never_arrives_fails_when_it_expires(pool: PgPool) {
        let (store, ada) = pending(&pool, Duration::ZERO).await;
        let state = run(&pool, store.clone(), &nothing_yet().await).await;

        assert_eq!(state, "completed");
        let payments = store.payments(ada).await.expect("listed");
        assert_eq!(payments[0].status, PaymentStatus::Failed);
        let account = store.find(ada).await.expect("found").expect("there");
        assert_eq!(account.balance, Money::from_kobo(0).expect("valid"));
    }
}
