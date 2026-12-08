use std::{path::PathBuf, time::SystemTimeError};

use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};

use crate::models::ApiResponse;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{0}")]
    InvalidContact(&'static str),
    #[error("{0}")]
    InvalidRequest(String),
    #[error("admin authentication is temporarily locked")]
    AdminLocked(u64),
    #[error("admin token is missing or invalid")]
    Unauthorized,
    #[error("service capacity exceeded")]
    Unavailable,
    #[error("request timed out")]
    RequestTimeout,
    #[error("shutdown drain deadline exceeded")]
    ShutdownTimeout,
    #[error("message not found")]
    NotFound,
    #[error("request body exceeds 16 KB")]
    PayloadTooLarge,
    #[error("client connection address is unavailable")]
    ClientAddressUnavailable,
    #[error("request rate limit exceeded")]
    RateLimited,
    #[error("blocking database task failed: {0}")]
    BlockingTask(#[from] tokio::task::JoinError),
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("file access error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON error at {path}, line {line}: {source}")]
    Json {
        path: PathBuf,
        line: usize,
        #[source]
        source: serde_json::Error,
    },
    // Boxing the nested AppError gives this recursive enum a finite size.
    #[error("legacy import failed at line {line}: {source}")]
    LegacyImport {
        line: usize,
        #[source]
        source: Box<AppError>,
    },
    #[error("invalid configuration: {0}")]
    Config(String),
    #[error("system clock error: {0}")]
    Clock(#[from] SystemTimeError),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match &self {
            Self::InvalidContact(message) => (StatusCode::BAD_REQUEST, *message),
            Self::InvalidRequest(message) => (StatusCode::BAD_REQUEST, message.as_str()),
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "The admin token is invalid."),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Service is busy. Please try again later.",
            ),
            Self::RequestTimeout => (
                StatusCode::GATEWAY_TIMEOUT,
                "The request timed out. It may still complete; check before retrying.",
            ),
            Self::NotFound => (StatusCode::NOT_FOUND, "Message not found."),
            Self::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "The request body must not exceed 16 KB.",
            ),
            Self::AdminLocked(_) => (
                StatusCode::TOO_MANY_REQUESTS,
                "Too many failed admin attempts. Try again after the cooldown.",
            ),
            Self::RateLimited => (
                StatusCode::TOO_MANY_REQUESTS,
                "Too many requests. Please try again in 60 seconds.",
            ),
            _ => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "An internal server error occurred.",
            ),
        };
        if status.is_server_error() {
            tracing::error!(request_id=%crate::observability::request_id().unwrap_or_else(||"system".into()),error = ?self, "request failed");
        }
        let mut response = (
            status,
            Json(ApiResponse {
                ok: false,
                message: message.to_owned(),
                request_id: crate::observability::request_id(),
            }),
        )
            .into_response();
        if matches!(self, Self::RateLimited) {
            // A full window is a conservative retry time for the sliding-window limiter.
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        }
        if let Self::AdminLocked(seconds) = self {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}
