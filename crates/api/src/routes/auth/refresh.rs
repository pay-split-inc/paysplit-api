use application::identity::{Caller, sessions};
use axum::{
    Extension, Json,
    extract::State,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;

use super::{Bearer, cookie};
use crate::{AppState, error::ApiError};

/// `POST /v1/auth/refresh`. A cookie that doesn't work is thrown away.
pub async fn refresh(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    jar: CookieJar,
) -> Response {
    match exchange(&state, &caller, &jar).await {
        Ok((jar, bearer)) => (jar, Json(bearer)).into_response(),
        Err(ApiError::Unauthenticated) => {
            let jar = cookie::clear(jar, state.cookie);
            (jar, ApiError::Unauthenticated).into_response()
        }
        // It may work next time, so keep it.
        Err(err) => err.into_response(),
    }
}

async fn exchange(
    state: &AppState,
    caller: &Caller,
    jar: &CookieJar,
) -> Result<(CookieJar, Bearer), ApiError> {
    let token = cookie::read(jar).ok_or(ApiError::Unauthenticated)?;
    let tokens = sessions::refresh(&state.sessions, &state.refresh_tokens, &token, caller).await?;
    let tokens = tokens.ok_or(ApiError::Unauthenticated)?;

    let body = Bearer::new(state, tokens.identity)?;
    let jar = cookie::save(jar.clone(), &tokens.refresh, state.cookie);
    Ok((jar, body))
}
