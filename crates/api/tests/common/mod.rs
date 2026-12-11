//! Helpers for the API tests.
#![allow(dead_code, reason = "each test file uses a different subset")]

use api::{AppState, config::Config};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
    response::Response,
};
use infrastructure::{
    postgres::{self, AppPool, PgPool, SystemPool},
    redis,
};
use serde_json::{Value, json};
use tower::ServiceExt; // `.oneshot()`: one request, no real server

pub fn app(pool: PgPool) -> Router {
    app_with(pool, &[])
}

/// The app with some settings changed.
pub fn app_with(pool: PgPool, changes: &[(&str, Value)]) -> Router {
    let config = config(changes);
    let redis = redis::connect(&config.redis_url, &config.redis()).expect("valid URL");
    let (db, system) = (AppPool::new(pool.clone()), SystemPool::new(pool));
    let state = AppState::new(&config, db, system, redis).expect("valid settings");
    api::app(state, config.http())
}

/// The default settings, but with password hashes that are weak and fast.
fn config(changes: &[(&str, Value)]) -> Config {
    let redis_url =
        std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6381".to_owned());
    let mut settings = Config::defaults()
        .merge(("database_url", "unused: tests bring their own pool"))
        .merge(("database_app_url", "unused"))
        .merge(("database_system_url", "unused"))
        .merge(("redis_url", redis_url))
        .merge(("otp_secret", "a test secret of thirty-two chars!!"))
        .merge(("brevo_api_key", "unused"))
        .merge(("email_from", "unused"))
        .merge(("password_hash_memory_kib", 64));
    for (name, value) in changes {
        settings = settings.merge((*name, value));
    }
    Config::from_figment(&settings).expect("valid settings")
}

/// Nothing listens on port 1, so this database is always down.
pub fn unreachable_pool() -> PgPool {
    postgres::connect(
        &"postgres://nobody:x@127.0.0.1:1/none".into(),
        &config(&[]).pool(),
    )
    .expect("valid URL")
}

pub async fn send(app: Router, method: &str, path: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .expect("valid request");
    read(app.oneshot(request).await.expect("never fails")).await
}

pub async fn read(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, serde_json::from_slice(&bytes).expect("JSON body"))
}

pub fn spec() -> Value {
    serde_saphyr::from_str(include_str!("../../../../api/openapi.yaml")).expect("valid YAML")
}

/// Fail unless `body` is what the spec promises for this response.
pub fn check_response(method: &str, path: &str, status: StatusCode, body: &Value) {
    let path = path.replace('/', "~1");
    let pointer = format!("/paths/{path}/{method}/responses/{}", status.as_u16());
    let spec = spec();
    let response = spec
        .pointer(&pointer)
        .unwrap_or_else(|| panic!("the spec has no {status} for {method} {path}"));

    // Responses that several endpoints share are written once.
    let shared = response["$ref"].as_str().map(|r| r.trim_start_matches('#'));
    check(shared.unwrap_or(&pointer), body);
}

/// Fail unless the spec allows `body` to be sent to this endpoint.
pub fn check_request(method: &str, path: &str, body: &Value) {
    let path = path.replace('/', "~1");
    check(&format!("/paths/{path}/{method}/requestBody"), body);
}

/// Check `body` against the JSON schema of the request or response at `pointer`.
fn check(pointer: &str, body: &Value) {
    let mut root = spec();
    let schema = format!("{pointer}/content/application~1json/schema");
    assert!(root.pointer(&schema).is_some(), "the spec has no {schema}");

    // Keep the whole spec as the root, so `#/components/...` references resolve.
    root["$ref"] = json!(format!("#{schema}"));
    let validator = jsonschema::validator_for(&root).expect("schema compiles");
    let errors: Vec<String> = validator.iter_errors(body).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{pointer}: {errors:?}");
}
