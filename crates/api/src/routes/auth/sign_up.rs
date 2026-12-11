use application::identity::{
    Caller,
    sign_up::{self, NewAccount},
};
use axum::{Extension, Json, extract::State, http::StatusCode};
use domain::identity::{Email, NameError, NewPassword, PasswordError, PasswordPolicy, PersonName};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};

use crate::{
    AppState,
    body::JsonBody,
    error::{ApiError, FieldCode, FieldError},
    limits::{Limit, enforce, network},
};

#[derive(Debug, Clone, Copy)]
pub struct SignUpSettings {
    pub password: PasswordPolicy,
    pub per_email: Limit,
    pub per_ip: Limit,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignUpRequest {
    first_name: String,
    last_name: String,
    email: String,
    password: SecretString,
}

#[derive(Debug, Serialize)]
pub struct SignUpResponse {
    status: &'static str,
}

/// `POST /v1/auth/sign-up`. Nothing in the answer, limits included, may reveal whether
/// the address already has an account.
pub async fn sign_up(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    JsonBody(request): JsonBody<SignUpRequest>,
) -> Result<(StatusCode, Json<SignUpResponse>), ApiError> {
    let settings = state.sign_up;
    let (account, password) = validate(request, settings.password)?;

    let network = network(caller.ip);
    enforce(&state.limiter, "sign-up-ip", &network, settings.per_ip).await?;
    let email = account.email.as_str();
    enforce(&state.limiter, "sign-up-email", email, settings.per_email).await?;

    sign_up::sign_up(&state.accounts, &state.hasher, &account, &password, &caller).await?;

    let body = SignUpResponse {
        status: "check_email",
    };
    Ok((StatusCode::ACCEPTED, Json(body)))
}

/// Reports every bad field at once, not just the first.
fn validate(
    request: SignUpRequest,
    policy: PasswordPolicy,
) -> Result<(NewAccount, NewPassword), ApiError> {
    let first_name =
        PersonName::parse(&request.first_name).map_err(|err| bad_name("first_name", err));
    let last_name = PersonName::parse(&request.last_name).map_err(|err| bad_name("last_name", err));
    let email = Email::parse(&request.email).map_err(|_| bad_email());
    // The password is compared with the email, so it has to wait for a good one.
    let password = email.as_ref().ok().map(|email| {
        policy
            .accept(request.password, email)
            .map_err(|err| bad_password(err, policy))
    });

    match (first_name, last_name, email, password) {
        (Ok(first_name), Ok(last_name), Ok(email), Some(Ok(password))) => {
            let account = NewAccount {
                email,
                first_name,
                last_name,
            };
            Ok((account, password))
        }
        (first_name, last_name, email, password) => Err(ApiError::InvalidFields(
            [
                first_name.err(),
                last_name.err(),
                email.err(),
                password.and_then(Result::err),
            ]
            .into_iter()
            .flatten()
            .collect(),
        )),
    }
}

fn bad_name(field: &'static str, err: NameError) -> FieldError {
    let (code, message) = match err {
        NameError::Empty => (FieldCode::Required, "Enter a name."),
        NameError::TooLong => (FieldCode::TooLong, "That name is too long."),
        NameError::BadCharacter => (
            FieldCode::Invalid,
            "That name has a character we can't use.",
        ),
    };
    FieldError::new(field, code, message)
}

fn bad_email() -> FieldError {
    FieldError::new("email", FieldCode::Invalid, "Enter a valid email address.")
}

fn bad_password(err: PasswordError, policy: PasswordPolicy) -> FieldError {
    let (code, message) = match err {
        PasswordError::TooShort => {
            let message = format!("Use at least {} characters.", policy.min_characters);
            return FieldError::new("password", FieldCode::TooShort, message);
        }
        PasswordError::TooLong => (FieldCode::TooLong, "That password is too long."),
        PasswordError::TooEasy => (FieldCode::TooEasy, "That password is too easy to guess."),
    };
    FieldError::new("password", code, message)
}
