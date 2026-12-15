//! Every error response has one shape: `{"error": {"code": "...", "message": "..."}}`.
//! Bad fields are listed next to the message.

use std::time::Duration;

use application::Unavailable;
use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use infrastructure::identity::AccessTokenError;
use serde::Serialize;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("not found")]
    NotFound,
    #[error("method not allowed")]
    MethodNotAllowed,
    #[error("database unavailable")]
    DbUnavailable(#[source] BoxError),
    #[error("request body too large")]
    PayloadTooLarge,
    #[error("request body isn't JSON")]
    NotJson,
    #[error("request body can't be understood")]
    InvalidBody,
    #[error("some fields are wrong")]
    InvalidFields(Vec<FieldError>),
    #[error("too many requests")]
    RateLimited { retry_after: Duration },
    #[error("the wallet has money in it")]
    WalletNotEmpty,
    #[error("the profile isn't set up for Nigeria")]
    ProfileIncomplete,
    #[error("the identity number hasn't been checked")]
    IdentityFirst,
    #[error("KYC is finished")]
    VerificationFinished,
    #[error("KYC isn't approved")]
    KycRequired,
    #[error("there's no salary account yet")]
    SalaryAccountFirst,
    #[error("a split rule sends money there")]
    HasRule,
    #[error("the salary account is empty")]
    NothingToSplit,
    #[error("no split rule is active")]
    NoActiveRules,
    #[error("the salary account's balance changed since the preview")]
    BalanceChanged,
    #[error("there's less money there than that")]
    NotEnoughMoney,
    #[error("only an administrator may do that")]
    AdminOnly,
    #[error("the user can't be paid in yet")]
    NotEligible,
    #[error("the request id was already used for something else")]
    RequestReused,
    #[error("the split rule isn't active")]
    RuleNotActive,
    #[error("the user has as many as they may")]
    LimitReached,
    #[error("a password or code is wrong")]
    IncorrectDetails,
    #[error("not signed in")]
    Unauthenticated,
    #[error("the email isn't verified yet")]
    EmailNotVerified,
    #[error("the account is suspended")]
    AccountSuspended,
    #[error("can't make an access token")]
    AccessToken(#[from] AccessTokenError),
    #[error("locked after too many failures")]
    Locked { retry_after: Duration },
    #[error("something we depend on is unavailable")]
    Unavailable(#[source] BoxError),
    #[error("the handler took too long")]
    TimedOut,
    #[error("unexpected error")]
    Internal,
}

impl From<Unavailable> for ApiError {
    fn from(err: Unavailable) -> Self {
        Self::Unavailable(Box::new(err))
    }
}

/// One thing wrong with a request, to show beside its input box.
#[derive(Debug, Serialize)]
pub struct FieldError {
    field: &'static str,
    code: FieldCode,
    message: String,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldCode {
    Required,
    Invalid,
    TooShort,
    TooLong,
    TooEasy,
    Taken,
}

impl FieldError {
    pub fn new(field: &'static str, code: FieldCode, message: impl Into<String>) -> Self {
        Self {
            field,
            code,
            message: message.into(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ErrorCode {
    NotFound,
    MethodNotAllowed,
    DbUnavailable,
    PayloadTooLarge,
    UnsupportedMediaType,
    InvalidBody,
    InvalidFields,
    RateLimited,
    WalletNotEmpty,
    HasRule,
    ProfileIncomplete,
    IdentityFirst,
    VerificationFinished,
    KycRequired,
    SalaryAccountFirst,
    NothingToSplit,
    NoActiveRules,
    BalanceChanged,
    NotEnoughMoney,
    RequestReused,
    AdminOnly,
    NotEligible,
    RuleNotActive,
    LimitReached,
    IncorrectDetails,
    Locked,
    Unauthenticated,
    EmailNotVerified,
    AccountSuspended,
    Unavailable,
    TimedOut,
    Internal,
}

#[derive(Serialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: ErrorCode,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    fields: Option<Vec<FieldError>>,
}

impl ApiError {
    #[expect(clippy::too_many_lines, reason = "one arm for each error")]
    fn get_error(&self) -> (StatusCode, ErrorCode, &'static str) {
        match &self {
            Self::NotFound => (StatusCode::NOT_FOUND, ErrorCode::NotFound, "Not found."),
            Self::MethodNotAllowed => (
                StatusCode::METHOD_NOT_ALLOWED,
                ErrorCode::MethodNotAllowed,
                "That method isn't allowed here.",
            ),
            Self::DbUnavailable(_) => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::DbUnavailable,
                "The database is unavailable. Try again shortly.",
            ),
            Self::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                ErrorCode::PayloadTooLarge,
                "The request is too large.",
            ),
            Self::NotJson => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                ErrorCode::UnsupportedMediaType,
                "Send JSON, with `Content-Type: application/json`.",
            ),
            Self::InvalidBody => (
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidBody,
                "The request isn't valid JSON, or has the wrong fields.",
            ),
            Self::InvalidFields(_) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                ErrorCode::InvalidFields,
                "Some fields need fixing.",
            ),
            Self::RateLimited { .. } => (
                StatusCode::TOO_MANY_REQUESTS,
                ErrorCode::RateLimited,
                "Too many requests. Try again later.",
            ),
            Self::WalletNotEmpty => (
                StatusCode::CONFLICT,
                ErrorCode::WalletNotEmpty,
                "Move the money out of this wallet first.",
            ),
            Self::ProfileIncomplete => (
                StatusCode::CONFLICT,
                ErrorCode::ProfileIncomplete,
                "Set your country to Nigeria and add your phone number first.",
            ),
            Self::IdentityFirst => (
                StatusCode::CONFLICT,
                ErrorCode::IdentityFirst,
                "Verify your BVN or NIN first.",
            ),
            Self::VerificationFinished => (
                StatusCode::CONFLICT,
                ErrorCode::VerificationFinished,
                "Your identity check is already finished.",
            ),
            Self::KycRequired => (
                StatusCode::FORBIDDEN,
                ErrorCode::KycRequired,
                "Verify your identity before turning this on.",
            ),
            Self::SalaryAccountFirst => (
                StatusCode::CONFLICT,
                ErrorCode::SalaryAccountFirst,
                "Open your salary account first.",
            ),
            Self::NothingToSplit => (
                StatusCode::CONFLICT,
                ErrorCode::NothingToSplit,
                "There's no money in your salary account to split.",
            ),
            Self::NoActiveRules => (
                StatusCode::CONFLICT,
                ErrorCode::NoActiveRules,
                "Turn on a split rule first.",
            ),
            Self::BalanceChanged => (
                StatusCode::CONFLICT,
                ErrorCode::BalanceChanged,
                "Your salary account's balance changed. Look at the preview again.",
            ),
            Self::AdminOnly => (
                StatusCode::FORBIDDEN,
                ErrorCode::AdminOnly,
                "Only an administrator can do that.",
            ),
            Self::NotEligible => (
                StatusCode::CONFLICT,
                ErrorCode::NotEligible,
                "This user needs approved KYC and a salary account first.",
            ),
            Self::NotEnoughMoney => (
                StatusCode::CONFLICT,
                ErrorCode::NotEnoughMoney,
                "There isn't that much money there.",
            ),
            Self::RequestReused => (
                StatusCode::CONFLICT,
                ErrorCode::RequestReused,
                "That request was already used for something else. Try again.",
            ),
            Self::HasRule => (
                StatusCode::CONFLICT,
                ErrorCode::HasRule,
                "A split rule sends money here. Remove the rule first.",
            ),
            Self::RuleNotActive => (
                StatusCode::CONFLICT,
                ErrorCode::RuleNotActive,
                "Only an active rule can be paused.",
            ),
            Self::LimitReached => (
                StatusCode::CONFLICT,
                ErrorCode::LimitReached,
                "You have as many of these as you can. Remove one first.",
            ),
            Self::IncorrectDetails => (
                StatusCode::UNPROCESSABLE_ENTITY,
                ErrorCode::IncorrectDetails,
                "Those details aren't right.",
            ),
            Self::Locked { .. } => (
                StatusCode::TOO_MANY_REQUESTS,
                ErrorCode::Locked,
                "Too many wrong tries. Try again later.",
            ),
            Self::Unauthenticated => (
                StatusCode::UNAUTHORIZED,
                ErrorCode::Unauthenticated,
                "Sign in first.",
            ),
            Self::EmailNotVerified => (
                StatusCode::FORBIDDEN,
                ErrorCode::EmailNotVerified,
                "Verify your email address first.",
            ),
            Self::AccountSuspended => (
                StatusCode::FORBIDDEN,
                ErrorCode::AccountSuspended,
                "This account is suspended.",
            ),
            Self::Unavailable(_) => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Unavailable,
                "This isn't available right now. Try again shortly.",
            ),
            Self::TimedOut => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::TimedOut,
                "That took too long. Try again shortly.",
            ),
            Self::Internal | Self::AccessToken(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "Something went wrong on our side.",
            ),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = self.get_error();

        if status.is_server_error() {
            // We log the real cause; the client only gets the safe message.
            tracing::error!(error = ?self, "request failed");
        }

        let unauthenticated = matches!(self, Self::Unauthenticated);
        let retry_after = match &self {
            Self::RateLimited { retry_after } | Self::Locked { retry_after } => {
                Some(retry_after.as_secs() + 1) // round up
            }
            _ => None,
        };
        let fields = match self {
            Self::InvalidFields(fields) => Some(fields),
            _ => None,
        };
        let error = ErrorDetail {
            code,
            message,
            fields,
        };
        let mut response = (status, Json(ErrorBody { error })).into_response();
        if unauthenticated {
            let scheme = HeaderValue::from_static("Bearer");
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, scheme);
        }
        if let Some(seconds) = retry_after {
            let seconds = HeaderValue::from(seconds);
            response.headers_mut().insert(header::RETRY_AFTER, seconds);
        }
        response
    }
}
