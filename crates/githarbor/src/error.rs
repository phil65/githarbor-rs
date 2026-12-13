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

    /// The head of a pull request is not the commit that was expected (`expected_head_sha`).
    #[error("{}", head_moved(.expected, .actual.as_deref()))]
    HeadMoved {
        expected: String,
        /// The head now. `None` when the forge refused without the new head being readable.
        actual: Option<String>,
    },

    /// A review that takes several requests was written only in part. Sending all of it again would
    /// repeat what is there.
    #[error("{}", partial_review(.posted, *.total, [*.summary, *.verdict], *.unpublished, .source))]
    PartialReview {
        /// Ids of the line comments that are on the forge now, in the order of the request.
        posted: Vec<String>,
        /// Number of line comments in the request.
        total: usize,
        /// Whether the text of the review was posted.
        summary: bool,
        /// Whether the approval or the request for changes was recorded.
        verdict: bool,
        /// The line comments are still drafts that only their author sees. The forge publishes them
        /// with the author's next review.
        unpublished: bool,
        /// What failed.
        source: Box<Error>,
    },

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

fn head_moved(expected: &str, actual: Option<&str>) -> String {
    let now = match actual {
        Some(actual) => format!("it is now {actual}"),
        None => "the forge says it changed".to_string(),
    };
    format!(
        "the head of the pull request is not {expected} any more: {now}. Read the pull request \
         again before you merge or review it"
    )
}

fn partial_review(
    posted: &[String],
    total: usize,
    [summary, verdict]: [bool; 2],
    unpublished: bool,
    source: &Error,
) -> String {
    let mut there = format!("{} of {total} line comments", posted.len());
    if !posted.is_empty() {
        let state = if unpublished { "unpublished, " } else { "" };
        there.push_str(&format!(" ({state}ids {})", posted.join(", ")));
    }
    let has = |yes: bool| if yes { "" } else { "not " };
    format!(
        "the review was written only in part: {there}, {}the text, {}the verdict. Do not send \
         these parts again. What failed: {source}",
        has(summary),
        has(verdict)
    )
}
