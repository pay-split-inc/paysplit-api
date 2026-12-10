use axum::{Json, extract::State};
use infrastructure::postgres;
use serde::Serialize;

use crate::{AppState, error::ApiError};

#[derive(Serialize)]
pub struct Health {
    status: &'static str,
}

/// `GET /healthz`: can we reach the database?
pub async fn check(State(state): State<AppState>) -> Result<Json<Health>, ApiError> {
    postgres::ping(&state.pool)
        .await
        .map_err(|err| ApiError::DbUnavailable(Box::new(err)))?;

    Ok(Json(Health { status: "ok" }))
}
