use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{message}")]
    Refused {
        status: StatusCode,
        code: &'static str,
        message: &'static str,
    },
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("media server: {0}")]
    Upstream(String),
    #[error("upstream HTTP status {0}")]
    Http(StatusCode),
    #[error("upstream connection failed")]
    Connect,
    #[error("upstream request timed out")]
    Timeout,
    #[error("internal: {0}")]
    Internal(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub const fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self::Refused {
            status,
            code,
            message,
        }
    }

    pub const fn bad_request(code: &'static str, message: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }

    pub const fn sign_in_required() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "sign_in_required",
            "Sign in to continue.",
        )
    }

    pub fn status(&self) -> StatusCode {
        match self {
            Self::Refused { status, .. } => *status,
            Self::Upstream(_) | Self::Http(_) | Self::Connect | Self::Timeout => {
                StatusCode::BAD_GATEWAY
            }
            Self::Database(_) | Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        // A URL can carry identifiers that do not belong in a log.
        if let Some(status) = error.status() {
            Self::Http(status)
        } else if error.is_timeout() {
            Self::Timeout
        } else if error.is_connect() {
            Self::Connect
        } else {
            Self::Upstream(error.without_url().to_string())
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (code, message) = match &self {
            Self::Refused { code, message, .. } => (*code, *message),
            Self::Upstream(_) | Self::Http(_) | Self::Connect | Self::Timeout => (
                "media_unavailable",
                "The media server did not answer as expected.",
            ),
            Self::Database(_) | Self::Internal(_) => ("internal", "Something went wrong."),
        };
        if !matches!(self, Self::Refused { .. }) {
            eprintln!("error: {self}");
        }
        let body = Json(json!({ "error": { "code": code, "message": message } }));
        let mut response = (self.status(), body).into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}
