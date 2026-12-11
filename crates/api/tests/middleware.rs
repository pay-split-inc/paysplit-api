mod common;

use std::time::Duration;

use api::{
    body::JsonBody,
    middleware::{HttpSettings, protect},
};
use application::identity::Caller;
use axum::{
    Extension, Router,
    body::{Body, Bytes, to_bytes},
    http::{Request, StatusCode},
    response::Response,
    routing::{get, post},
};
use common::{check_response, read};
use serde::Deserialize;
use tower::ServiceExt;

fn app() -> Router {
    let router = Router::new()
        .route("/ok", get(|| async {}))
        .route("/echo", post(|body: Bytes| async { body }))
        .route("/greet", post(greet))
        .route("/whoami", get(whoami))
        .route("/panic", get(panics))
        .route("/slow", get(std::future::pending::<()>));
    let settings = HttpSettings {
        request_timeout: Duration::from_millis(50),
        max_body_bytes: 30,
        max_selfie_bytes: 30,
        trusted_proxies: 1,
    };
    protect(router, settings)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Greeting {
    name: String,
}

async fn greet(JsonBody(greeting): JsonBody<Greeting>) -> String {
    format!("{:?}", greeting.name)
}

async fn whoami(Extension(caller): Extension<Caller>) -> String {
    format!("{:?}", (caller.ip, caller.user_agent, caller.request_id))
}

async fn panics() {
    panic!("a secret detail");
}

async fn send(request: Request<Body>) -> Response {
    app().oneshot(request).await.expect("never fails")
}

fn get_request(path: &str) -> Request<Body> {
    Request::get(path).body(Body::empty()).expect("valid")
}

#[tokio::test]
async fn a_slow_request_is_stopped() {
    let (status, body) = read(send(get_request("/slow")).await).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "timed_out");
    check_response("get", "/healthz", status, &body);
}

#[tokio::test]
async fn a_panic_becomes_a_safe_error() {
    let response = send(get_request("/panic")).await;
    assert!(response.headers().contains_key("x-request-id"));
    assert_eq!(response.headers()["cache-control"], "no-store");

    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["error"]["code"], "internal");
    assert!(!body.to_string().contains("secret"));
    check_response("get", "/healthz", status, &body);
}

#[tokio::test]
async fn a_body_that_is_too_big_is_refused() {
    let big = Request::post("/echo").header("content-length", 31);
    let response = send(big.body("x".repeat(31).into()).expect("valid")).await;

    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["error"]["code"], "payload_too_large");
    check_response("get", "/healthz", status, &body);
}

#[tokio::test]
async fn hiding_the_length_does_not_get_a_big_body_through() {
    let big = Request::post("/echo").body("x".repeat(31).into());
    let response = send(big.expect("valid")).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let small = Request::post("/echo").body("x".repeat(30).into());
    let response = send(small.expect("valid")).await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn every_request_gets_its_own_id_whatever_the_client_sends() {
    let mut ids = Vec::new();
    for _ in 0..2 {
        let request = Request::get("/ok").header("x-request-id", "fake");
        let response = send(request.body(Body::empty()).expect("valid")).await;
        ids.push(response.headers()["x-request-id"].clone());
    }

    assert_ne!(ids[0], "fake");
    assert_ne!(ids[0], ids[1]);
}

#[tokio::test]
async fn responses_carry_the_security_headers() {
    let response = send(get_request("/nowhere")).await;

    for name in [
        "cache-control",
        "content-security-policy",
        "x-frame-options",
        "x-content-type-options",
        "referrer-policy",
        "strict-transport-security",
    ] {
        assert!(response.headers().contains_key(name), "{name} is missing");
    }
}

async fn greet_with(content_type: &str, body: &str) -> Response {
    let request = Request::post("/greet").header("content-type", content_type);
    send(request.body(body.to_owned().into()).expect("valid")).await
}

#[tokio::test]
async fn a_json_body_is_read() {
    let response = greet_with("application/json", r#"{"name":"Ada"}"#).await;
    assert_eq!(read(response).await, (StatusCode::OK, "Ada".into()));
}

#[tokio::test]
async fn a_body_that_is_not_labelled_json_is_refused() {
    let (status, body) = read(greet_with("text/plain", r#"{"name":"Ada"}"#).await).await;

    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(body["error"]["code"], "unsupported_media_type");
}

#[tokio::test]
async fn a_wrong_json_body_is_refused_without_quoting_it() {
    for wrong in [
        "{",                           // cut off
        "{}",                          // nothing in it
        r#"{"name":73911}"#,           // the wrong type
        r#"{"name":"A","x":"73911"}"#, // one field too many
        r#"{"73911":"A"}"#,
    ] {
        let (status, body) = read(greet_with("application/json", wrong).await).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
        assert_eq!(body["error"]["code"], "invalid_body");
        assert!(!body.to_string().contains("73911"), "{body}");
    }
}

#[tokio::test]
async fn a_json_body_that_is_too_big_is_refused() {
    let big = format!(r#"{{"name":"{}"}}"#, "x".repeat(30));
    let (status, body) = read(greet_with("application/json", &big).await).await;

    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["error"]["code"], "payload_too_large");
}

#[tokio::test]
async fn a_handler_knows_who_called() {
    let request = Request::get("/whoami")
        .header("x-forwarded-for", "6.6.6.6, 1.1.1.1")
        .header("user-agent", "Firefox");
    let response = send(request.body(Body::empty()).expect("valid")).await;

    let id = response.headers()["x-request-id"].clone();
    let body = to_bytes(response.into_body(), 1000).await.expect("body");
    let body = String::from_utf8_lossy(&body);
    for part in ["1.1.1.1", "Firefox", id.to_str().expect("text")] {
        assert!(body.contains(part), "{body}");
    }
}
