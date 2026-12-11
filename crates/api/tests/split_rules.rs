mod common;

use axum::{Router, http::StatusCode};
use common::{User, app, check_request, check_response, send};
use infrastructure::postgres;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const ALL: &str = "/v1/split-rules";
const ONE: &str = "/v1/split-rules/{id}";
const ACTIVATE: &str = "/v1/split-rules/{id}/activate";
const PAUSE: &str = "/v1/split-rules/{id}/pause";

async fn start(pool: &PgPool) -> (Router, User) {
    postgres::migrate(pool).await.expect("migrations");
    let app = app(pool.clone());
    let user = User::new(&app, pool).await;
    (app, user)
}

/// As if everyone had passed KYC. Turning a rule on needs it.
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

async fn id(user: &User, path: &str, body: &Value) -> String {
    let (status, body) = user.call("POST", path, "", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("text").to_owned()
}

async fn wallet(user: &User, name: &str) -> String {
    let wallet = json!({ "name": name, "category": "rent" });
    id(user, "/v1/wallets", &wallet).await
}

/// 12.5% to a wallet.
fn rule(wallet: &str) -> Value {
    json!({
        "name": "Rent",
        "destination": { "type": "wallet", "id": wallet },
        "allocation": { "method": "percentage", "basis_points": 1250 },
        "priority": 3,
    })
}

#[sqlx::test(migrations = false)]
async fn a_rule_from_start_to_finish(pool: PgPool) {
    let (_, ada) = start(&pool).await;
    let pot = wallet(&ada, "House").await;
    check_request("post", ALL, &rule(&pot));
    let rule = id(&ada, ALL, &rule(&pot)).await;

    let (_, body) = ada.call("GET", ALL, "", None).await;
    let shown = &body["split_rules"][0];
    assert_eq!(shown["id"], rule);
    assert_eq!(shown["status"], "draft");
    assert_eq!(
        shown["destination"],
        json!({ "type": "wallet", "id": pot, "name": "House", "category": "rent" })
    );
    assert_eq!(
        shown["allocation"],
        json!({ "method": "percentage", "basis_points": 1250 })
    );

    let (status, body) = ada.call("POST", PAUSE, &rule, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "rule_not_active");
    approve_kyc(&pool).await;
    let (status, body) = ada.call("POST", ACTIVATE, &rule, None).await;
    assert_eq!(
        (status, &body["status"]),
        (StatusCode::OK, &json!("active"))
    );

    let new = json!({
        "name": "House rent",
        "allocation": { "method": "fixed", "amount_kobo": 5_000_000 },
        "priority": 1,
    });
    check_request("put", ONE, &new);
    let (status, body) = ada.call("PUT", ONE, &rule, Some(&new)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["allocation"], new["allocation"]);
    assert_eq!(body["status"], "active");

    let (status, body) = ada.call("POST", PAUSE, &rule, None).await;
    assert_eq!(
        (status, &body["status"]),
        (StatusCode::OK, &json!("paused"))
    );

    // Nothing can be left without a place to go.
    let (status, body) = ada.call("DELETE", "/v1/wallets/{id}", &pot, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "has_rule");

    let (status, _) = ada.call("DELETE", ONE, &rule, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = ada.call("GET", ONE, &rule, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ada.call("DELETE", "/v1/wallets/{id}", &pot, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = false)]
async fn a_rule_can_pay_a_beneficiary(pool: PgPool) {
    let (_, ada) = start(&pool).await;
    let mum: Uuid = sqlx::query_scalar(
        "INSERT INTO beneficiaries (user_id, name, category, bank_code, bank_name,
                                    account_number, account_name)
         SELECT id, 'Mum', 'family', '044', 'Access', '0690000031', 'Forrest' FROM users
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("added");
    let mum = mum.to_string();
    let mut rule = rule(&mum);
    rule["destination"]["type"] = json!("beneficiary");
    let rule = id(&ada, ALL, &rule).await;

    let (_, body) = ada.call("GET", ONE, &rule, None).await;
    assert_eq!(body["destination"]["name"], "Mum");
    let (status, body) = ada
        .call("DELETE", "/v1/beneficiaries/{id}", &mum, None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "has_rule");
}

#[sqlx::test(migrations = false)]
async fn other_peoples_rules_look_missing(pool: PgPool) {
    let (app, ada) = start(&pool).await;
    let obi = User::new(&app, &pool).await;
    let pot = wallet(&ada, "House").await;
    let hers = id(&ada, ALL, &rule(&pot)).await;

    let mut change = rule(&pot);
    change
        .as_object_mut()
        .expect("object")
        .remove("destination");
    for id in [&*hers, "not-an-id"] {
        for (method, path, body) in [
            ("GET", ONE, None),
            ("PUT", ONE, Some(&change)),
            ("DELETE", ONE, None),
            ("POST", ACTIVATE, None),
            ("POST", PAUSE, None),
        ] {
            let (status, _) = obi.call(method, path, id, body).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path} {id}");
        }
    }
    // Nor can he send his salary to her wallet.
    let (status, body) = obi.call("POST", ALL, "", Some(&rule(&pot))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["fields"][0]["field"], "destination");
}

#[sqlx::test(migrations = false)]
async fn strangers_are_kept_out(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool);
    for (method, path) in [
        ("POST", ALL),
        ("GET", ALL),
        ("GET", ONE),
        ("PUT", ONE),
        ("DELETE", ONE),
        ("POST", ACTIVATE),
        ("POST", PAUSE),
    ] {
        let (status, body) = send(app.clone(), method, path).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        check_response(&method.to_lowercase(), path, status, &body);
    }
}

#[sqlx::test(migrations = false)]
async fn bad_rules_are_refused(pool: PgPool) {
    let (_, ada) = start(&pool).await;
    let pot = wallet(&ada, "House").await;

    for (allocation, field) in [
        (
            json!({ "method": "fixed", "amount_kobo": 0 }),
            "amount_kobo",
        ),
        (
            json!({ "method": "percentage", "basis_points": 10_001 }),
            "basis_points",
        ),
    ] {
        let mut bad = rule(&pot);
        bad["name"] = json!("");
        bad["priority"] = json!(11);
        bad["allocation"] = allocation;
        let (status, body) = ada.call("POST", ALL, "", Some(&bad)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let fields = body["error"]["fields"].as_array().expect("fields");
        let names: Vec<_> = fields.iter().map(|field| &field["field"]).collect();
        assert_eq!(names, ["name", field, "priority"]);
    }

    for (part, wrong) in [
        ("allocation", json!({ "method": "all" })),
        (
            "allocation",
            json!({ "method": "fixed", "basis_points": 5 }),
        ),
        (
            "allocation",
            json!({ "method": "fixed", "amount_kobo": 5, "basis_points": 5 }),
        ),
        ("destination", json!({ "type": "wallet", "id": "x" })),
        ("destination", json!({ "type": "bank", "id": pot })),
        ("status", json!("active")),
    ] {
        let mut bad = rule(&pot);
        bad[part] = wrong;
        let (status, _) = ada.call("POST", ALL, "", Some(&bad)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }

    id(&ada, ALL, &rule(&pot)).await;
    let (status, body) = ada.call("POST", ALL, "", Some(&rule(&pot))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["fields"][0]["code"], "taken");
}
