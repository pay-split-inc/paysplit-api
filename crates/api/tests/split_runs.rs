mod common;

use std::time::Duration;

use application::salary::{CollectionAccount, Paid, SalaryAccounts};
use axum::http::StatusCode;
use common::{User, app};
use domain::{
    identity::UserId,
    shared::{amount::Amount, money::Money},
};
use infrastructure::{
    jobs::insert_only,
    postgres::{self, AppPool, SystemPool},
    salary::PostgresSalary,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const ALL: &str = "/v1/split-runs";
const ONE: &str = "/v1/split-runs/{id}";

async fn created(user: &User, path: &str, body: &Value) -> String {
    let (status, body) = user.call("POST", path, "", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("text").to_owned()
}

/// An active rule taking a fixed amount into a new wallet.
async fn wallet_rule(user: &User, name: &str, kobo: i64, priority: i64) {
    let wallet = created(
        user,
        "/v1/wallets",
        &json!({ "name": name, "category": "rent" }),
    )
    .await;
    let rule = json!({
        "name": name,
        "destination": { "type": "wallet", "id": wallet },
        "allocation": { "method": "fixed", "amount_kobo": kobo },
        "priority": priority,
    });
    let rule = created(user, "/v1/split-rules", &rule).await;
    let (status, body) = user
        .call("POST", "/v1/split-rules/{id}/activate", &rule, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// ₦2,500 arrives in the only user's salary account, as the payment checker would save it.
async fn salary_arrives(pool: &PgPool) {
    let user: Uuid = sqlx::query_scalar("SELECT id FROM users")
        .fetch_one(pool)
        .await
        .expect("one user");
    let user = UserId(user);
    let system = SystemPool::new(pool.clone());
    let jobs = insert_only(&system).expect("valid");
    let store = PostgresSalary::new(
        AppPool::new(pool.clone()),
        system,
        jobs,
        Duration::from_hours(1),
    );
    let account = CollectionAccount {
        account_number: "0067100155".to_owned(),
        bank_name: "Mock Bank".to_owned(),
    };
    store
        .save(user, &account, "account-1")
        .await
        .expect("saved");
    let amount = Amount::from_kobo(250_000).expect("valid");
    let (payment, _) = store.start_payment(user, amount).await.expect("started");
    let paid = Paid {
        provider_id: "10670223".to_owned(),
        amount: Money::from_kobo(250_000).expect("valid"),
        fee: Money::from_kobo(3_500).expect("valid"),
    };
    store.receive(payment.id, &paid).await.expect("received");
}

#[sqlx::test(migrations = false)]
async fn a_salary_split_shows_in_the_history_step_by_step(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    sqlx::query(
        "INSERT INTO identity_verifications
            (user_id, status, id_type, id_number, id_last4, approved_at)
         SELECT id, 'approved', 'bvn', '\\x00', '2222', now() FROM users",
    )
    .execute(&pool)
    .await
    .expect("approved");

    let (status, body) = ada.call("GET", ALL, "", None).await;
    assert_eq!(
        (status, body),
        (StatusCode::OK, json!({ "split_runs": [] }))
    );

    wallet_rule(&ada, "Rent", 30_000, 1).await;
    wallet_rule(&ada, "Trips", 900_000, 2).await;
    salary_arrives(&pool).await;

    let (status, body) = ada.call("GET", ALL, "", None).await;
    assert_eq!(status, StatusCode::OK);
    let run = &body["split_runs"][0];
    assert_eq!(
        (&run["trigger"], &run["status"]),
        (&json!("salary"), &json!("partially_completed"))
    );
    assert_eq!(
        [
            &run["base_kobo"],
            &run["remainder_kobo"],
            &run["to_wallets_kobo"],
            &run["on_the_way_kobo"]
        ],
        [&json!(250_000), &json!(220_000), &json!(30_000), &json!(0)]
    );

    let id = run["id"].as_str().expect("id");
    let (status, detail) = ada.call("GET", ONE, id, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&detail["run"], run);
    let steps: Vec<_> = detail["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .map(|step| {
            (
                step["rule_name"].clone(),
                step["status"].clone(),
                step["amount_kobo"].clone(),
                step["available_kobo"].clone(),
            )
        })
        .collect();
    assert_eq!(
        steps,
        [
            (
                json!("Rent"),
                json!("allocated"),
                json!(30_000),
                Value::Null
            ),
            (
                json!("Trips"),
                json!("insufficient_funds"),
                json!(0),
                json!(220_000)
            ),
        ]
    );

    // Nobody else's, and nothing made up.
    let obi = User::new(&app, &pool).await;
    let (status, body) = obi.call("GET", ALL, "", None).await;
    assert_eq!(
        (status, body),
        (StatusCode::OK, json!({ "split_runs": [] }))
    );
    let (status, _) = obi.call("GET", ONE, id, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ada
        .call("GET", ONE, &Uuid::new_v4().to_string(), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
