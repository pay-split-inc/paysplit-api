use application::{
    admin::AdminStore,
    identity::sessions::{Identity, Sessions},
};
use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts},
};

use crate::{AppState, error::ApiError};

/// Put this in a handler's parameters to let in only people who are signed in.
#[derive(Debug, Clone, Copy)]
pub struct SignedIn(pub Identity);

impl FromRequestParts<AppState> for SignedIn {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let header = parts.headers.get(header::AUTHORIZATION);

        let (scheme, token) = header
            .and_then(|value| value.to_str().ok()?.split_once(' '))
            .ok_or(ApiError::Unauthenticated)?;
        if !scheme.eq_ignore_ascii_case("bearer") {
            return Err(ApiError::Unauthenticated);
        }

        let identity = state.access_tokens.read(token.trim());
        let identity = identity.ok_or(ApiError::Unauthenticated)?;

        if !state.sessions.is_live(identity).await? {
            return Err(ApiError::Unauthenticated);
        }

        Ok(Self(identity))
    }
}

/// Put this in a handler's parameters to let in only administrators. The role is read
/// from the database on every request, so taking it away works at once.
#[derive(Debug, Clone, Copy)]
pub struct Admin(pub Identity);

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let SignedIn(identity) = SignedIn::from_request_parts(parts, state).await?;
        if !state.admin.is_admin(identity.user).await? {
            return Err(ApiError::AdminOnly);
        }
        Ok(Self(identity))
    }
}
