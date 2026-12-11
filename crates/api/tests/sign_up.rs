mod common;

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
    response::Response,
};
use common::{app, app_with, check_request, check_response, read, unreachable_pool};
use infrastructure::postgres;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const PATH: &str = "/v1/auth/sign-up";

/// Limits outlive a test run, so every test brings its own addresses.
fn new_email() -> String {
    format!("{}@x.com", Uuid::new_v4())
}

fn new_ip() -> IpAddr {
    Ipv6Addr::from(Uuid::new_v4().as_u128()).into()
}

fn ada(email: &str) -> Value {
    json!({
        "first_name": "Ada",
        "last_name": "Obi",
        "email": email,
        "password": "plum-tiger-90",
    })
}

async fn post(app: &Router, ip: IpAddr, body: &Value) -> Response {
    let mut request = Request::post(PATH)
        .header("content-type", "application/json")
        .header("user-agent", "Firefox")
        .body(Body::from(body.to_string()))
        .expect("valid");
    let connected = ConnectInfo(SocketAddr::from((ip, 5000)));
    request.extensions_mut().insert(connected);
    app.clone().oneshot(request).await.expect("never fails")
}

/// Sign up from a new address, and check the answer against the spec.
async fn sign_up(app: &Router, body: &Value) -> (StatusCode, Value) {
    let (status, answer) = read(post(app, new_ip(), body).await).await;
    check_response("post", PATH, status, &answer);
    (status, answer)
}

async fn count(pool: &PgPool, table: &'static str) -> i64 {
    let query = sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}"));
    let count = sqlx::query_scalar(query).fetch_one(pool).await;
    count.expect("count")
}

#[sqlx::test(migrations = false)]
async fn signing_up_saves_a_pending_account(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let (app, email, ip) = (app(pool.clone()), new_email(), new_ip());
    check_request("post", PATH, &ada(&email));

    let (status, body) = read(post(&app, ip, &ada(&email)).await).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    check_response("post", PATH, status, &body);
    let saved: (String, String) = sqlx::query_as("SELECT email::text, status FROM users")
        .fetch_one(&pool)
        .await
        .expect("one user");
    assert_eq!(saved, (email, "pending".to_owned()));
    let caller: (String, String) = sqlx::query_as("SELECT host(ip), user_agent FROM auth_events")
        .fetch_one(&pool)
        .await
        .expect("one event");
    assert_eq!(caller, (ip.to_string(), "Firefox".to_owned()));
    assert_eq!(count(&pool, "river_job").await, 1);
}

#[sqlx::test(migrations = false)]
async fn the_answer_does_not_reveal_an_account(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let (app, taken) = (app(pool.clone()), new_email());
    sign_up(&app, &ada(&taken)).await;
    sqlx::query("UPDATE users SET status = 'active', email_verified_at = now()")
        .execute(&pool)
        .await
        .expect("activated");

    let existing = sign_up(&app, &ada(&taken)).await;
    let new = sign_up(&app, &ada(&new_email())).await;

    assert_eq!(existing, new);
    assert_eq!(new.0, StatusCode::ACCEPTED);
}

#[tokio::test]
async fn every_bad_field_is_listed() {
    let app = app(unreachable_pool());
    let mut bad = ada("nonsense");
    bad["first_name"] = json!(" ");
    bad["last_name"] = json!("x".repeat(101));

    let (status, body) = sign_up(&app, &bad).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let fields = body["error"]["fields"].as_array().expect("fields");
    let found: Vec<_> = fields.iter().map(|f| (&f["field"], &f["code"])).collect();
    assert_eq!(
        json!(found),
        json!([
            ["first_name", "required"],
            ["last_name", "too_long"],
            ["email", "invalid"],
        ])
    );
}

#[tokio::test]
async fn a_bad_password_is_explained_but_never_repeated() {
    let app = app(unreachable_pool());
    for (password, code) in [
        ("plum", "too_short"),
        (&*"xy".repeat(65), "too_long"),
        ("mypassword2026", "too_easy"),
    ] {
        let mut bad = ada(&new_email());
        bad["password"] = json!(password);

        let (status, body) = sign_up(&app, &bad).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["error"]["fields"][0]["field"], "password");
        assert_eq!(body["error"]["fields"][0]["code"], code);
        assert!(!body.to_string().contains(password));
    }
}

#[tokio::test]
async fn a_request_that_is_not_the_right_json_is_refused() {
    let app = app(unreachable_pool());
    let mut extra = ada(&new_email());
    extra["role"] = json!("admin");

    for bad in [json!({}), extra] {
        let (status, body) = sign_up(&app, &bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "invalid_body");
    }
}

#[sqlx::test(migrations = false)]
async fn one_email_cannot_be_flooded(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app_with(pool.clone(), &[("sign_up_max_per_email", json!(2))]);
    let email = new_email();
    for same in [&email, &email.to_uppercase()] {
        let (status, _) = sign_up(&app, &ada(same)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
    }

    let refused = post(&app, new_ip(), &ada(&email)).await;

    let wait = refused.headers()["retry-after"].to_str().expect("text");
    let wait: u64 = wait.parse().expect("seconds");
    assert!((3500..=3601).contains(&wait), "{wait}");
    let (status, body) = read(refused).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    check_response("post", PATH, status, &body);
    assert_eq!(count(&pool, "river_job").await, 2);

    let (status, _) = sign_up(&app, &ada(&new_email())).await;
    assert_eq!(status, StatusCode::ACCEPTED, "other people still can");
}

#[sqlx::test(migrations = false)]
async fn one_address_cannot_flood_us(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let app = app_with(pool, &[("sign_up_max_per_ip", json!(1))]);
    let ip = new_ip();

    let first = post(&app, ip, &ada(&new_email())).await;
    let second = post(&app, ip, &ada(&new_email())).await;
    let elsewhere = post(&app, new_ip(), &ada(&new_email())).await;

    assert_eq!(first.status(), StatusCode::ACCEPTED);
    assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(elsewhere.status(), StatusCode::ACCEPTED);
}

#[sqlx::test(migrations = false)]
async fn nobody_can_sign_up_while_the_limits_cannot_be_checked(pool: PgPool) {
    postgres::migrate(&pool).await.expect("migrations");
    let no_redis = [("redis_url", json!("redis://127.0.0.1:1"))];
    let app = app_with(pool.clone(), &no_redis);

    let (status, body) = sign_up(&app, &ada(&new_email())).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "unavailable");
    assert_eq!(count(&pool, "users").await, 0);
}

#[tokio::test]
async fn says_so_when_the_database_is_down() {
    let (status, body) = sign_up(&app(unreachable_pool()), &ada(&new_email())).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "unavailable");
}
