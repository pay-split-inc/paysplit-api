//! The admin area. Every handler takes `Admin`, which lets in only administrators.

use application::{
    admin::{AdminStore, AuditEntry, PlatformPayment, UserSummary},
    destinations::{beneficiaries::Beneficiaries, wallets::Wallets},
    identity::Caller,
    salary::{SalaryAccounts, start_test_payment},
    splitting::{rules::Rules, runs::SplitRuns},
    verification::Verifications,
};
use axum::{
    Extension, Json,
    extract::{Query, State, rejection::QueryRejection},
    http::StatusCode,
    routing::{get, post},
};
use domain::{
    identity::UserId,
    shared::{amount::Amount, money::Money},
    splitting::RunId,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    Route,
    destinations::{beneficiaries::BeneficiaryBody, wallets::WalletBody},
    money::{
        salary::{PaymentBody, SalaryAccountBody, TestPaymentRequest},
        split_rules::RuleBody,
        split_runs::{RunBody, RunDetail},
    },
    users::verification::{VerificationBody, body as verification_body},
};
use crate::{
    AppState,
    body::JsonBody,
    error::{ApiError, FieldCode, FieldError},
    path_id::PathId,
    signed_in::Admin,
};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route {
            method: "get",
            path: "/v1/admin/overview",
            handler: get(overview),
        },
        Route {
            method: "get",
            path: "/v1/admin/users",
            handler: get(users),
        },
        Route {
            method: "get",
            path: "/v1/admin/users/{id}",
            handler: get(user),
        },
        Route {
            method: "post",
            path: "/v1/admin/users/{id}/test-payment",
            handler: post(test_payment),
        },
        Route {
            method: "get",
            path: "/v1/admin/split-runs/{id}",
            handler: get(split_run),
        },
        Route {
            method: "get",
            path: "/v1/admin/salary-payments",
            handler: get(salary_payments),
        },
        Route {
            method: "get",
            path: "/v1/admin/audit",
            handler: get(audit),
        },
    ]
}

/// A query string we couldn't read is the caller's mistake, said our way.
fn bad_query(_: QueryRejection) -> ApiError {
    let message = "Only the documented filters can be used.";
    ApiError::InvalidFields(vec![FieldError::new("query", FieldCode::Invalid, message)])
}

/// Blank counts as none.
fn filled(value: Option<&String>) -> Option<&str> {
    value
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
}

#[derive(Debug, Serialize)]
struct OverviewBody {
    users: u64,
    verified: u64,
    unverified: u64,
    salary_received_kobo: i64,
}

/// `GET /v1/admin/overview`
async fn overview(_: Admin, State(state): State<AppState>) -> Result<Json<OverviewBody>, ApiError> {
    let overview = state.admin.overview().await?;
    Ok(Json(OverviewBody {
        users: overview.users,
        verified: overview.verified,
        unverified: overview.unverified,
        salary_received_kobo: overview.salary_received.kobo(),
    }))
}

