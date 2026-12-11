//! Every error response has one shape: `{"error": {"code": "...", "message": "..."}}`.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("not found")]
    NotFound,
    #[error("method not allowed")]
    MethodNotAllowed,
    #[error("database unavailable")]
    DbUnavailable(#[source] BoxError),
    #[error("request body too large")]
    PayloadTooLarge,
    #[error("request body isn't JSON")]
    NotJson,
    #[error("request body can't be understood")]
    InvalidBody,
    #[error("the handler took too long")]
    TimedOut,
    #[error("unexpected error")]
    Internal,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ErrorCode {
    NotFound,
    MethodNotAllowed,
    DbUnavailable,
    PayloadTooLarge,
    UnsupportedMediaType,
    InvalidBody,
    TimedOut,
    Internal,
}

#[derive(Serialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: ErrorCode,
    message: &'static str,
}

impl ApiError {
    fn get_error(&self) -> (StatusCode, ErrorCode, &'static str) {
        match &self {
            Self::NotFound => (StatusCode::NOT_FOUND, ErrorCode::NotFound, "Not found."),
            Self::MethodNotAllowed => (
                StatusCode::METHOD_NOT_ALLOWED,
                ErrorCode::MethodNotAllowed,
                "That method isn't allowed here.",
            ),
            Self::DbUnavailable(_) => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::DbUnavailable,
                "The database is unavailable. Try again shortly.",
            ),
            Self::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                ErrorCode::PayloadTooLarge,
                "The request is too large.",
            ),
            Self::NotJson => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                ErrorCode::UnsupportedMediaType,
                "Send JSON, with `Content-Type: application/json`.",
            ),
            Self::InvalidBody => (
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidBody,
                "The request isn't valid JSON, or has the wrong fields.",
            ),
            Self::TimedOut => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::TimedOut,
                "That took too long. Try again shortly.",
            ),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "Something went wrong on our side.",
            ),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = self.get_error();

        if status.is_server_error() {
            // We log the real cause; the client only gets the safe message.
            tracing::error!(error = ?self, "request failed");
        }

        let error = ErrorDetail { code, message };
        (status, Json(ErrorBody { error })).into_response()
    }
}
