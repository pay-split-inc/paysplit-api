use application::identity::{Caller, password_reset::PasswordResets};
use axum::{Extension, Json, extract::State, http::StatusCode};
use serde::Deserialize;

use super::{Outcome, parse_email, sign_up::limit};
use crate::{AppState, body::JsonBody, error::ApiError, limits::enforce};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgotPasswordRequest {
    email: String,
}

/// `POST /v1/auth/forgot-password`. The answer mustn't reveal whether the address has an
/// account, so the limits count every address.
pub async fn forgot_password(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    JsonBody(request): JsonBody<ForgotPasswordRequest>,
) -> Result<(StatusCode, Json<Outcome>), ApiError> {
    let email = parse_email(&request.email).map_err(|err| ApiError::InvalidFields(vec![err]))?;

    let wait = state.resend_code;
    enforce(&state.limiter, "forgot-password", email.as_str(), wait).await?;
    // Every endpoint that sends an email counts together.
    limit(&state, &caller, &email).await?;

    state.accounts.request(&email, &caller).await?;
    Ok((StatusCode::ACCEPTED, Json(Outcome::CHECK_EMAIL)))
}
