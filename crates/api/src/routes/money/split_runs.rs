use application::splitting::runs::{SplitRun, SplitRuns, SplitStep};
use axum::{Json, extract::State};
use domain::{
    shared::money::Money,
    splitting::{Destination, RunId, StepStatus},
};
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{AppState, error::ApiError, path_id::PathId, signed_in::SignedIn};

#[derive(Debug, Serialize)]
pub struct RunBody {
    id: Uuid,
    trigger: &'static str,
    status: &'static str,
    base_kobo: i64,
    available_kobo: i64,
    remainder_kobo: i64,
    to_wallets_kobo: i64,
    to_beneficiaries_kobo: i64,
    on_the_way_kobo: i64,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    finished_at: Option<OffsetDateTime>,
}

#[derive(Debug, Serialize)]
pub struct RunList {
    split_runs: Vec<RunBody>,
}

#[derive(Debug, Serialize)]
struct DestinationBody {
    r#type: &'static str,
    id: Uuid,
    name: String,
}

#[derive(Debug, Serialize)]
struct StepBody {
    rule_id: Uuid,
    rule_name: String,
    priority: u8,
    destination: DestinationBody,
    requested_kobo: i64,
    amount_kobo: i64,
    available_kobo: Option<i64>,
    status: &'static str,
}

#[derive(Debug, Serialize)]
pub struct RunDetail {
    run: RunBody,
    steps: Vec<StepBody>,
}

impl From<SplitRun> for RunBody {
    fn from(run: SplitRun) -> Self {
        Self {
            id: run.id.0,
            trigger: run.trigger.as_str(),
            status: run.status.as_str(),
            base_kobo: run.base.kobo(),
            available_kobo: run.available.kobo(),
            remainder_kobo: run.remainder.kobo(),
            to_wallets_kobo: run.to_wallets.kobo(),
            to_beneficiaries_kobo: run.to_beneficiaries.kobo(),
            on_the_way_kobo: run.on_the_way.kobo(),
            created_at: run.created_at,
            finished_at: run.finished_at,
        }
    }
}

impl From<SplitStep> for StepBody {
    fn from(step: SplitStep) -> Self {
        let (kind, id) = match step.destination {
            Destination::Wallet(id) => ("wallet", id.0),
            Destination::Beneficiary(id) => ("beneficiary", id.0),
        };
        // What left the salary account for it, and is still out of it.
        let moved = matches!(
            step.status,
            StepStatus::Allocated | StepStatus::Pending | StepStatus::Sent
        );
        Self {
            rule_id: step.rule.0,
            rule_name: step.rule_name,
            priority: step.priority.get(),
            destination: DestinationBody {
                r#type: kind,
                id,
                name: step.destination_name,
            },
            requested_kobo: step.requested.kobo(),
            amount_kobo: if moved { step.requested.kobo() } else { 0 },
            available_kobo: step.available.map(Money::kobo),
            status: step.status.as_str(),
        }
    }
}

/// `GET /v1/split-runs`
pub async fn list(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<RunList>, ApiError> {
    let runs = state.split_runs.list(identity.user).await?;
    let split_runs = runs.into_iter().map(RunBody::from).collect();
    Ok(Json(RunList { split_runs }))
}

/// `GET /v1/split-runs/{id}`
pub async fn find(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<Json<RunDetail>, ApiError> {
    let found = state.split_runs.find(identity.user, RunId(id)).await?;
    let (run, steps) = found.ok_or(ApiError::NotFound)?;
    Ok(Json(RunDetail {
        run: run.into(),
        steps: steps.into_iter().map(StepBody::from).collect(),
    }))
}
