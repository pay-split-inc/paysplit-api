//! Money coming in, and how it's split.

pub(crate) mod salary;
pub(crate) mod split_rules;
pub(crate) mod split_runs;
mod transactions;

use axum::routing::{delete, get, post, put};

use super::Route;

pub(super) fn routes() -> Vec<Route> {
    [salary(), split_rules(), split_runs(), transactions()]
        .into_iter()
        .flatten()
        .collect()
}

/// The salary account, and money paid into it.
fn salary() -> Vec<Route> {
    vec![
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
            method: "put",
            path: "/v1/salary-account/pay-day",
            handler: put(salary::set_pay_day),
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
    ]
}

/// Rules for sharing out a salary.
fn split_rules() -> Vec<Route> {
    vec![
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
        Route {
            method: "get",
            path: "/v1/split-rules/{id}/history",
            handler: get(split_runs::rule_history),
        },
    ]
}

/// Splits that were carried out, and Run now.
fn split_runs() -> Vec<Route> {
    vec![
        Route {
            method: "get",
            path: "/v1/split-runs",
            handler: get(split_runs::list),
        },
        Route {
            method: "post",
            path: "/v1/split-runs",
            handler: post(split_runs::run_now),
        },
        Route {
            method: "get",
            path: "/v1/split-runs/preview",
            handler: get(split_runs::preview),
        },
        Route {
            method: "get",
            path: "/v1/split-runs/{id}",
            handler: get(split_runs::find),
        },
    ]
}

/// The money's history.
fn transactions() -> Vec<Route> {
    vec![
        Route {
            method: "get",
            path: "/v1/transactions",
            handler: get(transactions::list),
        },
        Route {
            method: "get",
            path: "/v1/transactions/export",
            handler: get(transactions::export),
        },
        Route {
            method: "get",
            path: "/v1/transactions/{id}",
            handler: get(transactions::find),
        },
        Route {
            method: "get",
            path: "/v1/cash-flow",
            handler: get(transactions::cash_flow),
        },
    ]
}
