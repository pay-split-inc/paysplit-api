//! Every route in the API, in one list. A test checks it against `api/openapi.yaml`.

pub mod auth;
mod banks;
mod beneficiaries;
mod health;
mod me;
mod salary;
mod split_rules;
pub mod verification;
mod wallets;

use axum::routing::{MethodRouter, delete, get, post, put};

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
#[expect(clippy::too_many_lines, reason = "it's a list")]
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
        Route {
            method: "post",
            path: "/v1/auth/verify-email",
            handler: post(auth::verify_email::verify_email),
        },
        Route {
            method: "post",
            path: "/v1/auth/resend-code",
            handler: post(auth::resend_code::resend_code),
        },
        Route {
            method: "post",
            path: "/v1/auth/login",
            handler: post(auth::log_in::log_in),
        },
        Route {
            method: "post",
            path: "/v1/auth/refresh",
            handler: post(auth::refresh::refresh),
        },
        Route {
            method: "post",
            path: "/v1/auth/logout",
            handler: post(auth::log_out::log_out),
        },
        Route {
            method: "get",
            path: "/v1/me",
            handler: get(me::me),
        },
        Route {
            method: "put",
            path: "/v1/me/profile",
            handler: put(me::set_contact),
        },
        Route {
            method: "get",
            path: "/v1/verification",
            handler: get(verification::status),
        },
        Route {
            method: "post",
            path: "/v1/verification/identity",
            handler: post(verification::identity),
        },
        Route {
            method: "post",
            path: "/v1/verification/selfie",
            handler: post(verification::selfie),
        },
        Route {
            method: "post",
            path: "/v1/wallets",
            handler: post(wallets::create),
        },
        Route {
            method: "get",
            path: "/v1/wallets",
            handler: get(wallets::list),
        },
        Route {
            method: "get",
            path: "/v1/wallets/{id}",
            handler: get(wallets::find),
        },
        Route {
            method: "put",
            path: "/v1/wallets/{id}",
            handler: put(wallets::update),
        },
        Route {
            method: "delete",
            path: "/v1/wallets/{id}",
            handler: delete(wallets::remove),
        },
        Route {
            method: "get",
            path: "/v1/banks",
            handler: get(banks::list),
        },
        Route {
            method: "post",
            path: "/v1/banks/lookup",
            handler: post(banks::lookup),
        },
        Route {
            method: "post",
            path: "/v1/beneficiaries",
            handler: post(beneficiaries::create),
        },
        Route {
            method: "get",
            path: "/v1/beneficiaries",
            handler: get(beneficiaries::list),
        },
        Route {
            method: "get",
            path: "/v1/beneficiaries/{id}",
            handler: get(beneficiaries::find),
        },
        Route {
            method: "put",
            path: "/v1/beneficiaries/{id}",
            handler: put(beneficiaries::update),
        },
        Route {
            method: "delete",
            path: "/v1/beneficiaries/{id}",
            handler: delete(beneficiaries::remove),
        },
        Route {
            method: "get",
            path: "/v1/salary-account",
            handler: get(salary::find),
        },
        Route {
            method: "post",
            path: "/v1/salary-account",
            handler: post(salary::open),
        },
        Route {
            method: "get",
            path: "/v1/salary-payments",
            handler: get(salary::payments),
        },
        Route {
            method: "post",
            path: "/v1/salary-payments/test",
            handler: post(salary::test_payment),
        },
        Route {
            method: "post",
            path: "/v1/split-rules",
            handler: post(split_rules::create),
        },
        Route {
            method: "get",
            path: "/v1/split-rules",
            handler: get(split_rules::list),
        },
        Route {
            method: "get",
            path: "/v1/split-rules/{id}",
            handler: get(split_rules::find),
        },
        Route {
            method: "put",
            path: "/v1/split-rules/{id}",
            handler: put(split_rules::update),
        },
        Route {
            method: "delete",
            path: "/v1/split-rules/{id}",
            handler: delete(split_rules::remove),
        },
        Route {
            method: "post",
            path: "/v1/split-rules/{id}/activate",
            handler: post(split_rules::activate),
        },
        Route {
            method: "post",
            path: "/v1/split-rules/{id}/pause",
            handler: post(split_rules::pause),
        },
    ]
}
