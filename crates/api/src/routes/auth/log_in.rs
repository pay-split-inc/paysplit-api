use application::identity::{
    Caller,
    sessions::{self, Refusal},
};
use axum::{Extension, Json, extract::State};
use axum_extra::extract::CookieJar;
use secrecy::SecretString;
use serde::Deserialize;

use super::{Bearer, cookie, parse_email, wrong_details};
use crate::{
    AppState,
    body::JsonBody,
    error::ApiError,
    limits::{self, SIGN_IN, enforce, network},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogInRequest {
    email: String,
    password: SecretString,
}

/// `POST /v1/auth/login`. Only someone with the right password hears more than
/// "those details aren't right".
pub async fn log_in(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    jar: CookieJar,
    JsonBody(request): JsonBody<LogInRequest>,
) -> Result<(CookieJar, Json<Bearer>), ApiError> {
    let email = parse_email(&request.email).map_err(|err| ApiError::InvalidFields(vec![err]))?;

    let (network, limit) = (network(caller.ip), state.log_in_per_ip);
    enforce(&state.limiter, "login-ip", &network, limit).await?;
    limits::check_lock(&state.lockout, SIGN_IN, email.as_str()).await?;

    let result = sessions::log_in(
        &state.accounts,
        &state.hasher,
        &state.sessions,
        &state.refresh_tokens,
        &email,
        &request.password,
        &caller,
    )
    .await?;

    match result {
        Ok(tokens) => {
            limits::forget_failures(&state.lockout, SIGN_IN, email.as_str()).await?;
            let body = Bearer::new(&state, tokens.identity)?;
            Ok((cookie::save(jar, &tokens.refresh, state.cookie), Json(body)))
        }
        Err(Refusal::Pending) => Err(ApiError::EmailNotVerified),
        Err(Refusal::Suspended) => Err(ApiError::AccountSuspended),
        Err(Refusal::Incorrect | Refusal::LockedOut) => {
            Err(wrong_details(&state, &email, &caller).await)
        }
    }
}
