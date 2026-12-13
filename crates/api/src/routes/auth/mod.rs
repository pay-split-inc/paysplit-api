pub mod cookie;
pub mod forgot_password;
pub mod log_in;
pub mod log_out;
pub mod refresh;
pub mod resend_code;
pub mod reset_password;
pub mod sign_up;
pub mod verify_email;

use application::identity::{
    Caller,
    sessions::{Identity, Refusal, Sessions},
};
use domain::identity::Email;
use infrastructure::identity::AccessTokenError;
use secrecy::ExposeSecret;
use serde::Serialize;

use crate::{
    AppState,
    error::{ApiError, FieldCode, FieldError},
    limits::{self, SIGN_IN},
};

/// What happened, for the client to act on.
#[derive(Debug, Serialize)]
pub struct Outcome {
    status: &'static str,
}

impl Outcome {
    const CHECK_EMAIL: Self = Self {
        status: "check_email",
    };
    const VERIFIED: Self = Self { status: "verified" };
    const PASSWORD_RESET: Self = Self {
        status: "password_reset",
    };
}

/// What a client sends back to us, as `Authorization: Bearer ...`.
#[derive(Serialize)]
pub struct Bearer {
    access_token: String,
    token_type: &'static str,
    /// Seconds.
    expires_in: u64,
}

impl Bearer {
    fn new(state: &AppState, identity: Identity) -> Result<Self, AccessTokenError> {
        let token = state.access_tokens.issue(identity)?;
        Ok(Self {
            access_token: token.expose_secret().to_owned(),
            token_type: "Bearer",
            expires_in: state.access_tokens.lifetime().as_secs(),
        })
    }
}

impl std::fmt::Debug for Bearer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Bearer")
    }
}

/// Count a wrong password or code. Returns the error to answer with.
async fn wrong_details(state: &AppState, email: &Email, caller: &Caller) -> ApiError {
    let err = limits::count_failure(&state.lockout, SIGN_IN, email.as_str()).await;
    if matches!(err, ApiError::Locked { .. }) {
        let recorded = state.sessions.refused(email, Refusal::LockedOut, caller);
        if let Err(err) = recorded.await {
            return err.into();
        }
    }
    err
}

fn parse_email(raw: &str) -> Result<Email, FieldError> {
    Email::parse(raw)
        .map_err(|_| FieldError::new("email", FieldCode::Invalid, "Enter a valid email address."))
}

pub(super) fn routes() -> Vec<super::Route> {
    use axum::routing::post;

    vec![
        super::Route {
            method: "post",
            path: "/v1/auth/sign-up",
            handler: post(sign_up::sign_up),
        },
        super::Route {
            method: "post",
            path: "/v1/auth/verify-email",
            handler: post(verify_email::verify_email),
        },
        super::Route {
            method: "post",
            path: "/v1/auth/resend-code",
            handler: post(resend_code::resend_code),
        },
        super::Route {
            method: "post",
            path: "/v1/auth/forgot-password",
            handler: post(forgot_password::forgot_password),
        },
        super::Route {
            method: "post",
            path: "/v1/auth/reset-password",
            handler: post(reset_password::reset_password),
        },
        super::Route {
            method: "post",
            path: "/v1/auth/login",
            handler: post(log_in::log_in),
        },
        super::Route {
            method: "post",
            path: "/v1/auth/refresh",
            handler: post(refresh::refresh),
        },
        super::Route {
            method: "post",
            path: "/v1/auth/logout",
            handler: post(log_out::log_out),
        },
    ]
}
