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

    /// The head of a pull request or branch is not the commit that was expected
    /// (`expected_head_sha`).
    #[error("{}", head_moved(.expected, .actual.as_deref()))]
    HeadMoved {
        expected: String,
        /// The head now. `None` when the forge refused without the new head being readable.
        actual: Option<String>,
    },

    /// A review was written only in part, or it is not known which parts were. Sending all of it
    /// again would repeat what is there.
    ///
    /// GitHub, Cursor Origin and TanStack Source take a review in one request, and a review without
    /// line comments is one on most forges: without an answer to it, the error is [`Error::Http`] or
    /// [`Error::Decode`], and the review may be there.
    #[error("{}", partial_review(self))]
    PartialReview {
        /// Ids of the published line comments, in the order of the request. On GitLab those of the
        /// drafts they were made of.
        posted: Vec<String>,
        /// Ids of line comments that stay on the forge as drafts. Only their author sees them, and
        /// the author's next review may publish them.
        drafts: Vec<String>,
        /// Number of line comments that may or may not be there. Look before sending them again.
        unknown: usize,
        /// Number of line comments in the request.
        total: usize,
        /// Whether the text of the review was posted, `None` when that is not known.
        summary: Option<bool>,
        /// Whether the approval or the request for changes was recorded, `None` when that is not
        /// known.
        verdict: Option<bool>,
        /// Id of an unfinished review that stays on the forge (Gitea, Forgejo, GitCafe). GitCafe
        /// takes no other review before it is submitted or discarded.
        draft_review: Option<String>,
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
        "the head is not {expected} any more: {now}. Read the pull request again before you merge \
         or review, or the branch before you write"
    )
}

fn partial_review(error: &Error) -> String {
    let Error::PartialReview {
        posted,
        drafts,
        unknown,
        total,
        summary,
        verdict,
        draft_review,
        source,
    } = error
    else {
        return String::new();
    };
    let ids = |ids: &[String]| match ids {
        [] => String::new(),
        ids => format!(" (ids {})", ids.join(", ")),
    };
    let mut there = format!(
        "{} of {total} line comments posted{}",
        posted.len(),
        ids(posted)
    );
    if !drafts.is_empty() {
        there.push_str(&format!(
            ", {} left as unpublished drafts{}",
            drafts.len(),
            ids(drafts)
        ));
    }
    if *unknown > 0 {
        there.push_str(&format!(", {unknown} unknown"));
    }
    for (what, state) in [("text", summary), ("verdict", verdict)] {
        there.push_str(&match state {
            Some(true) => format!(", the {what} posted"),
            Some(false) => format!(", the {what} not posted"),
            None => format!(", the {what} unknown"),
        });
    }
    if let Some(id) = draft_review {
        there.push_str(&format!(", an unfinished review left (id {id})"));
    }
    format!(
        "the review is incomplete: {there}. Do not send what is posted again, and look at the pull \
         request for what is unknown. What failed: {source}"
    )
}