#[derive(Debug, Serialize)]
struct UserBody {
    id: Uuid,
    email: String,
    first_name: String,
    last_name: String,
    status: String,
    kyc_status: String,
    has_salary_account: bool,
    /// May be paid in by an administrator: KYC approved and a salary account open.
    eligible_for_pay_in: bool,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

impl From<UserSummary> for UserBody {
    fn from(user: UserSummary) -> Self {
        let eligible = user.kyc == "approved" && user.has_salary_account;
        Self {
            id: user.id.0,
            email: user.email,
            first_name: user.first_name,
            last_name: user.last_name,
            status: user.status,
            kyc_status: user.kyc,
            has_salary_account: user.has_salary_account,
            eligible_for_pay_in: eligible,
            created_at: user.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct UserList {
    users: Vec<UserBody>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UserSearch {
    search: Option<String>,
}

/// `GET /v1/admin/users`
async fn users(
    _: Admin,
    State(state): State<AppState>,
    query: Result<Query<UserSearch>, QueryRejection>,
) -> Result<Json<UserList>, ApiError> {
    let Query(query) = query.map_err(bad_query)?;
    let found = state.admin.users(filled(query.search.as_ref())).await?;
    Ok(Json(UserList {
        users: found.into_iter().map(UserBody::from).collect(),
    }))
}

#[derive(Debug, Serialize)]
struct UserDetail {
    user: UserBody,
    verification: VerificationBody,
    salary_account: Option<SalaryAccountBody>,
    salary_payments: Vec<PaymentBody>,
    wallets: Vec<WalletBody>,
    beneficiaries: Vec<BeneficiaryBody>,
    split_rules: Vec<RuleBody>,
    split_runs: Vec<RunBody>,
}

/// `GET /v1/admin/users/{id}`. Read with the same user-scoped queries the user's own
/// screens use, so the admin sees exactly what they see. Recorded in the audit trail.
async fn user(
    Admin(admin): Admin,
    PathId(id): PathId,
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
) -> Result<Json<UserDetail>, ApiError> {
    let target = UserId(id);
    let summary = state.admin.user(target).await?.ok_or(ApiError::NotFound)?;
    state
        .admin
        .record(admin.user, "admin_viewed_user", target, &caller)
        .await?;

    let verification = state.verifications.find(target).await?;
    let detail = UserDetail {
        user: summary.into(),
        verification: verification_body(&state, &verification),
        salary_account: state.salary.find(target).await?.map(Into::into),
        salary_payments: collect(state.salary.payments(target).await?),
        wallets: collect(state.wallets.list(target).await?),
        beneficiaries: collect(state.beneficiaries.list(target).await?),
        split_rules: collect(state.rules.list(target).await?),
        split_runs: collect(state.split_runs.list(target).await?),
    };
    Ok(Json(detail))
}

fn collect<T, B: From<T>>(items: Vec<T>) -> Vec<B> {
    items.into_iter().map(B::from).collect()
}

/// `POST /v1/admin/users/{id}/test-payment`. Sandbox only, like the user's own.
async fn test_payment(
    Admin(admin): Admin,
    PathId(id): PathId,
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    JsonBody(request): JsonBody<TestPaymentRequest>,
) -> Result<(StatusCode, Json<PaymentBody>), ApiError> {
    if !state.payments.test_payments {
        return Err(ApiError::NotFound);
    }
    let amount = Amount::from_kobo(request.amount_kobo()).map_err(|_| {
        let message = "Enter an amount from ₦0.01 to ₦100,000,000,000.";
        ApiError::InvalidFields(vec![FieldError::new(
            "amount_kobo",
            FieldCode::Invalid,
            message,
        )])
    })?;
    let target = UserId(id);
    let user = state.admin.user(target).await?.ok_or(ApiError::NotFound)?;
    if !UserBody::from(user).eligible_for_pay_in {
        return Err(ApiError::NotEligible);
    }

    let started = start_test_payment(&state.salary, &state.flutterwave, target, amount).await?;
    state
        .admin
        .record(admin.user, "admin_test_payment", target, &caller)
        .await?;
    Ok((StatusCode::ACCEPTED, Json(started.into())))
}

/// `GET /v1/admin/split-runs/{id}`: any user's run, step by step.
async fn split_run(
    _: Admin,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<Json<RunDetail>, ApiError> {
    let owner = state.admin.run_owner(RunId(id)).await?;
    let owner = owner.ok_or(ApiError::NotFound)?;
    let found = state.split_runs.find(owner, RunId(id)).await?;
    let (run, steps) = found.ok_or(ApiError::NotFound)?;
    Ok(Json(RunDetail::new(run, steps)))
}

#[derive(Debug, Serialize)]
struct PlatformPaymentBody {
    id: Uuid,
    user_id: Uuid,
    email: String,
    status: String,
    requested_kobo: i64,
    amount_kobo: Option<i64>,
    fee_kobo: Option<i64>,
    provider_reference: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

impl From<PlatformPayment> for PlatformPaymentBody {
    fn from(payment: PlatformPayment) -> Self {
        Self {
            id: payment.id,
            user_id: payment.user.0,
            email: payment.email,
            status: payment.status,
            requested_kobo: payment.requested.kobo(),
            amount_kobo: payment.amount.map(Money::kobo),
            fee_kobo: payment.fee.map(Money::kobo),
            provider_reference: payment.provider_reference,
            created_at: payment.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct PlatformPayments {
    salary_payments: Vec<PlatformPaymentBody>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PaymentFilter {
    status: Option<String>,
}

/// `GET /v1/admin/salary-payments`
async fn salary_payments(
    _: Admin,
    State(state): State<AppState>,
    query: Result<Query<PaymentFilter>, QueryRejection>,
) -> Result<Json<PlatformPayments>, ApiError> {
    let Query(query) = query.map_err(bad_query)?;
    let status = filled(query.status.as_ref());
    if status.is_some_and(|status| !matches!(status, "pending" | "received" | "failed")) {
        let message = "Choose pending, received or failed.";
        let field = FieldError::new("status", FieldCode::Invalid, message);
        return Err(ApiError::InvalidFields(vec![field]));
    }
    let found = state.admin.payments(status).await?;
    Ok(Json(PlatformPayments {
        salary_payments: collect(found),
    }))
}

#[derive(Debug, Serialize)]
struct AuditBody {
    event: String,
    outcome: String,
    reason: Option<String>,
    actor_type: String,
    actor_email: Option<String>,
    subject_email: Option<String>,
    ip: Option<String>,
    user_agent: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

impl From<AuditEntry> for AuditBody {
    fn from(entry: AuditEntry) -> Self {
        Self {
            event: entry.event,
            outcome: entry.outcome,
            reason: entry.reason,
            actor_type: entry.actor_type,
            actor_email: entry.actor_email,
            subject_email: entry.subject_email,
            ip: entry.ip,
            user_agent: entry.user_agent,
            created_at: entry.at,
        }
    }
}

#[derive(Debug, Serialize)]
struct AuditList {
    events: Vec<AuditBody>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuditFilter {
    event: Option<String>,
    email: Option<String>,
}

/// `GET /v1/admin/audit`
async fn audit(
    _: Admin,
    State(state): State<AppState>,
    query: Result<Query<AuditFilter>, QueryRejection>,
) -> Result<Json<AuditList>, ApiError> {
    let Query(query) = query.map_err(bad_query)?;
    let found = state
        .admin
        .audit(filled(query.event.as_ref()), filled(query.email.as_ref()))
        .await?;
    Ok(Json(AuditList {
        events: collect(found),
    }))
}
