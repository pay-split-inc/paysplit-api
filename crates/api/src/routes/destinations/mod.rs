//! Where money can go: wallets, and beneficiaries' bank accounts.

mod banks;
pub(crate) mod beneficiaries;
pub(crate) mod wallets;

use axum::routing::{delete, get, post, put};

use super::Route;

pub(super) fn routes() -> Vec<Route> {
    vec![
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
            method: "post",
            path: "/v1/wallets/{id}/withdraw",
            handler: post(wallets::withdraw),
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
    ]
}
