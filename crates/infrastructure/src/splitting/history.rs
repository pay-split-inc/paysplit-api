//! The history of a user's splits, as they may read it.

use application::{
    Unavailable,
    splitting::runs::{RuleStep, SplitRun, SplitRuns, SplitStep},
};
use domain::{
    identity::UserId,
    shared::money::Money,
    splitting::{Priority, RuleId, RunId, RunStatus, StepStatus, Trigger},
};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use super::destination;
use crate::postgres::AppPool;

/// How many runs a user sees.
const RECENT: i64 = 50;

#[derive(Debug, Clone)]
pub struct PostgresSplitHistory(pub AppPool);

#[derive(sqlx::FromRow)]
struct RunRow {
    id: Uuid,
    trigger: String,
    status: String,
    base_kobo: i64,
    available_kobo: i64,
    remainder_kobo: i64,
    to_wallets: i64,
    to_beneficiaries: i64,
    on_the_way: i64,
    created_at: OffsetDateTime,
    finished_at: Option<OffsetDateTime>,
}

#[derive(sqlx::FromRow)]
struct StepRow {
    rule_id: Uuid,
    rule_name: String,
    priority: i16,
    wallet_id: Option<Uuid>,
    beneficiary_id: Option<Uuid>,
    destination_name: String,
    requested_kobo: i64,
    available_kobo: Option<i64>,
    status: String,
}

fn money(kobo: i64) -> Result<Money, Unavailable> {
    Money::from_kobo(kobo).map_err(Unavailable::new)
}

impl RunRow {
    fn run(self) -> Result<SplitRun, Unavailable> {
        let trigger = match self.trigger.as_str() {
            "salary" => Trigger::Salary,
            _ => Trigger::Manual,
        };
        Ok(SplitRun {
            id: RunId(self.id),
            trigger,
            status: RunStatus::parse(&self.status).map_err(Unavailable::new)?,
            base: money(self.base_kobo)?,
            available: money(self.available_kobo)?,
            remainder: money(self.remainder_kobo)?,
            to_wallets: money(self.to_wallets)?,
            to_beneficiaries: money(self.to_beneficiaries)?,
            on_the_way: money(self.on_the_way)?,
            created_at: self.created_at,
            finished_at: self.finished_at,
        })
    }
}

impl StepRow {
    fn step(self) -> Result<SplitStep, Unavailable> {
        Ok(SplitStep {
            rule: RuleId(self.rule_id),
            rule_name: self.rule_name,
            priority: Priority::parse(self.priority.into()).map_err(Unavailable::new)?,
            destination: destination(self.wallet_id, self.beneficiary_id)?,
            destination_name: self.destination_name,
            requested: money(self.requested_kobo)?,
            available: self.available_kobo.map(money).transpose()?,
            status: StepStatus::parse(&self.status).map_err(Unavailable::new)?,
        })
    }
}

/// All of a user's latest runs, or only one.
async fn runs(
    db: &mut PgConnection,
    user: UserId,
    only: Option<RunId>,
) -> Result<Vec<SplitRun>, Unavailable> {
    let rows: Vec<RunRow> = sqlx::query_as(
        "SELECT r.id, r.trigger, r.status, r.base_kobo, r.available_kobo, r.remainder_kobo,
                coalesce(sum(s.requested_kobo) FILTER (WHERE s.status = 'allocated'), 0)::bigint
                    AS to_wallets,
                coalesce(sum(s.requested_kobo) FILTER (WHERE s.status = 'sent'), 0)::bigint
                    AS to_beneficiaries,
                coalesce(sum(s.requested_kobo) FILTER (WHERE s.status = 'pending'), 0)::bigint
                    AS on_the_way,
                r.created_at, r.finished_at
         FROM split_runs r LEFT JOIN split_steps s ON s.run_id = r.id
         WHERE r.user_id = $1 AND ($2::uuid IS NULL OR r.id = $2)
         GROUP BY r.id
         ORDER BY r.created_at DESC, r.id
         LIMIT $3",
    )
    .bind(user.0)
    .bind(only.map(|run| run.0))
    .bind(RECENT)
    .fetch_all(db)
    .await
    .map_err(Unavailable::new)?;
    rows.into_iter().map(RunRow::run).collect()
}

type RuleStepRow = (Uuid, String, OffsetDateTime, i64, Option<i64>, String);

impl SplitRuns for PostgresSplitHistory {
    async fn rule_history(
        &self,
        user: UserId,
        rule: RuleId,
    ) -> Result<Option<Vec<RuleStep>>, Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        let theirs: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM split_rules WHERE id = $1 AND user_id = $2)",
        )
        .bind(rule.0)
        .bind(user.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        if !theirs {
            return Ok(None);
        }
        let rows: Vec<RuleStepRow> = sqlx::query_as(
            "SELECT s.run_id, r.trigger, r.created_at, s.requested_kobo, s.available_kobo,
                    s.status
             FROM split_steps s JOIN split_runs r ON r.id = s.run_id
             WHERE s.rule_id = $1 AND s.user_id = $2
             ORDER BY r.created_at DESC, r.id
             LIMIT $3",
        )
        .bind(rule.0)
        .bind(user.0)
        .bind(RECENT)
        .fetch_all(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let step = |(run, trigger, at, requested, available, status): RuleStepRow| {
            Ok(RuleStep {
                run: RunId(run),
                trigger: if trigger == "salary" {
                    Trigger::Salary
                } else {
                    Trigger::Manual
                },
                at,
                requested: money(requested)?,
                available: available.map(money).transpose()?,
                status: StepStatus::parse(&status).map_err(Unavailable::new)?,
            })
        };
        rows.into_iter()
            .map(step)
            .collect::<Result<_, _>>()
            .map(Some)
    }

    async fn list(&self, user: UserId) -> Result<Vec<SplitRun>, Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        runs(&mut tx, user, None).await
    }

    async fn find(
        &self,
        user: UserId,
        run: RunId,
    ) -> Result<Option<(SplitRun, Vec<SplitStep>)>, Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        let Some(found) = runs(&mut tx, user, Some(run)).await?.pop() else {
            return Ok(None);
        };
        let rows: Vec<StepRow> = sqlx::query_as(
            "SELECT s.rule_id, s.rule_name, s.priority, s.wallet_id, s.beneficiary_id,
                    coalesce(w.name, b.name) AS destination_name,
                    s.requested_kobo, s.available_kobo, s.status
             FROM split_steps s
             LEFT JOIN wallets w ON w.id = s.wallet_id
             LEFT JOIN beneficiaries b ON b.id = s.beneficiary_id
             WHERE s.run_id = $1 AND s.user_id = $2
             ORDER BY s.position",
        )
        .bind(run.0)
        .bind(user.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        let steps = rows
            .into_iter()
            .map(StepRow::step)
            .collect::<Result<_, _>>()?;
        Ok(Some((found, steps)))
    }
}
