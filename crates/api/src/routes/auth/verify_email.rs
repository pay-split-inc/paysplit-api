use application::identity::{Caller, verify_email};
use axum::{Extension, Json, extract::State};
use secrecy::SecretString;
use serde::Deserialize;

use super::{Outcome, parse_email, wrong_details};
use crate::{
    AppState,
    body::JsonBody,
    error::{ApiError, FieldCode, FieldError},
    limits::{self, SIGN_IN, enforce, network},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyEmailRequest {
    email: String,
    password: SecretString,
    code: String,
}

/// `POST /v1/auth/verify-email`. Never says which of the three was wrong.
pub async fn verify_email(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    JsonBody(request): JsonBody<VerifyEmailRequest>,
) -> Result<Json<Outcome>, ApiError> {
    let email = parse_email(&request.email);
    let code = parse_code(&request.code);
    let (email, code) = match (email, code) {
        (Ok(email), Ok(code)) => (email, code),
        (email, code) => {
            let errors = [email.err(), code.err()].into_iter().flatten();
            return Err(ApiError::InvalidFields(errors.collect()));
        }
    };

    let network = network(caller.ip);
    let limit = state.sign_up.per_ip;
    enforce(&state.limiter, "verify-email-ip", &network, limit).await?;

    limits::check_lock(&state.lockout, SIGN_IN, email.as_str()).await?;

    let verified = verify_email::verify_email(
        &state.accounts,
        &state.hasher,
        &state.otps,
        &email,
        &request.password,
        code,
        &caller,
    )
    .await?;

    if !verified {
        return Err(wrong_details(&state, &email, &caller).await);
    }

    limits::forget_failures(&state.lockout, SIGN_IN, email.as_str()).await?;
    Ok(Json(Outcome::VERIFIED))
}

pub(super) fn parse_code(raw: &str) -> Result<&str, FieldError> {
    let code = raw.trim();
    if code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(code);
    }
    Err(FieldError::new(
        "code",
        FieldCode::Invalid,
        "Enter the 6-digit code.",
    ))
}
