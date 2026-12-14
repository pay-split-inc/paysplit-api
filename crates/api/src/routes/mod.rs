//! Every route in the API. Each group lists its own; a test checks them all against
//! `api/openapi.yaml`.

mod admin;
pub mod auth;
pub mod destinations;
mod health;
pub mod money;
mod notifications;
pub mod users;

use axum::routing::{MethodRouter, get};

use crate::AppState;

pub struct Route {
    /// Lowercase, as written in the `OpenAPI` file.
    pub method: &'static str,
    pub path: &'static str,
    pub handler: MethodRouter<AppState>,
}

impl std::fmt::Debug for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.method, self.path)
    }
}

#[must_use]
pub fn all() -> Vec<Route> {
    let health = Route {
        method: "get",
        path: "/healthz",
        handler: get(health::check),
    };
    let groups = [
        admin::routes(),
        auth::routes(),
        users::routes(),
        destinations::routes(),
        money::routes(),
        notifications::routes(),
    ];
    std::iter::once(health)
        .chain(groups.into_iter().flatten())
        .collect()
}
