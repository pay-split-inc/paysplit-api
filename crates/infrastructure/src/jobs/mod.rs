//! Background jobs, run by River. Jobs are rows in Postgres, so they survive a restart.

pub mod email;
pub mod notifications;
pub mod payouts;
pub mod salary;

use std::time::Duration;

use riverqueue::QueueConfig;
//re exporting
pub use riverqueue::{Client, Error, Workers};

use crate::postgres::SystemPool;

#[derive(Debug, Clone)]
pub struct JobSettings {
    /// How many jobs may run at the same time.
    pub max_workers: usize,
    /// How long running jobs get to finish on shutdown.
    pub stop_timeout: Duration,
}

/// Build the client that adds jobs, and runs them once it's started.
/// River needs at least one kind of job in `workers`.
pub fn client(
    pool: &SystemPool,
    workers: Workers,
    settings: &JobSettings,
) -> Result<Client, Error> {
    Client::builder(pool.pool().clone())
        .workers(workers)
        .queue("default", QueueConfig::new(settings.max_workers))
        .soft_stop_timeout(settings.stop_timeout)
        .build()
}

/// Build a client that adds jobs but never runs any.
pub fn insert_only(pool: &SystemPool) -> Result<Client, Error> {
    Client::builder(pool.pool().clone()).build()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use riverqueue::{BoxError, Job, JobArgs, WorkContext, WorkOutcome};
    use serde::{Deserialize, Serialize};

    use super::{JobSettings, Workers, client};
    use crate::postgres::{self, PgPool, SystemPool};

    #[derive(Clone, Debug, Deserialize, JobArgs, Serialize)]
    #[river(kind = "greet")]
    struct Greet {
        name: String,
    }

    async fn greet(_: WorkContext, job: Job<Greet>) -> Result<WorkOutcome, BoxError> {
        assert_eq!(job.args.name, "Ada");
        Ok(WorkOutcome::Complete)
    }

    fn ada() -> Greet {
        Greet {
            name: "Ada".to_owned(),
        }
    }

    #[sqlx::test(migrations = false)]
    async fn runs_a_job_to_completion(pool: PgPool) {
        postgres::migrate(&pool).await.expect("migrations");
        let mut workers = Workers::new();
        workers.add_fn(greet).expect("one worker per kind");
        let settings = JobSettings {
            max_workers: 5,
            stop_timeout: Duration::from_secs(10),
        };
        let system = SystemPool::for_tests(&pool).await;
        let client = client(&system, workers, &settings).expect("valid client");

        client.insert(ada()).await.expect("inserted");
        let mut running = client.start().expect("started");

        let mut state = String::new();
        for _ in 0..100 {
            state = sqlx::query_scalar("SELECT state::text FROM river_job")
                .fetch_one(&pool)
                .await
                .expect("one job");
            if state == "completed" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        running.stop().await.expect("stopped");
        assert_eq!(state, "completed");
    }

    #[sqlx::test(migrations = false)]
    async fn a_job_disappears_if_its_transaction_is_undone(pool: PgPool) {
        postgres::migrate(&pool).await.expect("migrations");
        let client = super::Client::builder(pool.clone())
            .build()
            .expect("valid client");

        let mut tx = riverqueue::database::begin_postgres(&pool)
            .await
            .expect("tx");
        client.insert(ada()).tx(&mut tx).await.expect("inserted");
        tx.rollback().await.expect("undone");

        let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM river_job")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(jobs, 0);
    }
}
