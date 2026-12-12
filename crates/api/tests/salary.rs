mod common;

use axum::{Router, http::StatusCode};
use base64::{Engine, engine::general_purpose::STANDARD};
use common::{User, app_with, check_request};
use infrastructure::postgres;
use serde_json::{Value, json};
use sqlx::PgPool;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_partial_json, method, path, query_param},
};

const ACCOUNT: &str = "/v1/salary-account";
const PAYMENTS: &str = "/v1/salary-payments";
const TEST_PAYMENT: &str = "/v1/salary-payments/test";

/// A pretend Dojah, which knows one BVN and one NIN and passes every selfie, and a
/// pretend Flutterwave, on one server.
async fn providers() -> MockServer {
    let server = MockServer::start().await;
    let person = json!({ "entity": { "first_name": "ADA", "last_name": "OBI" } });
    for (lookup, param, number) in [
        ("/api/v1/kyc/bvn/full", "bvn", "22222222222"),
        ("/api/v1/kyc/nin", "nin", "70123456789"),
    ] {
        Mock::given(path(lookup))
            .and(query_param(param, number))
            .respond_with(ResponseTemplate::new(200).set_body_json(&person))
            .mount(&server)
            .await;
    }
    let live = json!({ "entity": { "liveness": { "liveness_check": true } } });
    Mock::given(path("/api/v1/ml/liveness"))
        .respond_with(ResponseTemplate::new(200).set_body_json(live))
        .mount(&server)
        .await;
    let matches = json!({ "entity": { "selfie_verification": { "match": true } } });
    for verify in ["/api/v1/kyc/bvn/verify", "/api/v1/kyc/nin/verify"] {
        Mock::given(path(verify))
            .respond_with(ResponseTemplate::new(200).set_body_json(&matches))
            .mount(&server)
            .await;
    }
    server
}

/// Flutterwave opens accounts, once each, when asked with this body.
async fn opens_account(server: &MockServer, body: Value, times: u64) {
    Mock::given(method("POST"))
        .and(path("/v3/virtual-account-numbers"))
        .and(body_partial_json(body))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "success",
            "data": { "account_number": "0067100155", "bank_name": "Mock Bank" },
        })))
        .expect(times)
        .mount(server)
        .await;
}

async fn start(pool: &PgPool, server: &MockServer, changes: &[(&str, Value)]) -> (Router, User) {
    postgres::migrate(pool).await.expect("migrations");
    let urls = [
        ("dojah_url", json!(server.uri())),
        ("flw_url", json!(server.uri())),
    ];
    let app = app_with(pool.clone(), &[&urls[..], changes].concat());
    let user = User::new(&app, pool).await;
    (app, user)
}

/// Through KYC with a BVN or a NIN.
async fn verify(user: &User, id_type: &str, number: &str) {
    let contact = json!({ "country": "NG", "phone": "08034567890" });
    let (status, _) = user.call("PUT", "/v1/me/profile", "", Some(&contact)).await;
    assert_eq!(status, StatusCode::OK);
    let id = json!({ "id_type": id_type, "number": number });
    let (status, body) = user
        .call("POST", "/v1/verification/identity", "", Some(&id))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let photo = STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0, 7, 7, 7, 7]);
    let selfie = json!({ "image": photo });
    let (_, body) = user
        .call("POST", "/v1/verification/selfie", "", Some(&selfie))
        .await;
    assert_eq!(body["status"], "approved", "{body}");
}

