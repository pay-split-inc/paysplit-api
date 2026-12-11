mod common;

use axum::{Router, http::StatusCode};
use base64::{Engine, engine::general_purpose::STANDARD};
use common::{User, app_with, check_request, check_response, send};
use infrastructure::postgres;
use serde_json::{Value, json};
use sqlx::PgPool;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

const STATUS: &str = "/v1/verification";
const IDENTITY: &str = "/v1/verification/identity";
const SELFIE: &str = "/v1/verification/selfie";
const PROFILE: &str = "/v1/me/profile";

/// A pretend Dojah that knows one BVN, and says each selfie is `live` and `matches`.
async fn dojah(live: bool, matches: bool) -> MockServer {
    let server = MockServer::start().await;
    let person = json!({ "entity": { "first_name": "JOHN", "last_name": "MUSA" } });
    Mock::given(path("/api/v1/kyc/bvn/full"))
        .and(wiremock::matchers::query_param("bvn", "22222222222"))
        .respond_with(ResponseTemplate::new(200).set_body_json(person))
        .mount(&server)
        .await;
    Mock::given(path("/api/v1/kyc/bvn/full"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({ "error": "not found" })))
        .with_priority(9)
        .mount(&server)
        .await;
    let liveness = json!({ "entity": { "liveness": { "liveness_check": live } } });
    Mock::given(method("POST"))
        .and(path("/api/v1/ml/liveness"))
        .respond_with(ResponseTemplate::new(200).set_body_json(liveness))
        .mount(&server)
        .await;
    let answer = json!({ "entity": { "selfie_verification": { "match": matches } } });
    Mock::given(method("POST"))
        .and(path("/api/v1/kyc/bvn/verify"))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer))
        .mount(&server)
        .await;
    server
}

async fn start(pool: &PgPool, server: &MockServer, changes: &[(&str, Value)]) -> (Router, User) {
    postgres::migrate(pool).await.expect("migrations");
    let changes = [&[("dojah_url", json!(server.uri()))], changes].concat();
    let app = app_with(pool.clone(), &changes);
    let user = User::new(&app, pool).await;
    (app, user)
}

/// A JPEG, as far as the first bytes tell, of about `size` bytes.
fn photo(size: usize) -> Value {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0];
    bytes.resize(size, 7);
    json!({ "image": format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes)) })
}

fn bvn(number: &str) -> Value {
    json!({ "id_type": "bvn", "number": number })
}

async fn nigerian(user: &User) {
    let contact = json!({ "country": "ng", "phone": "0803 456 7890" });
    check_request("put", PROFILE, &contact);
    let (status, body) = user.call("PUT", PROFILE, "", Some(&contact)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (&body["country"], &body["phone"]),
        (&json!("NG"), &json!("+2348034567890"))
    );
}

#[sqlx::test(migrations = false)]
async fn from_number_to_approved(pool: PgPool) {
    let server = dojah(true, true).await;
    let (_, ada) = start(&pool, &server, &[]).await;
    let (_, body) = ada.call("GET", STATUS, "", None).await;
    assert_eq!(body["status"], "not_started");

    // A rule can be made, but not turned on.
    let wallet = json!({ "name": "Rent", "category": "rent" });
    let (_, wallet) = ada.call("POST", "/v1/wallets", "", Some(&wallet)).await;
    let rule = json!({
        "name": "Rent",
        "destination": { "type": "wallet", "id": wallet["id"] },
        "allocation": { "method": "fixed", "amount_kobo": 100 },
        "priority": 1,
    });
    let (_, rule) = ada.call("POST", "/v1/split-rules", "", Some(&rule)).await;
    let rule = rule["id"].as_str().expect("id").to_owned();
    let activate = "/v1/split-rules/{id}/activate";
    let (status, body) = ada.call("POST", activate, &rule, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "kyc_required");

    nigerian(&ada).await;
    check_request("post", IDENTITY, &bvn("222 2222 2222"));
    let (status, body) = ada
        .call("POST", IDENTITY, "", Some(&bvn("222 2222 2222")))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "in_progress");
    assert_eq!(body["masked_id"], "*******2222");

    // Far bigger than any other request may be.
    let (status, body) = ada.call("POST", SELFIE, "", Some(&photo(400_000))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "approved");

    let (status, body) = ada.call("POST", activate, &rule, None).await;
    assert_eq!(
        (status, &body["status"]),
        (StatusCode::OK, &json!("active"))
    );
    let (status, body) = ada.call("POST", SELFIE, "", Some(&photo(100))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "verification_finished");
}

