mod common;

use std::time::Duration;

use api::middleware::{HttpSettings, protect};
use axum::{
    Router,
    body::{Body, Bytes},
    http::{Request, StatusCode},
    response::Response,
    routing::{get, post},
};
use common::{check_response, read};
use tower::ServiceExt;

fn app() -> Router {
    let router = Router::new()
        .route("/ok", get(|| async {}))
        .route("/echo", post(|body: Bytes| async { body }))
        .route("/panic", get(panics))
        .route("/slow", get(std::future::pending::<()>));
    let settings = HttpSettings {
        request_timeout: Duration::from_millis(50),
        max_body_bytes: 10,
    };
    protect(router, settings)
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
    let big = Request::post("/echo").header("content-length", 11);
    let response = send(big.body("01234567890".into()).expect("valid")).await;

    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["error"]["code"], "payload_too_large");
    check_response("get", "/healthz", status, &body);
}

#[tokio::test]
async fn hiding_the_length_does_not_get_a_big_body_through() {
    let big = Request::post("/echo").body("01234567890".into());
    let response = send(big.expect("valid")).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let small = Request::post("/echo").body("0123456789".into());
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
