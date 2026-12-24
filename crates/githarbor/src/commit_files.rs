//! Checks for a commit that changes several files.

use std::collections::HashSet;

use crate::error::{Error, Result};
#[cfg(any(feature = "github", feature = "gitlab", feature = "gitea"))]
use crate::model::Branch;
use crate::model::{CommitFiles, FileChange};

/// What providers rely on: something to do, and one change per clean path.
pub(crate) fn check(req: &CommitFiles) -> Result<()> {
    crate::head::parse_expected(&req.expected_head_sha)?;
    if req.branch.trim().is_empty() {
        return Err(Error::Validation("branch must not be empty".to_string()));
    }
    if req.message.trim().is_empty() {
        return Err(Error::Validation("message must not be empty".to_string()));
    }
    if req.changes.is_empty() {
        return Err(Error::Validation(
            "there are no changes to commit".to_string(),
        ));
    }
    let mut seen = HashSet::new();
    for change in &req.changes {
        let path = change.path();
        // `.git` in any case: Git refuses it, as some file systems do not tell them apart.
        let clean = path
            .split('/')
            .all(|name| !matches!(name, "" | "." | "..") && !name.eq_ignore_ascii_case(".git"));
        if !clean || path.contains('\0') {
            return Err(Error::Validation(format!(
                "'{path}' is not a path of a file relative to the root of the repository"
            )));
        }
        if !seen.insert(path) {
            return Err(Error::Validation(format!("'{path}' is changed twice")));
        }
    }
    // A file cannot become a directory in one commit: the forges do not agree on what that does.
    for change in &req.changes {
        let path = change.path();
        let parent = path
            .match_indices('/')
            .map(|(end, _)| &path[..end])
            .find(|parent| seen.contains(parent));
        if let (FileChange::Write { .. }, Some(parent)) = (change, parent) {
            return Err(Error::Validation(format!(
                "'{parent}' cannot be a file and the directory of '{path}' in one commit"
            )));
        }
    }
    Ok(())
}

/// Compare with the head the branch has now and return that head in full.
#[cfg(any(feature = "github", feature = "gitlab", feature = "gitea"))]
pub(crate) fn confirm_branch(expected: &str, branch: &Branch) -> Result<String> {
    let expected = crate::head::parse_expected(expected)?;
    if branch.sha.to_ascii_lowercase().starts_with(&expected) {
        return Ok(branch.sha.clone());
    }
    Err(Error::HeadMoved {
        expected,
        actual: Some(branch.sha.clone()),
    })
}
