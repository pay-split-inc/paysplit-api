mod common;

use axum::{Router, http::StatusCode};
use common::{User, app, app_with, check_request, check_response, send};
use infrastructure::postgres;
use serde_json::{Value, json};
use sqlx::PgPool;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_partial_json, method, path},
};

const BANKS: &str = "/v1/banks";
const LOOKUP: &str = "/v1/banks/lookup";
const ALL: &str = "/v1/beneficiaries";
const ONE: &str = "/v1/beneficiaries/{id}";

const NUMBER: &str = "0690000031";
const OTHER: &str = "0690000032";

/// A pretend Flutterwave that knows two accounts.
async fn flutterwave() -> MockServer {
    let server = MockServer::start().await;
    let banks = json!({ "data": [{ "id": 1, "code": "044", "name": "Access Bank" }] });
    Mock::given(method("GET"))
        .and(path("/v3/banks/NG"))
        .respond_with(ResponseTemplate::new(200).set_body_json(banks))
        .mount(&server)
        .await;
    for (number, owner) in [(NUMBER, "Forrest Green"), (OTHER, "Pastor Bright")] {
        let found = json!({ "data": { "account_number": number, "account_name": owner } });
        Mock::given(path("/v3/accounts/resolve"))
            .and(body_partial_json(json!({ "account_number": number })))
            .respond_with(ResponseTemplate::new(200).set_body_json(found))
            .mount(&server)
            .await;
    }
    Mock::given(path("/v3/accounts/resolve"))
        .respond_with(ResponseTemplate::new(400))
        .with_priority(9)
        .mount(&server)
        .await;
    server
}

async fn start(pool: &PgPool, changes: &[(&str, Value)]) -> (MockServer, Router, User) {
    postgres::migrate(pool).await.expect("migrations");
    let server = flutterwave().await;
    let changes = [&[("flw_url", json!(server.uri()))], changes].concat();
    let app = app_with(pool.clone(), &changes);
    let user = User::new(&app, pool).await;
    (server, app, user)
}

fn mum() -> Value {
    json!({
        "name": "Mum",
        "category": "family",
        "narration": "Upkeep",
        "account": { "bank_code": "044", "account_number": NUMBER },
    })
}

async fn create(user: &User) -> String {
    let (status, body) = user.call("POST", ALL, "", Some(&mum())).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("text").to_owned()
}

#[sqlx::test(migrations = false)]
async fn a_beneficiary_from_start_to_finish(pool: PgPool) {
    let (_server, _, ada) = start(&pool, &[]).await;
    let (_, body) = ada.call("GET", BANKS, "", None).await;
    assert_eq!(body["banks"][0]["name"], "Access Bank");

    check_request("post", LOOKUP, &mum()["account"]);
    let (status, body) = ada.call("POST", LOOKUP, "", Some(&mum()["account"])).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["account_name"], "Forrest Green");

    check_request("post", ALL, &mum());
    let id = create(&ada).await;
    let (_, body) = ada.call("GET", ALL, "", None).await;
    let shown = &body["beneficiaries"][0];
    assert_eq!(shown["account_name"], "Forrest Green");
    assert_eq!(shown["masked_account_number"], "******0031");
    assert!(!body.to_string().contains(NUMBER));

    // Leaving the account out keeps it; leaving the narration out removes it.
    let renamed = json!({ "name": "Mother", "category": "family" });
    check_request("put", ONE, &renamed);
    let (status, body) = ada.call("PUT", ONE, &id, Some(&renamed)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["masked_account_number"], "******0031");
    assert_eq!(body["narration"], Value::Null);

    let mut moved = renamed;
    moved["account"] = json!({ "bank_code": "044", "account_number": OTHER });
    check_request("put", ONE, &moved);
    ada.call("PUT", ONE, &id, Some(&moved)).await;
    let (_, body) = ada.call("GET", ONE, &id, None).await;
    assert_eq!(body["account_name"], "Pastor Bright");
    assert_eq!(body["masked_account_number"], "******0032");

    let (status, _) = ada.call("DELETE", ONE, &id, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = ada.call("DELETE", ONE, &id, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = false)]
