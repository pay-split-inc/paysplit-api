//! Helpers for the API tests.
#![allow(dead_code, reason = "each test file uses a different subset")]

use api::AppState;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use infrastructure::{
    postgres::{self, PgPool},
    redis::{self, RateLimiter},
};
use serde_json::{Value, json};
use tower::ServiceExt; // `.oneshot()`: one request, no real server

pub fn app(pool: PgPool) -> Router {
    let redis = redis::connect(&"redis://127.0.0.1:6381".into()).expect("valid URL");
    let limiter = RateLimiter::new(redis);
    api::app(AppState { pool, limiter })
}

/// Nothing listens on port 1, so this database is always down.
pub fn unreachable_pool() -> PgPool {
    postgres::connect(&"postgres://nobody:x@127.0.0.1:1/none".into()).expect("valid URL")
}

pub async fn send(app: Router, method: &str, path: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .expect("valid request");
    let response = app.oneshot(request).await.expect("never fails");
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
    let mut root = spec();
    let pointer = format!(
        "/paths/{}/{method}/responses/{}/content/application~1json/schema",
        path.replace('/', "~1"),
        status.as_u16()
    );
    assert!(
        root.pointer(&pointer).is_some(),
        "the spec has no {status} for {method} {path}"
    );

    // Keep the whole spec as the root, so `#/components/...` references resolve.
    root["$ref"] = json!(format!("#{pointer}"));
    let validator = jsonschema::validator_for(&root).expect("schema compiles");
    let errors: Vec<String> = validator.iter_errors(body).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{method} {path} {status}: {errors:?}");
}
