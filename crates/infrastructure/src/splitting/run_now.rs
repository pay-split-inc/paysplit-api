//! "Run now": split what's in the salary account, after the user has seen what it would do.

use application::{
    Unavailable,
    splitting::runs::{Preview, RunNow, RunNowError, SplitStep},
};
use domain::{
    identity::UserId,
    ledger::AccountId,
    shared::money::Money,
    splitting::{
        RunId,
        engine::{self, Outcome, SplitRule},
    },
};
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use super::runs::{ActiveRule, Started, active_rules, run, step_status};
use crate::{
    jobs::Client,
    ledger,
    postgres::{AppPool, SystemPool, one_at_a_time},
};

#[derive(Debug, Clone)]
pub struct PostgresRunNow {
    app: AppPool,
    system: SystemPool,
    jobs: Client,
}

impl PostgresRunNow {
    #[must_use]
    pub fn new(app: AppPool, system: SystemPool, jobs: Client) -> Self {
        Self { app, system, jobs }
    }
}

/// What's in the user's salary account. Nothing to split is an error.
async fn salary_balance(db: &mut PgConnection, user: UserId) -> Result<Money, RunNowError> {
    let account: Option<Uuid> =
        sqlx::query_scalar("SELECT ledger_account_id FROM salary_accounts WHERE user_id = $1")
            .bind(user.0)
            .fetch_optional(&mut *db)
            .await
            .map_err(Unavailable::new)?;
    let account = account.ok_or(RunNowError::NoSalaryAccount)?;
    let balance = ledger::balance(db, user, AccountId(account)).await?;
    match balance {
        Some(balance) if balance.kobo() > 0 => Ok(balance),
        _ => Err(RunNowError::NothingToSplit),
    }
}

fn step(active: &ActiveRule, step: &engine::Step) -> Result<SplitStep, Unavailable> {
    let (requested, available) = match step.outcome {
        Outcome::Allocated(amount) => (amount, None),
        Outcome::InsufficientFunds {
            requested,
            available,
        } => (requested, Some(available)),
        Outcome::TooSmall => (Money::from_kobo(0).map_err(Unavailable::new)?, None),
    };
    Ok(SplitStep {
        rule: active.rule.id,
        rule_name: active.name.clone(),
        priority: active.rule.priority,
        destination: step.destination,
        destination_name: active.destination_name.clone(),
        requested,
        available,
        status: step_status(step),
    })
}

impl RunNow for PostgresRunNow {
    async fn preview(&self, user: UserId) -> Result<Preview, RunNowError> {
        let mut tx: Transaction<'_, Postgres> =
            self.app.begin(user).await.map_err(Unavailable::new)?;
        let balance = salary_balance(&mut tx, user).await?;
        let rules = active_rules(&mut tx, user).await?;
        if rules.is_empty() {
            return Err(RunNowError::NoActiveRules);
        }
        let split: Vec<SplitRule> = rules.iter().map(|active| active.rule).collect();
        let plan = engine::plan(balance, balance, &split).map_err(Unavailable::new)?;

        let mut steps = Vec::with_capacity(plan.steps.len());
        for planned in &plan.steps {
            let active = rules.iter().find(|active| active.rule.id == planned.rule);
            let active = active.ok_or_else(|| Unavailable::new(sqlx::Error::RowNotFound))?;
            steps.push(step(active, planned)?);
        }
        Ok(Preview {
            available: balance,
            remainder: plan.remainder,
            steps,
        })
    }

    async fn run_now(&self, user: UserId, expected: Money) -> Result<RunId, RunNowError> {
        let mut tx = self.system.pool().begin().await.map_err(Unavailable::new)?;
        // Waits for a salary being split or a payout ending, then sees the balance after.
        one_at_a_time(&mut tx, user).await?;
        let balance = salary_balance(&mut tx, user).await?;
        if balance != expected {
            return Err(RunNowError::BalanceChanged);
        }
        let done = run(&mut tx, &self.jobs, user, Started::Manual, balance, balance).await?;
        let done = done.ok_or(RunNowError::NoActiveRules)?;
        tx.commit().await.map_err(Unavailable::new)?;
        Ok(done)
    }
}