#[sqlx::test(migrations = false)]
async fn steps_come_in_order(pool: PgPool) {
    let server = dojah(true, true).await;
    let (_, ada) = start(&pool, &server, &[]).await;

    let (status, body) = ada
        .call("POST", IDENTITY, "", Some(&bvn("22222222222")))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "profile_incomplete");

    nigerian(&ada).await;
    let (status, body) = ada.call("POST", SELFIE, "", Some(&photo(100))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "identity_first");

    let (status, body) = ada
        .call("POST", IDENTITY, "", Some(&bvn("11111111111")))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["fields"][0]["field"], "number");
}

#[sqlx::test(migrations = false)]
async fn failed_selfies_run_out(pool: PgPool) {
    let server = dojah(true, false).await;
    let tries = [("kyc_max_selfie_tries", json!(2))];
    let (_, ada) = start(&pool, &server, &tries).await;
    nigerian(&ada).await;
    ada.call("POST", IDENTITY, "", Some(&bvn("22222222222")))
        .await;

    let (_, body) = ada.call("POST", SELFIE, "", Some(&photo(100))).await;
    assert_eq!(body["status"], "action_required");
    assert_eq!(
        (&body["problem"], &body["selfie_tries_left"]),
        (&json!("no_match"), &json!(1))
    );

    let (_, body) = ada.call("POST", SELFIE, "", Some(&photo(100))).await;
    assert_eq!(
        (&body["status"], &body["selfie_tries_left"]),
        (&json!("rejected"), &json!(0))
    );
    let (status, _) = ada
        .call("POST", IDENTITY, "", Some(&bvn("22222222222")))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[sqlx::test(migrations = false)]
async fn bad_input_is_refused(pool: PgPool) {
    let server = dojah(true, true).await;
    let (_, ada) = start(&pool, &server, &[]).await;

    let bad = json!({ "country": "Nigeria", "phone": "123" });
    let (status, body) = ada.call("PUT", PROFILE, "", Some(&bad)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["fields"][0]["field"], "country");
    let bad = json!({ "country": "NG", "phone": "0103456789" });
    let (_, body) = ada.call("PUT", PROFILE, "", Some(&bad)).await;
    assert_eq!(body["error"]["fields"][0]["field"], "phone");

    nigerian(&ada).await;
    let bad = json!({ "id_type": "passport", "number": "123" });
    let (_, body) = ada.call("POST", IDENTITY, "", Some(&bad)).await;
    let fields: Vec<_> = body["error"]["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .map(|f| &f["field"])
        .collect();
    assert_eq!(fields, ["id_type", "number"]);

    ada.call("POST", IDENTITY, "", Some(&bvn("22222222222")))
        .await;
    for image in ["not base64!", "aGVsbG8gd29ybGQ="] {
        let (status, body) = ada
            .call("POST", SELFIE, "", Some(&json!({ "image": image })))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["error"]["fields"][0]["field"], "image");
    }
    // The big allowance is only for the selfie.
    let (status, _) = ada.call("PUT", PROFILE, "", Some(&photo(100_000))).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, _) = ada.call("POST", SELFIE, "", Some(&photo(3_000_000))).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[sqlx::test(migrations = false)]
async fn checks_are_limited(pool: PgPool) {
    let server = dojah(true, true).await;
    let (_, ada) = start(&pool, &server, &[("kyc_checks_max", json!(2))]).await;
    nigerian(&ada).await;
    for _ in 0..2 {
        ada.call("POST", IDENTITY, "", Some(&bvn("22222222222")))
            .await;
    }
    let (status, _) = ada
        .call("POST", IDENTITY, "", Some(&bvn("22222222222")))
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = false)]
async fn strangers_are_kept_out(pool: PgPool) {
    let server = dojah(true, true).await;
    let (app, _) = start(&pool, &server, &[]).await;
    for (method, path) in [
        ("GET", STATUS),
        ("POST", IDENTITY),
        ("POST", SELFIE),
        ("PUT", PROFILE),
    ] {
        let (status, body) = send(app.clone(), method, path).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        check_response(&method.to_lowercase(), path, status, &body);
    }
}
