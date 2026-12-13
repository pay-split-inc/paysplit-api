//! What every request passes through before it reaches a handler, and every response
//! on its way out.

use std::{any::Any, time::Duration};

use application::identity::Caller;
use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderName, HeaderValue, header},
    middleware::{Next, from_fn, from_fn_with_state},
    response::{IntoResponse, Response},
};
use tower_http::{catch_panic::CatchPanicLayer, trace::TraceLayer};

use crate::{caller, error::ApiError};

#[derive(Debug, Clone, Copy)]
pub struct HttpSettings {
    pub request_timeout: Duration,
    pub max_body_bytes: usize,
    /// For the one route that takes a photo.
    pub max_selfie_bytes: usize,
    pub trusted_proxies: usize,
}

/// Protect every route in `router`. The last layer added runs first.
pub fn protect(router: Router, settings: HttpSettings) -> Router {
    router
        .layer(DefaultBodyLimit::max(settings.max_body_bytes))
        .layer(from_fn_with_state(settings, limit_body))
        .layer(from_fn_with_state(settings, limit_time))
        .layer(CatchPanicLayer::custom(on_panic))
        .layer(from_fn(add_security_headers))
        .layer(TraceLayer::new_for_http().make_span_with(span))
        .layer(from_fn_with_state(settings, add_caller))
}

/// Handlers read it with `Extension<Caller>`. Its id also goes in our logs.
async fn add_caller(
    State(settings): State<HttpSettings>,
    mut request: Request,
    next: Next,
) -> Response {
    let caller = caller::identify(&request, settings.trusted_proxies);
    let id = caller.request_id;
    request.extensions_mut().insert(caller);

    let mut response = next.run(request).await;
    if let Ok(value) = HeaderValue::from_str(&id.to_string()) {
        response.headers_mut().insert("x-request-id", value);
    }
    response
}

/// Logs the path without its query, which may hold something private.
fn span(request: &Request) -> tracing::Span {
    let id = request
        .extensions()
        .get::<Caller>()
        .map(|caller| caller.request_id);
    tracing::info_span!(
        "request",
        id = ?id,
        method = %request.method(),
        path = request.uri().path(),
    )
}

async fn add_security_headers(request: Request, next: Next) -> Response {
    const HEADERS: [(HeaderName, &str); 6] = [
        // Answers are private to one person: never keep a copy.
        (header::CACHE_CONTROL, "no-store"),
        // We only send JSON, so a browser has no reason to run or frame it.
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; frame-ancestors 'none'",
        ),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::STRICT_TRANSPORT_SECURITY, "max-age=31536000"), // HTTPS only, for a year
    ];

    let mut response = next.run(request).await;
    for (name, value) in HEADERS {
        let value = HeaderValue::from_static(value);
        response.headers_mut().insert(name, value);
    }
    response
}

/// The panic itself is already in the logs.
fn on_panic(_: Box<dyn Any + Send>) -> Response {
    ApiError::Internal.into_response()
}

/// Dropping a handler that's too slow also undoes its open database transaction.
async fn limit_time(
    State(settings): State<HttpSettings>,
    request: Request,
    next: Next,
) -> Response {
    tokio::time::timeout(settings.request_timeout, next.run(request))
        .await
        .unwrap_or_else(|_| ApiError::TimedOut.into_response())
}

/// Refuse a body that says it's too big. `DefaultBodyLimit` stops the ones that don't say.
async fn limit_body(
    State(settings): State<HttpSettings>,
    request: Request,
    next: Next,
) -> Response {
    let length = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<usize>().ok());

    let max = if request.uri().path() == crate::routes::users::verification::SELFIE_PATH {
        settings.max_selfie_bytes
    } else {
        settings.max_body_bytes
    };
    if length.is_some_and(|length| length > max) {
        return ApiError::PayloadTooLarge.into_response();
    }
    next.run(request).await
}
