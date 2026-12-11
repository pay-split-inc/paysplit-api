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

#[derive(Debug, Serialize, thiserror::Error)]
pub enum ErrorCode {
    #[error("not_found")]
    NotFound,
    #[error("method_not_allowed")]
    MethodNotAllowed,
    #[error("database_unavailable")]
    DbUnavailable,
    #[error("payload_too_large")]
    PayloadTooLarge,
    #[error("unsupported_media_type")]
    UnsupportedMediaType,
    #[error("invalid_body")]
    InvalidBody,
    #[error("timed_out")]
    Timedout,
    #[error("internal")]
    Internal,
}

#[derive(Serialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: String,
    message: String,
}

impl ApiError {
    pub fn get_error(&self) -> (StatusCode, String, String) {
        match &self {
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound.to_string(),
                "Not found.".to_owned(),
            ),
            Self::MethodNotAllowed => (
                StatusCode::METHOD_NOT_ALLOWED,
                ErrorCode::MethodNotAllowed.to_string(),
                "That method isn't allowed here.".to_owned(),
            ),
            Self::DbUnavailable(_) => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::DbUnavailable.to_string(),
                "The database is unavailable. Try again shortly.".to_owned(),
            ),
            Self::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                ErrorCode::PayloadTooLarge.to_string(),
                "The request is too large.".to_owned(),
            ),
            Self::NotJson => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                ErrorCode::UnsupportedMediaType.to_string(),
                "Send JSON, with `Content-Type: application/json`.".to_owned(),
            ),
            Self::InvalidBody => (
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidBody.to_string(),
                "The request isn't valid JSON, or has the wrong fields.".to_owned(),
            ),
            Self::TimedOut => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Timedout.to_string(),
                "That took too long. Try again shortly.".to_owned(),
            ),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal.to_string(),
                "Something went wrong on our side.".to_owned(),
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
