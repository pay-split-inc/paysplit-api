use application::salary::{
    PayDay, SalaryAccount, SalaryAccountError, SalaryAccounts, SalaryPayment, open_salary_account,
    start_test_payment,
};
use axum::{Json, extract::State, http::StatusCode};
use domain::{
    shared::{amount::Amount, money::Money},
    verification::IdNumber,
};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, UtcOffset};
use uuid::Uuid;

use crate::{
    AppState,
    body::JsonBody,
    error::{ApiError, FieldCode, FieldError},
    limits::enforce,
    signed_in::SignedIn,
};

#[derive(Debug, Serialize)]
pub struct SalaryAccountBody {
    account_number: String,
    bank_name: String,
    balance_kobo: i64,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    expected_pay_day: Option<u8>,
    /// `2026-12-25`.
    next_pay_date: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayDayRequest {
    day: Option<i64>,
}

/// West Africa Time, which doesn't change in summer.
const LAGOS: UtcOffset = match UtcOffset::from_hms(1, 0, 0) {
    Ok(offset) => offset,
    Err(_) => UtcOffset::UTC,
};

/// `PUT /v1/salary-account/pay-day`
pub async fn set_pay_day(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<PayDayRequest>,
) -> Result<Json<SalaryAccountBody>, ApiError> {
    let day = request.day.map(PayDay::parse).transpose().map_err(|_| {
        let message = "Choose a day from 1 to 31.";
        ApiError::InvalidFields(vec![FieldError::new("day", FieldCode::Invalid, message)])
    })?;
    let saved = state.salary.set_pay_day(identity.user, day).await?;
    Ok(Json(saved.ok_or(ApiError::NotFound)?.into()))
}

// No `Debug`: it may hold a BVN.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenRequest {
    bvn: Option<String>,
}

impl std::fmt::Debug for OpenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenRequest")
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestPaymentRequest {
    amount_kobo: i64,
}

impl TestPaymentRequest {
    pub(crate) fn amount_kobo(&self) -> i64 {
        self.amount_kobo
    }
}

#[derive(Debug, Serialize)]
pub struct PaymentBody {
    id: Uuid,
    status: &'static str,
    requested_kobo: i64,
    /// What arrived, once it has.
    amount_kobo: Option<i64>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

#[derive(Debug, Serialize)]
pub struct PaymentList {
    payments: Vec<PaymentBody>,
}

/// `GET /v1/salary-account`
pub async fn find(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<SalaryAccountBody>, ApiError> {
    let found = state.salary.find(identity.user).await?;
    Ok(Json(found.ok_or(ApiError::NotFound)?.into()))
}

/// `POST /v1/salary-account`
pub async fn open(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<OpenRequest>,
) -> Result<Json<SalaryAccountBody>, ApiError> {
    let bvn = request.bvn.as_deref().map(IdNumber::parse).transpose();
    let bvn = bvn.map_err(|_| bvn_error(FieldCode::Invalid, "Enter your 11-digit BVN."))?;

    // Only the first call reaches the provider; after that it's the saved account.
    if let Some(account) = state.salary.find(identity.user).await? {
        return Ok(Json(account.into()));
    }
    let subject = identity.user.0.to_string();
    enforce(
        &state.limiter,
        "salary-account",
        &subject,
        state.payments.opens,
    )
    .await?;

    let opened = open_salary_account(
        &state.salary,
        &state.verifications,
        &state.flutterwave,
        identity.user,
        bvn,
    );
    Ok(Json(opened.await?.into()))
}

/// `GET /v1/salary-payments`
pub async fn payments(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<PaymentList>, ApiError> {
    let found = state.salary.payments(identity.user).await?;
    let payments = found.into_iter().map(PaymentBody::from).collect();
    Ok(Json(PaymentList { payments }))
}

/// `POST /v1/salary-payments/test`
pub async fn test_payment(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<TestPaymentRequest>,
) -> Result<(StatusCode, Json<PaymentBody>), ApiError> {
    // Sandbox only: there's no test bank in live mode.
    if !state.payments.test_payments {
        return Err(ApiError::NotFound);
    }

    let amount = Amount::from_kobo(request.amount_kobo).map_err(|_| {
        let message = "Enter an amount from ₦0.01 to ₦100,000,000,000.";
        ApiError::InvalidFields(vec![FieldError::new(
            "amount_kobo",
            FieldCode::Invalid,
            message,
        )])
    })?;
    let subject = identity.user.0.to_string();
    let limit = state.payments.test_payment_limit;
    enforce(&state.limiter, "test-payment", &subject, limit).await?;

    let started = start_test_payment(&state.salary, &state.flutterwave, identity.user, amount);
    Ok((StatusCode::ACCEPTED, Json(started.await?.into())))
}

fn bvn_error(code: FieldCode, message: &str) -> ApiError {
    ApiError::InvalidFields(vec![FieldError::new("bvn", code, message)])
}

impl From<SalaryAccount> for SalaryAccountBody {
    fn from(account: SalaryAccount) -> Self {
        Self {
            account_number: account.account_number,
            bank_name: account.bank_name,
            balance_kobo: account.balance.kobo(),
            created_at: account.created_at,
            expected_pay_day: account.expected_pay_day.map(PayDay::get),
            next_pay_date: account.expected_pay_day.map(|day| {
                let today = OffsetDateTime::now_utc().to_offset(LAGOS).date();
                day.next(today).to_string()
            }),
        }
    }
}

impl From<SalaryPayment> for PaymentBody {
    fn from(payment: SalaryPayment) -> Self {
        Self {
            id: payment.id.0,
            status: payment.status.as_str(),
            requested_kobo: payment.requested.money().kobo(),
            amount_kobo: payment.amount.map(Money::kobo),
            created_at: payment.created_at,
        }
    }
}

impl From<SalaryAccountError> for ApiError {
    fn from(err: SalaryAccountError) -> Self {
        match err {
            SalaryAccountError::KycRequired => Self::KycRequired,
            SalaryAccountError::BvnRequired => bvn_error(
                FieldCode::Required,
                "You verified with your NIN. Your bank account needs your BVN too.",
            ),
            SalaryAccountError::NoAccount => Self::SalaryAccountFirst,
            SalaryAccountError::Unavailable(err) => err.into(),
        }
    }
}
