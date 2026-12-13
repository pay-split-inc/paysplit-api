//! Helpers for the API tests.
#![allow(dead_code, reason = "each test file uses a different subset")]

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use api::{AppState, config::Config};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{Request, StatusCode},
    response::Response,
};
use infrastructure::{
    otp::RedisOtpStore,
    postgres::{self, AppPool, PgPool, SystemPool},
    redis,
};
use serde_json::{Value, json};
use tower::ServiceExt; // `.oneshot()`: one request, no real server
use uuid::Uuid;

pub const TOKEN_SECRET: &str = "another test secret, long enough too";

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

/// The same codes as the app's.
pub fn otps() -> RedisOtpStore {
    let config = config(&[]);
    let redis = redis::connect(&config.redis_url, &config.redis()).expect("valid URL");
    RedisOtpStore::new(redis, config.otp()).expect("valid settings")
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
        .merge(("token_secret", TOKEN_SECRET))
        .merge(("brevo_api_key", "unused"))
        .merge(("email_from", "unused"))
        .merge(("flw_secret_key", "test-key"))
        .merge(("dojah_app_id", "test-app"))
        .merge(("dojah_secret_key", "test-key"))
        .merge(("dojah_url", "http://127.0.0.1:1"))
        .merge(("id_encryption_key", "11".repeat(32)))
        .merge(("flw_url", "http://127.0.0.1:1")) // nothing listens there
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

/// Limits outlive a test run, so every test brings its own addresses.
pub fn new_email() -> String {
    format!("{}@x.com", Uuid::new_v4())
}

pub fn new_ip() -> IpAddr {
    Ipv6Addr::from(Uuid::new_v4().as_u128()).into()
}

/// Send JSON from the address `ip`.
pub async fn post(app: &Router, path: &str, ip: IpAddr, body: &Value) -> Response {
    let mut request = Request::post(path)
        .header("content-type", "application/json")
        .header("user-agent", "Firefox")
        .body(Body::from(body.to_string()))
        .expect("valid");
    let connected = ConnectInfo(SocketAddr::from((ip, 5000)));
    request.extensions_mut().insert(connected);
    app.clone().oneshot(request).await.expect("never fails")
}

/// Send JSON from a new address, and check the answer against the spec.
pub async fn post_checked(app: &Router, path: &str, body: &Value) -> (StatusCode, Value) {
    let (status, answer) = read(post(app, path, new_ip(), body).await).await;
    check_response("post", path, status, &answer);
    (status, answer)
}

pub const PASSWORD: &str = "plum-tiger-90";

/// Someone who's logged in.
#[derive(Debug)]
pub struct User {
    app: Router,
    access: String,
}

impl User {
    /// Sign up, verify and log in.
    pub async fn new(app: &Router, pool: &PgPool) -> Self {
        let email = new_email();
        let account = json!({
            "first_name": "Ada",
            "last_name": "Obi",
            "email": email,
            "password": PASSWORD,
        });
        post_checked(app, "/v1/auth/sign-up", &account).await;
        sqlx::query("UPDATE users SET status = 'active', email_verified_at = now()")
            .execute(pool)
            .await
            .expect("verified");

        let details = json!({ "email": email, "password": PASSWORD });
        let (status, body) = post_checked(app, "/v1/auth/login", &details).await;
        assert_eq!(status, StatusCode::OK);
        let access = body["access_token"].as_str().expect("text").to_owned();
        Self {
            app: app.clone(),
            access,
        }
    }

    /// A `GET` whose answer isn't JSON, such as a file.
    pub async fn get_raw(&self, uri: &str) -> Response {
        let request = Request::builder()
            .uri(uri)
            .header("authorization", format!("Bearer {}", self.access))
            .body(Body::empty())
            .expect("valid");
        self.app
            .clone()
            .oneshot(request)
            .await
            .expect("never fails")
    }

    /// Make a request, and check the answer against what the spec says for `path`, where
    /// any `{id}` becomes `id`.
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        id: &str,
        body: Option<&Value>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path.replace("{id}", id))
            .header("authorization", format!("Bearer {}", self.access));
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        let body = body.map_or_else(Body::empty, |body| Body::from(body.to_string()));
        let request = request.body(body).expect("valid");
        let response = self.app.clone().oneshot(request).await;
        let response = response.expect("never fails");
        if response.status() == StatusCode::NO_CONTENT {
            return (StatusCode::NO_CONTENT, Value::Null);
        }
        let (status, body) = read(response).await;
        // The spec names the path without its query string.
        let path = path.split('?').next().unwrap_or(path);
        check_response(&method.to_lowercase(), path, status, &body);
        (status, body)
    }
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
    let uri = schema.replace('{', "%7B").replace('}', "%7D");
    root["$ref"] = json!(format!("#{uri}"));
    let validator = jsonschema::validator_for(&root).expect("schema compiles");
    let errors: Vec<String> = validator.iter_errors(body).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{pointer}: {errors:?}");
}
