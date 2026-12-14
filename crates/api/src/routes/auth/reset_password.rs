use application::identity::{Caller, password_reset};
use axum::{Extension, Json, extract::State};
use secrecy::SecretString;
use serde::Deserialize;

use super::{Outcome, parse_email, sign_up::bad_password, verify_email::parse_code, wrong_details};
use crate::{
    AppState,
    body::JsonBody,
    error::ApiError,
    limits::{self, SIGN_IN, enforce, network},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetPasswordRequest {
    email: String,
    code: String,
    password: SecretString,
}

/// `POST /v1/auth/reset-password`. Never says whether the code was wrong or the address
/// has no account, and wrong codes count towards the same lock as wrong passwords.
pub async fn reset_password(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    JsonBody(request): JsonBody<ResetPasswordRequest>,
) -> Result<Json<Outcome>, ApiError> {
    let email = parse_email(&request.email);
    let code = parse_code(&request.code);
    let policy = state.sign_up.password;
    // The password is compared with the email, so it has to wait for a good one.
    let password = email.as_ref().ok().map(|email| {
        policy
            .accept(request.password, email)
            .map_err(|err| bad_password(err, policy))
    });
    let (email, code, password) = match (email, code, password) {
        (Ok(email), Ok(code), Some(Ok(password))) => (email, code, password),
        (email, code, password) => {
            let errors = [email.err(), code.err(), password.and_then(Result::err)];
            return Err(ApiError::InvalidFields(
                errors.into_iter().flatten().collect(),
            ));
        }
    };

    let network = network(caller.ip);
    enforce(
        &state.limiter,
        "reset-password-ip",
        &network,
        state.sign_up.per_ip,
    )
    .await?;
    limits::check_lock(&state.lockout, SIGN_IN, email.as_str()).await?;

    let reset = password_reset::reset_password(
        &state.accounts,
        &state.hasher,
        &state.otps,
        &email,
        code,
        &password,
        &caller,
    );
    if !reset.await? {
        return Err(wrong_details(&state, &email, &caller).await);
    }

    limits::forget_failures(&state.lockout, SIGN_IN, email.as_str()).await?;
    Ok(Json(Outcome::PASSWORD_RESET))
}