#[sqlx::test(migrations = false)]
async fn a_verified_user_gets_one_account_with_their_bvn(pool: PgPool) {
    let server = providers().await;
    let (_, ada) = start(&pool, &server, &[]).await;
    opens_account(
        &server,
        json!({ "is_permanent": true, "bvn": "22222222222" }),
        1,
    )
    .await;

    let (status, _) = ada.call("GET", ACCOUNT, "", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    check_request("post", ACCOUNT, &json!({}));
    let (status, body) = ada.call("POST", ACCOUNT, "", Some(&json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "kyc_required");

    verify(&ada, "bvn", "22222222222").await;
    let (status, opened) = ada.call("POST", ACCOUNT, "", Some(&json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    assert_eq!(opened["account_number"], "0067100155");
    assert_eq!(opened["balance_kobo"], 0);

    // Asking again, even with a BVN, returns the same one without asking Flutterwave.
    let other = json!({ "bvn": "12345678901" });
    let (status, again) = ada.call("POST", ACCOUNT, "", Some(&other)).await;
    assert_eq!((status, &again), (StatusCode::OK, &opened));
    let (status, found) = ada.call("GET", ACCOUNT, "", None).await;
    assert_eq!((status, &found), (StatusCode::OK, &opened));
}

#[sqlx::test(migrations = false)]
async fn a_user_verified_by_nin_also_gives_a_bvn(pool: PgPool) {
    let server = providers().await;
    let (_, ada) = start(&pool, &server, &[]).await;
    opens_account(&server, json!({ "bvn": "22222222222" }), 1).await;
    verify(&ada, "nin", "70123456789").await;

    let (status, body) = ada.call("POST", ACCOUNT, "", Some(&json!({}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        (
            &body["error"]["fields"][0]["field"],
            &body["error"]["fields"][0]["code"]
        ),
        (&json!("bvn"), &json!("required"))
    );
    let (status, body) = ada
        .call("POST", ACCOUNT, "", Some(&json!({ "bvn": "2222" })))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["fields"][0]["code"], "invalid");

    let bvn = json!({ "bvn": "222 2222 2222" });
    check_request("post", ACCOUNT, &bvn);
    let (status, body) = ada.call("POST", ACCOUNT, "", Some(&bvn)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = false)]
async fn test_payments_are_off_unless_switched_on(pool: PgPool) {
    let server = providers().await;
    let (_, ada) = start(&pool, &server, &[]).await;
    let pay = json!({ "amount_kobo": 25_000_000 });
    let (status, body) = ada.call("POST", TEST_PAYMENT, "", Some(&pay)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[sqlx::test(migrations = false)]
async fn the_test_bank_is_asked_to_pay_and_the_payment_waits(pool: PgPool) {
    let server = providers().await;
    let changes = [
        ("test_payments", json!(true)),
        ("test_payments_max", json!(2)),
    ];
    let (_, ada) = start(&pool, &server, &changes).await;
    opens_account(&server, json!({ "is_permanent": true }), 1).await;
    opens_account(
        &server,
        json!({ "is_permanent": false, "amount": 250_000.5 }),
        1,
    )
    .await;

    let pay = json!({ "amount_kobo": 25_000_050 });
    check_request("post", TEST_PAYMENT, &pay);
    let (status, body) = ada.call("POST", TEST_PAYMENT, "", Some(&pay)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "salary_account_first");

    verify(&ada, "bvn", "22222222222").await;
    ada.call("POST", ACCOUNT, "", Some(&json!({}))).await;
    let zero = json!({ "amount_kobo": 0 });
    let (status, _) = ada.call("POST", TEST_PAYMENT, "", Some(&zero)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, payment) = ada.call("POST", TEST_PAYMENT, "", Some(&pay)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{payment}");
    assert_eq!(
        (
            &payment["status"],
            &payment["requested_kobo"],
            &payment["amount_kobo"]
        ),
        (&json!("pending"), &json!(25_000_050), &Value::Null)
    );
    let (status, list) = ada.call("GET", PAYMENTS, "", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["payments"], json!([payment]));
    let checks: Vec<String> = sqlx::query_scalar(
        "SELECT args->>'payment_id' FROM river_job WHERE kind = 'confirm_salary_payment'",
    )
    .fetch_all(&pool)
    .await
    .expect("jobs");
    assert_eq!(checks, [payment["id"].as_str().expect("id")]);

    let (status, _) = ada.call("POST", TEST_PAYMENT, "", Some(&pay)).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = false)]
async fn a_test_payment_the_provider_refuses_is_marked_failed(pool: PgPool) {
    let server = providers().await;
    let (_, ada) = start(&pool, &server, &[("test_payments", json!(true))]).await;
    opens_account(&server, json!({ "is_permanent": true }), 1).await;
    Mock::given(path("/v3/virtual-account-numbers"))
        .and(body_partial_json(json!({ "is_permanent": false })))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    verify(&ada, "bvn", "22222222222").await;
    ada.call("POST", ACCOUNT, "", Some(&json!({}))).await;

    let pay = json!({ "amount_kobo": 100 });
    let (status, _) = ada.call("POST", TEST_PAYMENT, "", Some(&pay)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (_, list) = ada.call("GET", PAYMENTS, "", None).await;
    assert_eq!(list["payments"][0]["status"], "failed");
}
