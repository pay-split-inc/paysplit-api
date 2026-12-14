mod common;

use std::time::Duration;

use application::salary::{CollectionAccount, Paid, SalaryAccounts};
use axum::http::StatusCode;
use common::{User, app_with, check_request};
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
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

const OVERVIEW: &str = "/v1/admin/overview";
const USERS: &str = "/v1/admin/users";
const ONE_USER: &str = "/v1/admin/users/{id}";
const PAY_IN: &str = "/v1/admin/users/{id}/test-payment";
const PAYMENTS: &str = "/v1/admin/salary-payments";
const AUDIT: &str = "/v1/admin/audit";

/// The newest user's id.
async fn newest(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("SELECT id FROM users ORDER BY created_at DESC LIMIT 1")
        .fetch_one(pool)
        .await
        .expect("a user")
}

/// KYC approved, a salary account, and ₦2,500 received.
async fn paid_customer(pool: &PgPool, id: Uuid) {
    sqlx::query(
        "INSERT INTO identity_verifications (user_id, status, id_type, id_number, id_last4, approved_at)
         VALUES ($1, 'approved', 'bvn', '\\x00', '2222', now())",
    )
    .bind(id)
    .execute(pool)
    .await
    .expect("approved");
    let system = SystemPool::new(pool.clone());
    let jobs = insert_only(&system).expect("valid");
    let store = PostgresSalary::new(
        AppPool::new(pool.clone()),
        system,
        jobs,
        Duration::from_hours(1),
    );
    let user = UserId(id);
    let account = CollectionAccount {
        account_number: "0067100155".to_owned(),
        bank_name: "Mock Bank".to_owned(),
    };
    store
        .save(user, &account, &format!("account-{id}"))
        .await
        .expect("saved");
    let amount = Amount::from_kobo(250_000).expect("valid");
    let (payment, _) = store.start_payment(user, amount).await.expect("started");
    let paid = Paid {
        provider_id: format!("flw-{id}"),
        amount: Money::from_kobo(250_000).expect("valid"),
        fee: Money::from_kobo(3_500).expect("valid"),
    };
    store.receive(payment.id, &paid).await.expect("received");
}

#[sqlx::test(migrations = false)]
async fn only_administrators_get_in_and_see_everything(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let flutterwave = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v3/virtual-account-numbers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "success",
            "data": { "account_number": "0067100155", "bank_name": "Mock Bank" },
        })))
        .mount(&flutterwave)
        .await;
    let app = app_with(
        pool.clone(),
        &[
            ("test_payments", json!(true)),
            ("flw_url", json!(flutterwave.uri())),
        ],
    );

    let ada = User::new(&app, &pool).await;
    let ada_id = newest(&pool).await;
    paid_customer(&pool, ada_id).await;
    let boss = User::new(&app, &pool).await;
    let boss_id = newest(&pool).await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE id = $1")
        .bind(boss_id)
        .execute(&pool)
        .await
        .expect("made admin");
    let obi = User::new(&app, &pool).await;
    let obi_id = newest(&pool).await;

    // A customer is turned away from every admin endpoint.
    for path in [OVERVIEW, USERS, PAYMENTS, AUDIT] {
        let (status, body) = ada.call("GET", path, "", None).await;
        assert_eq!(
            (status, &body["error"]["code"]),
            (StatusCode::FORBIDDEN, &json!("admin_only")),
            "{path}"
        );
    }
    let (_, me) = ada.call("GET", "/v1/me", "", None).await;
    assert_eq!(me["role"], "user");
    let (status, _) = obi.call("GET", ONE_USER, &ada_id.to_string(), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, me) = boss.call("GET", "/v1/me", "", None).await;
    assert_eq!(me["role"], "admin");

    let (status, overview) = boss.call("GET", OVERVIEW, "", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        overview,
        json!({ "users": 2, "verified": 1, "unverified": 1, "salary_received_kobo": 250_000 })
    );

    let (_, list) = boss.call("GET", USERS, "", None).await;
    assert_eq!(list["users"].as_array().expect("users").len(), 2);
    let ada_row = list["users"]
        .as_array()
        .expect("users")
        .iter()
        .find(|u| u["id"] == ada_id.to_string());
    let ada_row = ada_row.expect("listed");
    assert_eq!(
        (&ada_row["kyc_status"], &ada_row["eligible_for_pay_in"]),
        (&json!("approved"), &json!(true))
    );
    let (_, none) = boss
        .call("GET", &format!("{USERS}?search=nobody-here"), "", None)
        .await;
    assert_eq!(none, json!({ "users": [] }));
    let (status, _) = boss
        .call("GET", &format!("{USERS}?limit=5"), "", None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, detail) = boss.call("GET", ONE_USER, &ada_id.to_string(), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["salary_account"]["balance_kobo"], 250_000);
    assert_eq!(detail["salary_payments"][0]["status"], "received");
    assert_eq!(detail["verification"]["status"], "approved");
    let (status, _) = boss
        .call("GET", ONE_USER, &Uuid::new_v4().to_string(), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, payments) = boss
        .call("GET", &format!("{PAYMENTS}?status=received"), "", None)
        .await;
    assert_eq!(
        payments["salary_payments"][0]["provider_reference"],
        format!("flw-{ada_id}")
    );
    let (status, _) = boss
        .call("GET", &format!("{PAYMENTS}?status=lost"), "", None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Paying in: only an eligible user, and it's recorded.
    let pay = json!({ "amount_kobo": 100_000 });
    check_request("post", PAY_IN, &pay);
    let (status, body) = boss
        .call("POST", PAY_IN, &obi_id.to_string(), Some(&pay))
        .await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (StatusCode::CONFLICT, &json!("not_eligible"))
    );
    let (status, payment) = boss
        .call("POST", PAY_IN, &ada_id.to_string(), Some(&pay))
        .await;
    assert_eq!(
        (status, &payment["status"]),
        (StatusCode::ACCEPTED, &json!("pending"))
    );
    let (status, _) = ada
        .call("POST", PAY_IN, &ada_id.to_string(), Some(&pay))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (_, audit) = boss
        .call("GET", &format!("{AUDIT}?event=admin_viewed_user"), "", None)
        .await;
    let viewed = &audit["events"][0];
    assert_eq!(viewed["actor_type"], "admin");
    assert_eq!(viewed["subject_email"], detail["user"]["email"]);
    assert!(
        viewed["actor_email"]
            .as_str()
            .is_some_and(|email| email.contains('@'))
    );
    let (_, audit) = boss
        .call(
            "GET",
            &format!("{AUDIT}?event=admin_test_payment"),
            "",
            None,
        )
        .await;
    assert_eq!(audit["events"].as_array().expect("events").len(), 1);

    // The customer can see an administrator looked at their account.
    let (_, activity) = ada.call("GET", "/v1/me/activity", "", None).await;
    let kinds: Vec<&Value> = activity["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|e| &e["event"])
        .collect();
    assert!(kinds.contains(&&json!("admin_viewed_user")), "{kinds:?}");

    let run = detail["split_runs"]
        .as_array()
        .expect("runs")
        .first()
        .cloned();
    assert_eq!(run, None, "no rules, so no split");
}
