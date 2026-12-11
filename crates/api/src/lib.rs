//! API layer: HTTP in, HTTP out. `main.rs` wires every layer together.

pub mod body;
mod caller;
pub mod config;
pub mod error;
pub mod middleware;
pub mod routes;
pub mod telemetry;

use axum::Router;
use infrastructure::{
    lockout::Lockout,
    otp::RedisOtpStore,
    postgres::{AppPool, SystemPool},
    rate_limit::RateLimiter,
};

use crate::{error::ApiError, middleware::HttpSettings};

/// Everything handlers need. Cloned per request, so fields must be cheap to clone.
#[derive(Debug, Clone)]
pub struct AppState {
    pub db: AppPool,
    pub system: SystemPool,
    pub limiter: RateLimiter,
    pub lockout: Lockout,
    pub otps: RedisOtpStore,
}

/// Build the whole HTTP app.
pub fn app(state: AppState, settings: HttpSettings) -> Router {
    let mut router = Router::new();
    for route in routes::all() {
        router = router.route(route.path, route.handler);
    }

    let router = router
        .fallback(|| async { ApiError::NotFound })
        .method_not_allowed_fallback(|| async { ApiError::MethodNotAllowed })
        .with_state(state);
    middleware::protect(router, settings)
}
