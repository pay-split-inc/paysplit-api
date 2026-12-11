use application::identity::{Caller, verify_email::Verifications};
use axum::{Extension, Json, extract::State, http::StatusCode};
use serde::Deserialize;

use super::{Outcome, parse_email, sign_up::limit};
use crate::{AppState, body::JsonBody, error::ApiError, limits::enforce};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResendCodeRequest {
    email: String,
}

/// `POST /v1/auth/resend-code`. The answer mustn't reveal whether the address has an
/// account, so the limits count every address.
pub async fn resend_code(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    JsonBody(request): JsonBody<ResendCodeRequest>,
) -> Result<(StatusCode, Json<Outcome>), ApiError> {
    let email = parse_email(&request.email).map_err(|err| ApiError::InvalidFields(vec![err]))?;

    let wait = state.resend_code;
    enforce(&state.limiter, "resend-code", email.as_str(), wait).await?;
    // Both endpoints send emails, so they count together.
    limit(&state, &caller, &email).await?;

    state.accounts.resend_code(&email).await?;
    Ok((StatusCode::ACCEPTED, Json(Outcome::CHECK_EMAIL)))
}
