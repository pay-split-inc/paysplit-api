mod common;

use axum::{Router, http::StatusCode};
use common::{User, app, app_with, check_request, check_response, send};
use infrastructure::postgres;
use serde_json::{Value, json};
use sqlx::PgPool;

const ALL: &str = "/v1/wallets";
const ONE: &str = "/v1/wallets/{id}";

async fn start(pool: &PgPool) -> (Router, User) {
    postgres::migrate(pool).await.expect("migrations");
    let app = app(pool.clone());
    let user = User::new(&app, pool).await;
    (app, user)
}

fn rent() -> Value {
    json!({ "name": "House rent", "category": "rent", "target_kobo": 120_000_000 })
}

async fn create(user: &User, wallet: &Value) -> String {
    let (status, body) = user.call("POST", ALL, "", Some(wallet)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("text").to_owned()
}

#[sqlx::test(migrations = false)]
async fn a_wallet_from_start_to_finish(pool: PgPool) {
    let (_, ada) = start(&pool).await;
    check_request("post", ALL, &rent());
    let id = create(&ada, &rent()).await;

    let (status, body) = ada.call("GET", ALL, "", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["wallets"][0]["id"], id);
    assert_eq!(body["wallets"][0]["balance_kobo"], 0);
    assert_eq!(body["wallets"][0]["target_kobo"], 120_000_000);

    // Leaving the target out removes it.
    let new = json!({ "name": "Savings", "category": "savings", "description": " Rainy day " });
    check_request("put", ONE, &new);
    let (status, body) = ada.call("PUT", ONE, &id, Some(&new)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["target_kobo"], Value::Null);

    let (status, body) = ada.call("GET", ONE, &id, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "Savings");
    assert_eq!(body["description"], "Rainy day");
    assert_eq!(body["total_in_kobo"], 0);

    let (status, _) = ada.call("DELETE", ONE, &id, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = ada.call("DELETE", ONE, &id, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, body) = ada.call("GET", ALL, "", None).await;
    assert_eq!(body["wallets"], json!([]));
}

#[sqlx::test(migrations = false)]
async fn other_peoples_wallets_look_missing(pool: PgPool) {
    let (app, ada) = start(&pool).await;
    let obi = User::new(&app, &pool).await;
    let hers = create(&ada, &rent()).await;

    for id in [&*hers, "not-an-id", "00000000-0000-0000-0000-000000000000"] {
        for (method, body) in [("GET", None), ("PUT", Some(rent())), ("DELETE", None)] {
            let (status, _) = obi.call(method, ONE, id, body.as_ref()).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {id}");
        }
    }
    let (_, body) = obi.call("GET", ALL, "", None).await;
    assert_eq!(body["wallets"], json!([]));
}

#[sqlx::test(migrations = false)]
async fn strangers_are_kept_out(pool: PgPool) {
    let (app, _) = start(&pool).await;
    for (method, path) in [
        ("POST", ALL),
        ("GET", ALL),
        ("GET", ONE),
        ("PUT", ONE),
        ("DELETE", ONE),
    ] {
        let (status, body) = send(app.clone(), method, path).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        check_response(&method.to_lowercase(), path, status, &body);
    }
}

#[sqlx::test(migrations = false)]
async fn bad_details_are_refused_together(pool: PgPool) {
    let (_, ada) = start(&pool).await;
    let id = create(&ada, &rent()).await;
    let bad = json!({
        "name": " ",
        "category": "food",
        "target_kobo": 0,
        "description": "x".repeat(201),
    });

    for (method, path) in [("POST", ALL), ("PUT", ONE)] {
        let (status, body) = ada.call(method, path, &id, Some(&bad)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let fields = body["error"]["fields"].as_array().expect("fields");
        let names: Vec<_> = fields.iter().map(|field| &field["field"]).collect();
        assert_eq!(names, ["name", "category", "target_kobo", "description"]);

        for wrong in [
            json!({ "name": "No category" }),
            json!({ "name": "x", "category": "rent", "balance_kobo": 5 }),
            json!({ "name": "x", "category": "rent", "target_kobo": 1.5 }),
        ] {
            let (status, _) = ada.call(method, path, &id, Some(&wrong)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
        }
    }
}

#[sqlx::test(migrations = false)]
async fn names_and_numbers_of_wallets_are_limited(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app_with(pool.clone(), &[("max_wallets", json!(1))]);
    let ada = User::new(&app, &pool).await;
    create(&ada, &rent()).await;

    let more = json!({ "name": "More", "category": "other" });
    let (status, body) = ada.call("POST", ALL, "", Some(&more)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "limit_reached");

    let app = common::app(pool.clone());
    let ada = User::new(&app, &pool).await;
    create(&ada, &rent()).await;
    let (status, body) = ada.call("POST", ALL, "", Some(&rent())).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["fields"][0]["code"], "taken");
}

#[sqlx::test(migrations = false)]
async fn money_is_not_thrown_away(pool: PgPool) {
    let (_, ada) = start(&pool).await;
    let id = create(&ada, &rent()).await;
    sqlx::query(
        "WITH t AS (
            INSERT INTO ledger_transactions (user_id, kind, reference, entry_count)
            SELECT user_id, 'salary_received', 'test', 2 FROM wallets RETURNING id
         )
         INSERT INTO ledger_entries
         SELECT t.id, a.id, CASE a.kind WHEN 'wallet' THEN 'credit' ELSE 'debit' END, 500
         FROM t, ledger_accounts a WHERE a.kind IN ('wallet', 'provider')",
    )
    .execute(&pool)
    .await
    .expect("paid in");

    let (status, body) = ada.call("DELETE", ONE, &id, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "wallet_not_empty");
    let (_, body) = ada.call("GET", ONE, &id, None).await;
    assert_eq!(body["balance_kobo"], 500);
    assert_eq!(body["recent"][0]["direction"], "in");
}
