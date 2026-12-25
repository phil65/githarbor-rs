//! Diffs of merge requests, with the files that the paged endpoint leaves out because of their size.

use std::collections::HashMap;

use super::GitLabRepository;
use super::types::GlDiff;
use crate::error::Result;

/// The default size from which GitLab leaves out the diff of a file.
const MAX_PATCH_BYTES: usize = 200 * 1024;

/// How much of the raw diff is read. That of one merge request can have hundreds of megabytes.
pub(super) const MAX_RAW_BYTES: usize = 32 * 1024 * 1024;

pub(super) struct FileDiff {
    pub(super) file: GlDiff,
    /// `None` when GitLab left them out and they could not be read otherwise, or not in full.
    pub(super) hunks: Option<String>,
}

impl FileDiff {
    /// The hunks for a list of files, which are not for the largest ones.
    pub(super) fn into_patch(self) -> Option<String> {
        let too_large = |hunks: &str| self.file.is_left_out() && hunks.len() > MAX_PATCH_BYTES;
        self.hunks.filter(|hunks| !too_large(hunks))
    }
}

impl GitLabRepository {
    pub(super) async fn merge_request_diffs(&self, number: u64) -> Result<Vec<FileDiff>> {
        let path = self.project_path(&format!("/merge_requests/{number}/diffs"));
        let files: Vec<GlDiff> = self.http.paginate_next_page(&path, &[], None).await?;
        let raw = if files.iter().any(GlDiff::is_left_out) {
            // Without limits, but not known to older versions.
            let path = self.project_path(&format!("/merge_requests/{number}/raw_diffs"));
            self.http
                .get_text_up_to(&path, MAX_RAW_BYTES)
                .await
                .inspect_err(|error| tracing::warn!(number, %error, "diffs left out"))
                .ok()
        } else {
            None
        };
        let whole = raw.as_ref().is_some_and(|(_, whole)| *whole);
        let all = raw.as_ref().map(|(text, whole)| {
            let end = if *whole {
                text.len()
            } else {
                // The last file may be cut.
                text.rfind("\ndiff --git ").map_or(0, |at| at + 1)
            };
            hunks_by_path(&text[..end])
        });
        let complete = |file: GlDiff| {
            let hunks = if file.is_left_out() {
                let found = all.as_ref().and_then(|all| all.get(&file.new_path));
                found.map(ToString::to_string).or_else(|| {
                    // Nothing in the raw diff either: an empty file or a new mode.
                    let nothing = whole && file.collapsed.or(file.too_large).is_none();
                    nothing.then(String::new)
                })
            } else {
                file.diff.clone()
            };
            FileDiff { file, hunks }
        };
        Ok(files.into_iter().map(complete).collect())
    }
}

/// The hunks of each file of a Git diff.
fn hunks_by_path(diff: &str) -> HashMap<String, &str> {
    let mut found = HashMap::new();
    let (mut start, mut path) = (None, None);
    let mut position = 0;
    // Lines of a hunk start with a space, a sign or a backslash.
    for line in diff.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            if let (Some(path), Some(start)) = (path.take(), start.take()) {
                found.insert(path, &diff[start..position]);
            }
        } else if start.is_none() {
            if line.starts_with("@@ ") {
                start = Some(position);
            } else if let Some(name) = line.strip_prefix("--- ").and_then(|n| name(n, "a/")) {
                path = Some(name);
            } else if let Some(name) = line.strip_prefix("+++ ").and_then(|n| name(n, "b/")) {
                path = Some(name);
            }
        }
        position += line.len();
    }
    if let (Some(path), Some(start)) = (path, start) {
        found.insert(path, &diff[start..]);
    }
    found
}

/// The path in a `---` or `+++` line, `None` for `/dev/null`. Git quotes some, and ends one that has
/// a space with a tab.
fn name(line: &str, prefix: &str) -> Option<String> {
    let line = line.trim_end_matches(['\r', '\n']);
    let line = line.strip_suffix('\t').unwrap_or(line);
    let Some(quoted) = line.strip_prefix('"').and_then(|l| l.strip_suffix('"')) else {
        return line.strip_prefix(prefix).map(str::to_string);
    };
    let mut bytes = Vec::with_capacity(quoted.len());
    let mut rest = quoted.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        bytes.push(match rest.next()? {
            b'a' => 7,
            b'b' => 8,
            b't' => b'\t',
            b'n' => b'\n',
            b'v' => 11,
            b'f' => 12,
            b'r' => b'\r',
            digit @ b'0'..=b'3' => {
                let mut octal = || rest.next().map(|b| b.wrapping_sub(b'0') & 7);
                (digit - b'0') * 64 + octal()? * 8 + octal()?
            }
            other => other,
        });
    }
    let path = String::from_utf8(bytes).ok()?;
    path.strip_prefix(prefix).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunks_are_found_by_path() {
        let diff = concat!(
            "diff --git a/a b.txt b/a b.txt\nindex 1..2 100644\n--- a/a b.txt\t\n+++ b/a b.txt\t\n",
            "@@ -1,2 +1,2 @@ x\n--- a/no.txt\n+++ b/no.txt\n diff --git a/no b/no\r\n",
            "diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n",
            "diff --git \"a/\\303\\274\\\".txt\" \"b/\\303\\274\\\".txt\"\nnew file mode 100644\n",
            "--- /dev/null\n+++ \"b/\\303\\274\\\".txt\"\n@@ -0,0 +1 @@\n+x\n",
            "\\ No newline at end of file\n",
            "diff --git a/gone b/gone\ndeleted file mode 100644\n--- a/gone\n+++ /dev/null\n",
            "@@ -1 +0,0 @@\n-x\n",
        );
        let found = hunks_by_path(diff);
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(
            found["a b.txt"],
            "@@ -1,2 +1,2 @@ x\n--- a/no.txt\n+++ b/no.txt\n diff --git a/no b/no\r\n"
        );
        assert_eq!(
            found["\u{fc}\".txt"],
            "@@ -0,0 +1 @@\n+x\n\\ No newline at end of file\n"
        );
        assert_eq!(found["gone"], "@@ -1 +0,0 @@\n-x\n");
    }
}
