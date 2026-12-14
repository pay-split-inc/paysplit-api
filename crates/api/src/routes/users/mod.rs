//! The signed-in user: their details and their KYC.

mod me;
pub mod verification;

use axum::routing::{get, post, put};

use super::Route;

pub(super) fn routes() -> Vec<Route> {
    vec![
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
            path: "/v1/me/activity",
            handler: get(me::activity),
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
    ]
}
