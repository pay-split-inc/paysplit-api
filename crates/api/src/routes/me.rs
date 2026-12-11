use application::identity::profile::Profiles;
use axum::{Json, extract::State};
use serde::Serialize;
use uuid::Uuid;

use crate::{AppState, error::ApiError, signed_in::SignedIn};

#[derive(Debug, Serialize)]
pub struct Me {
    id: Uuid,
    email: String,
    first_name: String,
    last_name: String,
    country: Option<String>,
    phone: Option<String>,
}

/// `GET /v1/me`
pub async fn me(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<Me>, ApiError> {
    let profile = state.profiles.own(identity.user).await?;
    let profile = profile.ok_or(ApiError::Unauthenticated)?;
    Ok(Json(Me {
        id: profile.id.0,
        email: profile.email,
        first_name: profile.first_name,
        last_name: profile.last_name,
        country: profile.country,
        phone: profile.phone,
    }))
}
