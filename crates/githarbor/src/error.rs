use chrono::{DateTime, Utc};
use thiserror::Error;

use crate::model::ForgeKind;

/// Result alias for `githarbor` operations.
pub type Result<T> = std::result::Result<T, Error>;

/// Unified error type returned by all `githarbor` operations.
#[derive(Debug, Error)]
pub enum Error {
    #[error("authentication failed: {0}")]
    Auth(String),

    #[error("rate limit exceeded: {message}")]
    RateLimited {
        reset_at: Option<DateTime<Utc>>,
        message: String,
    },

    #[error("resource not found: {0}")]
    NotFound(String),

    #[error("validation error: {0}")]
    Validation(String),

    #[error("feature '{feature}' is not supported by {forge}")]
    NotSupported {
        feature: &'static str,
        forge: ForgeKind,
    },

    #[error("invalid repository or owner URL: {0}")]
    InvalidUrl(String),

    #[error("local git error: {0}")]
    LocalGit(String),

    #[error("diff error: {0}")]
    Diff(String),

    #[error("http transport error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("failed to decode {context}: {message}")]
    Decode { context: String, message: String },

    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}
