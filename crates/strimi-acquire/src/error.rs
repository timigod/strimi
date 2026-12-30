//! What can go wrong. No message ever holds a URL, because a URL can hold a key.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("configuration: {0}")]
    Config(String),
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("files: {0}")]
    Io(#[from] std::io::Error),
    /// The service could not be reached, or stopped answering part way.
    #[error("{service} could not be reached: {detail}")]
    Unreachable {
        service: &'static str,
        detail: String,
    },
    #[error("{service} answered with status {status}")]
    Status { service: &'static str, status: u16 },
    /// The service understood and said no.
    #[error("{service} refused: {detail}")]
    Refused {
        service: &'static str,
        detail: String,
    },
    #[error("{service} sent something unexpected: {detail}")]
    Unexpected {
        service: &'static str,
        detail: String,
    },
    /// A path that leaves the folder it has to stay in.
    #[error("unsafe path: {0}")]
    UnsafePath(String),
    /// The download is not what was asked for, or it cannot be told what it is.
    #[error("cannot be imported: {0}")]
    NotImportable(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("internal: {0}")]
    Internal(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub(crate) fn unreachable(service: &'static str, error: reqwest::Error) -> Self {
        let detail = if error.is_timeout() {
            "timeout".into()
        } else {
            error.without_url().to_string()
        };
        Self::Unreachable { service, detail }
    }

    pub(crate) fn unexpected(service: &'static str, detail: impl Into<String>) -> Self {
        Self::Unexpected {
            service,
            detail: detail.into(),
        }
    }

    pub(crate) fn refused(service: &'static str, detail: impl Into<String>) -> Self {
        Self::Refused {
            service,
            detail: detail.into(),
        }
    }
}
