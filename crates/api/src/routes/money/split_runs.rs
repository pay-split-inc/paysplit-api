use application::splitting::runs::{
    Preview, RuleStep, RunNow, RunNowError, SplitRun, SplitRuns, SplitStep,
};
use axum::{Json, extract::State, http::StatusCode};
use domain::{
    shared::money::Money,
    splitting::{Destination, RuleId, RunId, StepStatus},
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    AppState,
    body::JsonBody,
    error::{ApiError, FieldCode, FieldError},
    path_id::PathId,
    signed_in::SignedIn,
};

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
pub struct PreviewBody {
    available_kobo: i64,
    remainder_kobo: i64,
    steps: Vec<StepBody>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunNowRequest {
    expected_available_kobo: i64,
}

#[derive(Debug, Serialize)]
pub struct RunDetail {
    run: RunBody,
    steps: Vec<StepBody>,
}

impl RunDetail {
    pub(crate) fn new(run: SplitRun, steps: Vec<SplitStep>) -> Self {
        Self {
            run: run.into(),
            steps: steps.into_iter().map(StepBody::from).collect(),
        }
    }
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
            amount_kobo: moved(step.status, step.requested),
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

impl From<RunNowError> for ApiError {
    fn from(err: RunNowError) -> Self {
        match err {
            RunNowError::NoSalaryAccount => Self::SalaryAccountFirst,
            RunNowError::NothingToSplit => Self::NothingToSplit,
            RunNowError::NoActiveRules => Self::NoActiveRules,
            RunNowError::BalanceChanged => Self::BalanceChanged,
            RunNowError::Unavailable(err) => err.into(),
        }
    }
}

/// `GET /v1/split-runs/preview`
pub async fn preview(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<PreviewBody>, ApiError> {
    let Preview {
        available,
        remainder,
        steps,
    } = state.run_now.preview(identity.user).await?;
    Ok(Json(PreviewBody {
        available_kobo: available.kobo(),
        remainder_kobo: remainder.kobo(),
        steps: steps.into_iter().map(StepBody::from).collect(),
    }))
}

/// `POST /v1/split-runs`
pub async fn run_now(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<RunNowRequest>,
) -> Result<(StatusCode, Json<RunDetail>), ApiError> {
    let expected = Money::from_kobo(request.expected_available_kobo)
        .ok()
        .filter(|expected| expected.kobo() > 0)
        .ok_or_else(|| {
            let message = "Send the available amount from the preview.";
            let field = FieldError::new("expected_available_kobo", FieldCode::Invalid, message);
            ApiError::InvalidFields(vec![field])
        })?;
    let user = identity.user;
    let run = state.run_now.run_now(user, expected).await?;
    let found = state.split_runs.find(user, run).await?;
    let (run, steps) = found.ok_or(ApiError::Internal)?;
    let detail = RunDetail {
        run: run.into(),
        steps: steps.into_iter().map(StepBody::from).collect(),
    };
    Ok((StatusCode::CREATED, Json(detail)))
}

#[derive(Debug, Serialize)]
struct RuleStepBody {
    run_id: Uuid,
    trigger: &'static str,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    requested_kobo: i64,
    amount_kobo: i64,
    available_kobo: Option<i64>,
    status: &'static str,
}

#[derive(Debug, Serialize)]
pub struct RuleHistoryBody {
    steps: Vec<RuleStepBody>,
}

/// What left the salary account for a step, and is still out of it.
fn moved(status: StepStatus, requested: Money) -> i64 {
    let out = matches!(
        status,
        StepStatus::Allocated | StepStatus::Pending | StepStatus::Sent
    );
    if out { requested.kobo() } else { 0 }
}

impl From<RuleStep> for RuleStepBody {
    fn from(step: RuleStep) -> Self {
        Self {
            run_id: step.run.0,
            trigger: step.trigger.as_str(),
            created_at: step.at,
            requested_kobo: step.requested.kobo(),
            amount_kobo: moved(step.status, step.requested),
            available_kobo: step.available.map(Money::kobo),
            status: step.status.as_str(),
        }
    }
}

/// `GET /v1/split-rules/{id}/history`
pub async fn rule_history(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<Json<RuleHistoryBody>, ApiError> {
    let found = state
        .split_runs
        .rule_history(identity.user, RuleId(id))
        .await?;
    let steps = found.ok_or(ApiError::NotFound)?;
    let steps = steps.into_iter().map(RuleStepBody::from).collect();
    Ok(Json(RuleHistoryBody { steps }))
}
