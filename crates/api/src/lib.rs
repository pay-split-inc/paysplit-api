//! API layer: HTTP in, HTTP out. `main.rs` wires every layer together.

pub mod config;
pub mod error;
pub mod routes;
pub mod telemetry;

use axum::Router;
use infrastructure::{lockout::Lockout, postgres::PgPool, rate_limit::RateLimiter};
use tower_http::trace::TraceLayer;

use crate::error::ApiError;

/// Everything handlers need. Cloned per request, so fields must be cheap to clone.
#[derive(Debug, Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub limiter: RateLimiter,
    pub lockout: Lockout,
}

/// Build the whole HTTP app.
pub fn app(state: AppState) -> Router {
    let mut router = Router::new();
    for route in routes::all() {
        router = router.route(route.path, route.handler);
    }

    router
        .fallback(|| async { ApiError::NotFound })
        .method_not_allowed_fallback(|| async { ApiError::MethodNotAllowed })
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
