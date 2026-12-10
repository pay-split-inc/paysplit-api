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
    lockout::Lockout,
    otp::RedisOtpStore,
    postgres::{self, AppPool, PgPool, SystemPool},
    rate_limit::RateLimiter,
    redis,
};
use serde_json::{Value, json};
use tower::ServiceExt; // `.oneshot()`: one request, no real server

pub fn app(pool: PgPool) -> Router {
    let config = config();
    let redis = redis::connect(&config.redis_url, &config.redis()).expect("valid URL");
    let state = AppState {
        db: AppPool::new(pool.clone()),
        system: SystemPool::new(pool),
        limiter: RateLimiter::new(redis.clone()),
        lockout: Lockout::new(redis.clone(), config.lockout()).expect("valid policy"),
        otps: RedisOtpStore::new(redis, config.otp()).expect("valid settings"),
    };
    api::app(state, config.http())
}

/// The default settings.
fn config() -> Config {
    let redis_url =
        std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6381".to_owned());
    let settings = Config::defaults()
        .merge(("database_url", "unused: tests bring their own pool"))
        .merge(("database_app_url", "unused"))
        .merge(("database_system_url", "unused"))
        .merge(("redis_url", redis_url))
        .merge(("otp_secret", "a test secret of thirty-two chars!!"));
    Config::from_figment(&settings).expect("valid settings")
}

/// Nothing listens on port 1, so this database is always down.
pub fn unreachable_pool() -> PgPool {
    postgres::connect(
        &"postgres://nobody:x@127.0.0.1:1/none".into(),
        &config().pool(),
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
