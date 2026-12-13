//! What the forges share for reviews with line comments.

use crate::error::{Error, Result};
use crate::model::{CreatePullRequestReviewComment, DiffSide, ForgeKind, ReviewLineComment};

impl ReviewLineComment {
    /// First line of a range, `None` for a comment on one line.
    pub(crate) fn range_start(&self) -> Option<u64> {
        self.start_line.filter(|start| *start < self.line)
    }

    pub(crate) fn is_old_side(&self) -> bool {
        self.side == DiffSide::Old
    }

    /// How errors name it.
    pub(crate) fn place(&self) -> String {
        let side = if self.is_old_side() {
            " (old side)"
        } else {
            ""
        };
        match self.range_start() {
            Some(start) => format!("{}:{start}-{}{side}", self.path, self.line),
            None => format!("{}:{}{side}", self.path, self.line),
        }
    }
}

impl CreatePullRequestReviewComment {
    pub(crate) fn line_comment(&self) -> ReviewLineComment {
        ReviewLineComment {
            path: self.path.clone(),
            line: self.line,
            start_line: self.start_line,
            side: self.side,
            body: self.body.clone(),
        }
    }
}

/// Refuse what no forge can take, before anything is written.
pub(crate) fn check_comments(comments: &[ReviewLineComment]) -> Result<()> {
    for (i, comment) in comments.iter().enumerate() {
        let problem = if comment.path.trim().is_empty() {
            "has no path"
        } else if comment.body.trim().is_empty() {
            "has no text"
        } else if comment.line == 0 || comment.start_line == Some(0) {
            "has the line 0, but lines count from 1"
        } else if comment.start_line.is_some_and(|start| start > comment.line) {
            "starts after its last line"
        } else {
            continue;
        };
        return Err(Error::Validation(format!(
            "line comment {} ({}) {problem}",
            i + 1,
            comment.place()
        )));
    }
    Ok(())
}

/// Refuse more line comments than a forge takes in one review.
pub(crate) fn check_count(
    comments: &[ReviewLineComment],
    most: usize,
    forge: ForgeKind,
) -> Result<()> {
    if comments.len() > most {
        return Err(Error::Validation(format!(
            "{forge} takes at most {most} line comments in one review, not {}",
            comments.len()
        )));
    }
    Ok(())
}

/// What is already written of a review that takes several requests.
#[derive(Debug, Default)]
pub(crate) struct Written {
    pub posted: Vec<String>,
    pub total: usize,
    pub summary: bool,
    pub verdict: bool,
    /// The comments exist, but only as drafts.
    pub unpublished: bool,
}

impl Written {
    pub fn of(comments: &[ReviewLineComment]) -> Self {
        Self {
            total: comments.len(),
            ..Default::default()
        }
    }

    /// The error for a failure now: a plain one as long as nothing is written.
    pub fn fail(self, source: Error) -> Error {
        if self.posted.is_empty() && !self.summary && !self.verdict {
            return source;
        }
        Error::PartialReview {
            posted: self.posted,
            total: self.total,
            summary: self.summary,
            verdict: self.verdict,
            unpublished: self.unpublished,
            source: Box::new(source),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impossible_comments_are_named() {
        let good = ReviewLineComment::new("a.rs", 3, "x");
        let with = |change: fn(&mut ReviewLineComment)| {
            let mut bad = good.clone();
            change(&mut bad);
            check_comments(&[good.clone(), bad])
                .unwrap_err()
                .to_string()
        };
        for error in [
            with(|c| c.path = " ".into()),
            with(|c| c.body = "\n".into()),
            with(|c| c.line = 0),
            with(|c| c.start_line = Some(0)),
            with(|c| c.start_line = Some(4)),
        ] {
            assert!(error.contains("line comment 2"), "{error}");
        }
        check_comments(&[good.clone().from_line(3), good.clone().from_line(1)]).unwrap();
        // One line is not a range.
        assert_eq!(good.clone().from_line(3).range_start(), None);
        assert_eq!(good.from_line(2).range_start(), Some(2));
    }

    #[test]
    fn a_partial_review_says_what_is_there() {
        let written = Written::of(&[]);
        let plain = written.fail(Error::NotFound("x".into()));
        assert!(matches!(plain, Error::NotFound(_)));
        let written = Written {
            posted: vec!["11".into(), "12".into()],
            total: 3,
            ..Default::default()
        };
        let text = written.fail(Error::NotFound("x".into())).to_string();
        for part in ["2 of 3", "11, 12", "not the verdict", "x"] {
            assert!(text.contains(part), "{text}");
        }
    }

    /// A misspelled field must not turn a range into a comment on one line.
    #[test]
    fn unknown_fields_are_refused() {
        let parse = |json: &str| serde_json::from_str::<ReviewLineComment>(json);
        let comment = parse(r#"{"path":"a","line":3,"body":"x"}"#).unwrap();
        assert_eq!(comment, ReviewLineComment::new("a", 3, "x"));
        let old = parse(r#"{"path":"a","line":3,"start_line":1,"side":"old","body":"x"}"#);
        assert!(old.unwrap().is_old_side());
        assert!(parse(r#"{"path":"a","line":3,"startLine":1,"body":"x"}"#).is_err());
    }
}
