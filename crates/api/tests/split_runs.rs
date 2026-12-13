mod common;

use std::time::Duration;

use application::salary::{CollectionAccount, Paid, SalaryAccounts};
use axum::http::StatusCode;
use common::{User, app, check_request};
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
const PREVIEW: &str = "/v1/split-runs/preview";
const WITHDRAW: &str = "/v1/wallets/{id}/withdraw";
const ONE_TX: &str = "/v1/transactions/{id}";
const PAY_DAY: &str = "/v1/salary-account/pay-day";
const HISTORY: &str = "/v1/split-rules/{id}/history";

async fn created(user: &User, path: &str, body: &Value) -> String {
    let (status, body) = user.call("POST", path, "", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("text").to_owned()
}

/// An active rule taking a fixed amount into a new wallet. Its id.
async fn wallet_rule(user: &User, name: &str, kobo: i64, priority: i64) -> String {
    let allocation = json!({ "method": "fixed", "amount_kobo": kobo });
    allocated_rule(user, name, allocation, priority).await
}

/// An active rule sending `allocation` into a new wallet. Its id.
async fn allocated_rule(user: &User, name: &str, allocation: Value, priority: i64) -> String {
    let wallet = json!({ "name": name, "category": "rent" });
    let wallet = created(user, "/v1/wallets", &wallet).await;
    let rule = json!({
        "name": name,
        "destination": { "type": "wallet", "id": wallet },
        "allocation": allocation,
        "priority": priority,
    });
    let rule = created(user, "/v1/split-rules", &rule).await;
    let (status, body) = user
        .call("POST", "/v1/split-rules/{id}/activate", &rule, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    rule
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

async fn approve_kyc(pool: &PgPool) {
    sqlx::query(
        "INSERT INTO identity_verifications
            (user_id, status, id_type, id_number, id_last4, approved_at)
         SELECT id, 'approved', 'bvn', '\\x00', '2222', now() FROM users",
    )
    .execute(pool)
    .await
    .expect("approved");
}

fn amounts(steps: &Value) -> Vec<(Value, Value, Value)> {
    let steps = steps.as_array().expect("steps").iter();
    let step = |step: &Value| {
        (
            step["rule_name"].clone(),
            step["status"].clone(),
            step["amount_kobo"].clone(),
        )
    };
    steps.map(step).collect()
}

#[sqlx::test(migrations = false)]
async fn a_salary_split_shows_in_the_history_step_by_step(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    approve_kyc(&pool).await;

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

#[sqlx::test(migrations = false)]
async fn run_now_splits_what_is_left_only_as_previewed(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    approve_kyc(&pool).await;

    let (status, body) = ada.call("GET", PREVIEW, "", None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "salary_account_first");

    let rent = wallet_rule(&ada, "Rent", 30_000, 1).await;
    let tenth = json!({ "method": "percentage", "basis_points": 1_000 });
    let savings = allocated_rule(&ada, "Savings", tenth, 2).await;
    // ₦2,500: ₦300 to rent and ₦250 to savings at once; ₦1,950 stays.
    salary_arrives(&pool).await;

    let (status, preview) = ada.call("GET", PREVIEW, "", None).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        (&preview["available_kobo"], &preview["remainder_kobo"]),
        (&json!(195_000), &json!(145_500))
    );
    assert_eq!(
        amounts(&preview["steps"]),
        [
            (json!("Rent"), json!("allocated"), json!(30_000)),
            (json!("Savings"), json!("allocated"), json!(19_500)),
        ]
    );
    // Previewing moved nothing.
    let (_, again) = ada.call("GET", PREVIEW, "", None).await;
    assert_eq!(again, preview);

    for bad in [
        json!({ "expected_available_kobo": 0 }),
        json!({ "expected_available_kobo": -5 }),
    ] {
        let (status, _) = ada.call("POST", ALL, "", Some(&bad)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let stale = json!({ "expected_available_kobo": 195_001 });
    let (status, body) = ada.call("POST", ALL, "", Some(&stale)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "balance_changed");

    let agreed = json!({ "expected_available_kobo": 195_000 });
    check_request("post", ALL, &agreed);
    let (status, done) = ada.call("POST", ALL, "", Some(&agreed)).await;
    assert_eq!(status, StatusCode::CREATED, "{done}");
    assert_eq!(
        (
            &done["run"]["trigger"],
            &done["run"]["status"],
            &done["run"]["remainder_kobo"]
        ),
        (&json!("manual"), &json!("successful"), &json!(145_500))
    );
    assert_eq!(amounts(&done["steps"]), amounts(&preview["steps"]));

    // The same preview again would split the same money twice, so it's refused.
    let (status, body) = ada.call("POST", ALL, "", Some(&agreed)).await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (StatusCode::CONFLICT, &json!("balance_changed"))
    );
    let (_, list) = ada.call("GET", ALL, "", None).await;
    assert_eq!(list["split_runs"].as_array().expect("runs").len(), 2);

    for rule in [rent, savings] {
        ada.call("POST", "/v1/split-rules/{id}/pause", &rule, None)
            .await;
    }
    let (status, body) = ada.call("GET", PREVIEW, "", None).await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (StatusCode::CONFLICT, &json!("no_active_rules"))
    );
}

#[sqlx::test(migrations = false)]
async fn the_money_history_lists_each_movement(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    approve_kyc(&pool).await;
    let (status, body) = ada.call("GET", "/v1/transactions", "", None).await;
    assert_eq!(
        (status, body),
        (StatusCode::OK, json!({ "transactions": [] }))
    );

    wallet_rule(&ada, "Rent", 30_000, 1).await;
    salary_arrives(&pool).await;

    let (status, body) = ada.call("GET", "/v1/transactions", "", None).await;
    assert_eq!(status, StatusCode::OK);
    let shown: Vec<_> = body["transactions"]
        .as_array()
        .expect("list")
        .iter()
        .map(|row| {
            (
                row["kind"].clone(),
                row["amount_kobo"].clone(),
                row["wallet_name"].clone(),
            )
        })
        .collect();
    // Saved in one transaction, so at the same moment: compared in a fixed order. The fee
    // the provider kept is ours, so the whole salary arrived.
    let mut shown = shown;
    shown.sort_by_key(|row| row.0.to_string());
    assert_eq!(
        shown,
        [
            (json!("salary_received"), json!(250_000), Value::Null),
            (json!("wallet_allocation"), json!(30_000), json!("Rent")),
        ]
    );

    let obi = User::new(&app, &pool).await;
    let (_, body) = obi.call("GET", "/v1/transactions", "", None).await;
    assert_eq!(body, json!({ "transactions": [] }));
}

#[sqlx::test(migrations = false)]
async fn a_statement_downloads_as_csv(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    approve_kyc(&pool).await;
    wallet_rule(&ada, "=Rent, House", 30_000, 1).await;
    salary_arrives(&pool).await;

    let response = ada.get_raw("/v1/transactions/export").await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers().clone();
    assert_eq!(headers["content-type"], "text/csv; charset=utf-8");
    assert_eq!(
        headers["content-disposition"],
        "attachment; filename=\"paysplit-statement-start-to-today.csv\""
    );
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let text = String::from_utf8(body.to_vec()).expect("UTF-8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "date,type,description,amount_ngn,transaction_id");
    let mut rows: Vec<Vec<&str>> = lines[1..]
        .iter()
        .map(|line| line.splitn(4, ',').take(3).collect())
        .collect();
    rows.sort();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| row[1] == "salary_received" && row[2] == "Salary received")
    );
    // A name with a comma is quoted. It's inside the description, so it can't start a
    // formula.
    assert!(
        text.contains(",wallet_allocation,\"To =Rent, House\",300.00,"),
        "{text}"
    );

    // Days before anything happened: just the heading.
    let empty = ada
        .get_raw("/v1/transactions/export?from=2020-01-01&to=2020-01-31")
        .await;
    let body = axum::body::to_bytes(empty.into_body(), usize::MAX)
        .await
        .expect("body");
    assert_eq!(
        &body[..],
        b"date,type,description,amount_ngn,transaction_id\r\n"
    );

    for bad in ["?from=2026-12-31&to=2026-12-01", "?from=today", "?limit=5"] {
        let response = ada.get_raw(&format!("/v1/transactions/export{bad}")).await;
        let (status, body) = common::read(response).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        common::check_response("get", "/v1/transactions/export", status, &body);
    }
}

#[sqlx::test(migrations = false)]
async fn money_moves_back_from_a_wallet_once_per_request(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    approve_kyc(&pool).await;
    wallet_rule(&ada, "Rent", 30_000, 1).await;
    salary_arrives(&pool).await;
    let (_, wallets) = ada.call("GET", "/v1/wallets", "", None).await;
    let wallet = wallets["wallets"][0]["id"].as_str().expect("id").to_owned();

    let request = json!({ "amount_kobo": 10_000, "request_id": Uuid::new_v4() });
    check_request("post", WITHDRAW, &request);
    for _ in 0..2 {
        let (status, body) = ada.call("POST", WITHDRAW, &wallet, Some(&request)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["balance_kobo"], 20_000);
    }
    let (_, account) = ada.call("GET", "/v1/salary-account", "", None).await;
    assert_eq!(account["balance_kobo"], 230_000);

    let changed = json!({ "amount_kobo": 5_000, "request_id": request["request_id"] });
    let (status, body) = ada.call("POST", WITHDRAW, &wallet, Some(&changed)).await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (StatusCode::CONFLICT, &json!("request_reused"))
    );
    let too_much = json!({ "amount_kobo": 20_001, "request_id": Uuid::new_v4() });
    let (status, body) = ada.call("POST", WITHDRAW, &wallet, Some(&too_much)).await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (StatusCode::CONFLICT, &json!("not_enough_money"))
    );
    let zero = json!({ "amount_kobo": 0, "request_id": Uuid::new_v4() });
    let (status, _) = ada.call("POST", WITHDRAW, &wallet, Some(&zero)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let obi = User::new(&app, &pool).await;
    let (status, _) = obi.call("POST", WITHDRAW, &wallet, Some(&too_much)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, history) = ada.call("GET", "/v1/transactions", "", None).await;
    assert_eq!(history["transactions"][0]["kind"], "wallet_return");
    assert_eq!(history["transactions"][0]["wallet_name"], "Rent");
}

#[sqlx::test(migrations = false)]
async fn a_transaction_opens_as_a_receipt(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    approve_kyc(&pool).await;
    wallet_rule(&ada, "Rent", 30_000, 1).await;
    salary_arrives(&pool).await;
    let (_, list) = ada.call("GET", "/v1/transactions", "", None).await;
    let rows = list["transactions"].as_array().expect("rows").clone();
    let id = |kind: &str| {
        let row = rows.iter().find(|row| row["kind"] == kind).expect("there");
        row["id"].as_str().expect("id").to_owned()
    };

    let (status, salary) = ada.call("GET", ONE_TX, &id("salary_received"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(salary["reference"], "salary:flw:10670223");
    assert_eq!(salary["provider_reference"], "10670223");
    assert_eq!(salary["run_id"], Value::Null);

    let (status, rent) = ada
        .call("GET", ONE_TX, &id("wallet_allocation"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rent["rule_name"], "Rent");
    assert_eq!(rent["transaction"]["amount_kobo"], 30_000);
    let (_, runs) = ada.call("GET", ALL, "", None).await;
    assert_eq!(rent["run_id"], runs["split_runs"][0]["id"]);

    let obi = User::new(&app, &pool).await;
    let (status, _) = obi
        .call("GET", ONE_TX, &id("wallet_allocation"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = false)]
async fn a_pay_day_shows_when_the_next_salary_is_expected(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    let day = |day: Value| json!({ "day": day });

    let (status, _) = ada.call("PUT", PAY_DAY, "", Some(&day(json!(25)))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    approve_kyc(&pool).await;
    salary_arrives(&pool).await;
    let (_, account) = ada.call("GET", "/v1/salary-account", "", None).await;
    assert_eq!(
        (&account["expected_pay_day"], &account["next_pay_date"]),
        (&Value::Null, &Value::Null)
    );

    check_request("put", PAY_DAY, &day(json!(25)));
    let (status, account) = ada.call("PUT", PAY_DAY, "", Some(&day(json!(25)))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(account["expected_pay_day"], 25);
    let next = account["next_pay_date"].as_str().expect("a date");
    assert!(next.len() == 10 && next.ends_with("-25"), "{next}");

    for bad in [json!(0), json!(32)] {
        let (status, _) = ada.call("PUT", PAY_DAY, "", Some(&day(bad))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let (status, account) = ada.call("PUT", PAY_DAY, "", Some(&day(Value::Null))).await;
    assert_eq!(
        (status, &account["expected_pay_day"]),
        (StatusCode::OK, &Value::Null)
    );
}

#[sqlx::test(migrations = false)]
async fn the_chart_gets_each_days_flows(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    approve_kyc(&pool).await;
    wallet_rule(&ada, "Rent", 30_000, 1).await;
    salary_arrives(&pool).await;

    let (status, flow) = ada
        .call(
            "GET",
            "/v1/cash-flow?from=2000-01-01&to=2000-12-31",
            "",
            None,
        )
        .await;
    assert_eq!((status, flow), (StatusCode::OK, json!({ "days": [] })));

    let today: String =
        sqlx::query_scalar("SELECT ((now() AT TIME ZONE 'Africa/Lagos')::date)::text")
            .fetch_one(&pool)
            .await
            .expect("today");
    let (status, flow) = ada
        .call(
            "GET",
            &format!("/v1/cash-flow?from={today}&to={today}"),
            "",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        flow["days"],
        json!([{ "date": today, "received_kobo": 250_000, "to_wallets_kobo": 30_000,
                 "to_beneficiaries_kobo": 0 }])
    );

    for bad in [
        "",
        "?from=2026-01-01",
        "?from=2025-01-01&to=2026-12-31",
        "?from=x&to=y",
    ] {
        let (status, _) = ada
            .call("GET", &format!("/v1/cash-flow{bad}"), "", None)
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
}

#[sqlx::test(migrations = false)]
async fn a_rule_keeps_its_history_after_it_is_deleted(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    approve_kyc(&pool).await;
    let rent = wallet_rule(&ada, "Rent", 30_000, 1).await;
    let trips = wallet_rule(&ada, "Trips", 900_000, 2).await;
    salary_arrives(&pool).await;

    let (status, body) = ada.call("GET", HISTORY, &trips, None).await;
    assert_eq!(status, StatusCode::OK);
    let step = &body["steps"][0];
    assert_eq!(
        (
            &step["status"],
            &step["amount_kobo"],
            &step["available_kobo"],
            &step["trigger"]
        ),
        (
            &json!("insufficient_funds"),
            &json!(0),
            &json!(220_000),
            &json!("salary")
        )
    );

    ada.call("POST", "/v1/split-rules/{id}/pause", &rent, None)
        .await;
    let (status, _) = ada
        .call("DELETE", "/v1/split-rules/{id}", &rent, None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = ada.call("GET", HISTORY, &rent, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["steps"][0]["amount_kobo"], 30_000);

    let obi = User::new(&app, &pool).await;
    let (status, _) = obi.call("GET", HISTORY, &rent, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = false)]
async fn a_split_leaves_a_notification_and_an_email_to_send(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone());
    let ada = User::new(&app, &pool).await;
    approve_kyc(&pool).await;
    wallet_rule(&ada, "Rent", 30_000, 1).await;
    wallet_rule(&ada, "=Trips", 900_000, 2).await;
    salary_arrives(&pool).await;

    let (status, inbox) = ada.call("GET", "/v1/notifications", "", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(inbox["unread_count"], 1);
    let note = &inbox["notifications"][0];
    assert_eq!(
        (&note["kind"], &note["title"]),
        (&json!("salary_split"), &json!("Your salary was split"))
    );
    let body = note["body"].as_str().expect("text");
    assert!(body.starts_with("₦2,500.00 arrived"), "{body}");
    assert!(body.ends_with("Skipped: =Trips."), "{body}");

    // The email names nothing the user typed.
    let email: String = sqlx::query_scalar("SELECT email_body FROM notifications")
        .fetch_one(&pool)
        .await
        .expect("one");
    assert!(
        email.ends_with("1 rule was skipped.") && !email.contains("Trips"),
        "{email}"
    );
    let jobs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM river_job WHERE kind = 'send_notification_email'")
            .fetch_one(&pool)
            .await
            .expect("counted");
    assert_eq!(jobs, 1);

    for _ in 0..2 {
        let (status, _) = ada.call("POST", "/v1/notifications/read", "", None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let (_, inbox) = ada.call("GET", "/v1/notifications", "", None).await;
    assert_eq!(inbox["unread_count"], 0);
    let obi = User::new(&app, &pool).await;
    let (_, theirs) = obi.call("GET", "/v1/notifications", "", None).await;
    assert_eq!(theirs, json!({ "unread_count": 0, "notifications": [] }));
}
