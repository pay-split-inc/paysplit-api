//! Every route in the API, in one list. A test checks it against `api/openapi.yaml`.

pub mod auth;
mod health;

use axum::routing::{MethodRouter, get, post};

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
    vec![
        Route {
            method: "get",
            path: "/healthz",
            handler: get(health::check),
        },
        Route {
            method: "post",
            path: "/v1/auth/sign-up",
            handler: post(auth::sign_up::sign_up),
        },
    ]
}