async fn other_peoples_beneficiaries_look_missing(pool: PgPool) {
    let (_server, app, ada) = start(&pool, &[]).await;
    let obi = User::new(&app, &pool).await;
    let hers = create(&ada).await;

    for id in [&*hers, "not-an-id"] {
        for (method, body) in [("GET", None), ("PUT", Some(mum())), ("DELETE", None)] {
            let (status, _) = obi.call(method, ONE, id, body.as_ref()).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {id}");
        }
    }
    let (_, body) = obi.call("GET", ALL, "", None).await;
    assert_eq!(body["beneficiaries"], json!([]));
}

#[sqlx::test(migrations = false)]
async fn strangers_are_kept_out(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool);
    for (method, path) in [
        ("GET", BANKS),
        ("POST", LOOKUP),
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

/// The names of the fields an answer complains about.
fn fields(body: &Value) -> Vec<&str> {
    let fields = body["error"]["fields"].as_array().expect("fields").iter();
    fields
        .map(|field| field["field"].as_str().expect("text"))
        .collect()
}

#[sqlx::test(migrations = false)]
async fn bad_details_are_refused(pool: PgPool) {
    let (_server, _, ada) = start(&pool, &[]).await;
    let id = create(&ada).await;
    let bad = json!({
        "name": "",
        "category": "enemy",
        "narration": "x".repeat(51),
        "account": { "bank_code": "", "account_number": "123" },
    });
    for (method, path) in [("POST", ALL), ("PUT", ONE)] {
        let (status, body) = ada.call(method, path, &id, Some(&bad)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            fields(&body),
            [
                "name",
                "category",
                "narration",
                "bank_code",
                "account_number"
            ]
        );

        for (bank, number, wrong) in [
            ("999", NUMBER, "bank_code"),
            ("044", "0000000000", "account_number"),
        ] {
            let mut body = mum();
            body["account"] = json!({ "bank_code": bank, "account_number": number });
            let (status, body) = ada.call(method, path, &id, Some(&body)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(fields(&body), [wrong]);
        }
    }

    // The same account again.
    let (status, body) = ada.call("POST", ALL, "", Some(&mum())).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["fields"][0]["code"], "taken");

    let no_account = json!({ "name": "x", "category": "other" });
    let (status, _) = ada.call("POST", ALL, "", Some(&no_account)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = false)]
async fn asking_too_much_is_refused(pool: PgPool) {
    let limits = [
        ("bank_lookup_max", json!(2)),
        ("max_beneficiaries", json!(1)),
    ];
    let (_server, app, ada) = start(&pool, &limits).await;
    create(&ada).await;
    let mut second = mum();
    second["account"]["account_number"] = json!(OTHER);
    let (status, body) = ada.call("POST", ALL, "", Some(&second)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "limit_reached");

    // Lookups count together, wherever they're made.
    let (status, _) = ada.call("POST", ALL, "", Some(&second)).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let (status, _) = ada.call("POST", LOOKUP, "", Some(&mum()["account"])).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    // But only your own.
    let obi = User::new(&app, &pool).await;
    let (status, _) = obi.call("POST", LOOKUP, "", Some(&mum()["account"])).await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test(migrations = false)]
async fn nothing_is_saved_when_the_bank_cannot_be_asked(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app(pool.clone()); // without a Flutterwave
    let ada = User::new(&app, &pool).await;
    for (method, path, body) in [
        ("GET", BANKS, None),
        ("POST", LOOKUP, Some(mum()["account"].clone())),
        ("POST", ALL, Some(mum())),
    ] {
        let (status, _) = ada.call(method, path, "", body.as_ref()).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
    }
    let (_, body) = ada.call("GET", ALL, "", None).await;
    assert_eq!(body["beneficiaries"], json!([]));
}
