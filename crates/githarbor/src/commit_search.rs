//! Search in the messages of listed commits, for forges whose own search lacks a filter.

use crate::error::{Error, Result};
use crate::model::Commit;

/// Commits that are read for one search.
pub(crate) const MAX_COMMITS: usize = 5000;

/// Whether a message has every word of the query, in any case and without quotes.
pub(crate) fn matches(message: &str, query: &str) -> bool {
    let message = message.to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| message.contains(word.trim_matches('"')))
}

/// The commits that match. An error when there may be more `beyond` the ones that were read.
pub(crate) fn found(
    read: Vec<Commit>,
    query: &str,
    limit: Option<usize>,
    beyond: bool,
) -> Result<Vec<Commit>> {
    let read_count = read.len();
    let mut found: Vec<Commit> = read
        .into_iter()
        .filter(|commit| matches(&commit.message, query))
        .collect();
    let limit = limit.unwrap_or(usize::MAX);
    if beyond && found.len() < limit {
        let hint = match found.len() {
            0 => "none of them matches".to_string(),
            n => format!("{n} of them match, so use a `limit` of at most {n} to get them"),
        };
        return Err(Error::Validation(format!(
            "the search was stopped after the newest {read_count} commits with this branch and \
             path: {hint}"
        )));
    }
    found.truncate(limit);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(message: &str) -> Commit {
        Commit {
            sha: String::new(),
            message: message.into(),
            author: None,
            committer: None,
            created_at: None,
            parents: Vec::new(),
            url: None,
            verified: false,
            stats: None,
            files_changed: Vec::new(),
        }
    }

    #[test]
    fn an_incomplete_search_is_an_error() {
        let read = || {
            vec![
                commit("Fix: a typo"),
                commit("docs"),
                commit("fix typo\n\nx"),
            ]
        };
        let search = |limit, beyond| found(read(), "\"FIX typo\"", limit, beyond);
        assert_eq!(search(None, false).unwrap().len(), 2);
        assert_eq!(search(Some(1), false).unwrap().len(), 1);
        assert_eq!(search(Some(2), true).unwrap().len(), 2);
        let error = search(Some(3), true).unwrap_err().to_string();
        assert!(error.contains("newest 3 commits"), "{error}");
        assert!(error.contains("`limit` of at most 2"), "{error}");
    }
}
