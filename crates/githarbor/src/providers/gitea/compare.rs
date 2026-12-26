//! The files of a comparison, which Gitea and older versions of Forgejo leave out of their answer.

use std::collections::BTreeMap;

use super::types::GtCommit;
use crate::git_header::{header_path, header_paths, unquoted};
use crate::model::DiffFile;

/// The files of a diff that Git made.
pub(super) fn files_of_diff(diff: &str) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    let mut in_hunks = false;
    // Lines of files start with ' ', '+', '-' or '\\', so the headers are easy to tell.
    for line in diff.split_inclusive('\n') {
        let text = line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = text.strip_prefix("diff --git ") {
            in_hunks = false;
            files.push(DiffFile {
                path: header_paths(rest).1,
                status: "modified".to_string(),
                additions: 0,
                deletions: 0,
                patch: None,
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        in_hunks |= line.starts_with("@@ ");
        if in_hunks {
            match line.as_bytes()[0] {
                b'+' => file.additions += 1,
                b'-' => file.deletions += 1,
                _ => {}
            }
            file.patch.get_or_insert_default().push_str(line);
        } else if text.starts_with("new file mode ") {
            file.status = "added".to_string();
        } else if text.starts_with("deleted file mode ") {
            file.status = "deleted".to_string();
        } else if let Some(path) = text.strip_prefix("rename to ") {
            file.status = "renamed".to_string();
            file.path = unquoted(path);
        } else if let Some(path) = text.strip_prefix("copy to ") {
            file.status = "copied".to_string();
            file.path = unquoted(path);
        } else if let Some(path) = text.strip_prefix("+++ ")
            && path != "/dev/null"
        {
            file.path = header_path(path);
        }
    }
    files
}

/// What the commits (newest first) say about the files: their names, but not how many lines changed.
pub(super) fn files_of_commits(commits: &[GtCommit]) -> Vec<DiffFile> {
    let mut files: BTreeMap<&str, &str> = BTreeMap::new();
    for file in commits.iter().rev().flat_map(|c| c.files.iter().flatten()) {
        let now = file.status.as_deref().unwrap_or("modified");
        let removed = matches!(now, "removed" | "deleted");
        match files.get(file.filename.as_str()).copied() {
            Some("added") if removed => {
                files.remove(file.filename.as_str());
            }
            Some("added") => {}
            Some("removed" | "deleted") if !removed => {
                files.insert(&file.filename, "modified");
            }
            _ => {
                files.insert(&file.filename, now);
            }
        }
    }
    let files = files.into_iter().map(|(path, status)| DiffFile {
        path: path.to_string(),
        status: status.to_string(),
        additions: 0,
        deletions: 0,
        patch: None,
    });
    files.collect()
}
