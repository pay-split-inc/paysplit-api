use application::identity::{Caller, sessions};
use axum::{Extension, extract::State, http::StatusCode};
use axum_extra::extract::CookieJar;

use super::cookie;
use crate::{AppState, error::ApiError, signed_in::SignedIn};

/// `POST /v1/auth/logout`
pub async fn log_out(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    jar: CookieJar,
) -> Result<(CookieJar, StatusCode), ApiError> {
    let session = identity.session;
    sessions::log_out(&state.sessions, &state.refresh_tokens, session, &caller).await?;
    Ok((cookie::clear(jar, state.cookie), StatusCode::NO_CONTENT))
}
