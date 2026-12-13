//! Unified diffs built from blobs: Azure DevOps has no endpoint that returns one.

use std::time::Duration;

use similar::{Algorithm, TextDiff};

use super::types::ChangedFile;
use crate::model::DiffFile;

/// Bytes inspected for a NUL to tell binary from text, as Git does.
const BINARY_SNIFF: usize = 8000;

/// Bound for one file; past it the algorithm falls back to a coarser (still correct) diff.
const DIFF_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub(super) struct FileDiff {
    path: String,
    status: &'static str,
    additions: u64,
    deletions: u64,
    /// `diff --git ...` up to the first hunk.
    header: String,
    /// Hunks only; `None` for binary files, submodules and pure renames.
    hunks: Option<String>,
}

impl FileDiff {
    pub fn section(&self) -> String {
        format!("{}{}", self.header, self.hunks.as_deref().unwrap_or(""))
    }

    pub fn to_model(&self) -> DiffFile {
        DiffFile {
            path: self.path.clone(),
            status: self.status.to_string(),
            additions: self.additions,
            deletions: self.deletions,
            patch: self.hunks.clone(),
        }
    }
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(BINARY_SNIFF)].contains(&0)
}

/// Path with prefix, C-quoted like Git (with `core.quotePath=false`) when it needs to be.
fn quoted(prefix: &str, path: &str) -> String {
    let full = format!("{prefix}{path}");
    if !full
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '\\'))
    {
        return full;
    }
    let mut out = String::from("\"");
    for c in full.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let mut buf = [0; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("\\{b:03o}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `--- ` / `+++ ` operand: Git ends an unquoted name that holds a space with a tab.
fn marker(prefix: &str, path: &str) -> String {
    let name = quoted(prefix, path);
    if name.contains(' ') && !name.starts_with('"') {
        format!("{name}\t")
    } else {
        name
    }
}

/// Diff one changed file from its two blobs (empty for the missing side).
///
/// Azure DevOps does not report file modes, so added and deleted files are written as regular
/// files (`100644`).
pub(super) fn file_diff(file: &ChangedFile, old: &[u8], new: &[u8]) -> FileDiff {
    let old_path = file.old_path.as_deref().unwrap_or(&file.path);
    let mut header = format!(
        "diff --git {} {}\n",
        quoted("a/", old_path),
        quoted("b/", &file.path)
    );
    match file.status {
        "added" => header.push_str("new file mode 100644\n"),
        "removed" => header.push_str("deleted file mode 100644\n"),
        "renamed" => header.push_str(&format!(
            "rename from {}\nrename to {}\n",
            quoted("", old_path),
            quoted("", &file.path)
        )),
        _ => {}
    }
    let mut diff = FileDiff {
        path: file.path.clone(),
        status: file.status,
        additions: 0,
        deletions: 0,
        header,
        hunks: None,
    };
    if old == new || file.submodule {
        return diff;
    }
    let from = if file.status == "added" {
        "/dev/null".to_string()
    } else {
        marker("a/", old_path)
    };
    let to = if file.status == "removed" {
        "/dev/null".to_string()
    } else {
        marker("b/", &file.path)
    };
    if is_binary(old) || is_binary(new) {
        diff.header.push_str(&format!(
            "Binary files {} and {} differ\n",
            from.trim_end(),
            to.trim_end()
        ));
        return diff;
    }

    // Compared as bytes: two different non-UTF-8 lines may look the same once decoded.
    let text_diff = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .timeout(DIFF_TIMEOUT)
        .diff_lines(old, new);
    for change in text_diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Insert => diff.additions += 1,
            similar::ChangeTag::Delete => diff.deletions += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    diff.header.push_str(&format!("--- {from}\n+++ {to}\n"));
    let mut hunks = Vec::new();
    // Writing to memory cannot fail.
    let _ = text_diff
        .unified_diff()
        .context_radius(3)
        .to_writer(&mut hunks);
    diff.hunks = Some(String::from_utf8_lossy(&hunks).into_owned());
    diff
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, old_path: Option<&str>, status: &'static str) -> ChangedFile {
        ChangedFile {
            path: path.into(),
            old_path: old_path.map(Into::into),
            status,
            old_blob: None,
            new_blob: None,
            submodule: false,
        }
    }

    #[test]
    fn renders_git_style_sections() {
        let d = file_diff(
            &file("a.txt", None, "modified"),
            b"1\n2\n3\n",
            b"1\nx\n3\n4",
        );
        assert_eq!((d.additions, d.deletions), (2, 1));
        assert_eq!(
            d.section(),
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n\
             @@ -1,3 +1,4 @@\n 1\n-2\n+x\n 3\n+4\n\\ No newline at end of file\n"
        );
        assert!(d.to_model().patch.unwrap().starts_with("@@ -1,3 +1,4 @@"));

        let d = file_diff(&file("my file.txt", None, "added"), b"", b"hi\n");
        assert_eq!(
            d.section(),
            "diff --git a/my file.txt b/my file.txt\nnew file mode 100644\n\
             --- /dev/null\n+++ b/my file.txt\t\n@@ -0,0 +1 @@\n+hi\n"
        );

        let d = file_diff(&file("a\"b", None, "removed"), b"x\n", b"");
        assert!(d.section().starts_with(
            "diff --git \"a/a\\\"b\" \"b/a\\\"b\"\ndeleted file mode 100644\n--- \"a/a\\\"b\"\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n"
        ), "{}", d.section());
    }

    #[test]
    fn renames_binaries_and_crlf() {
        let d = file_diff(&file("new", Some("old"), "renamed"), b"same", b"same");
        assert_eq!(
            d.section(),
            "diff --git a/old b/new\nrename from old\nrename to new\n"
        );
        assert!(d.to_model().patch.is_none());

        let d = file_diff(&file("a.png", None, "modified"), b"\0a", b"\0b");
        assert!(
            d.section()
                .ends_with("Binary files a/a.png and b/a.png differ\n")
        );
        assert_eq!((d.additions, d.deletions), (0, 0));

        // Latin-1: both lines decode to the same text, but they are a change.
        let d = file_diff(
            &file("l", None, "modified"),
            b"x\ncaf\xe9\n",
            b"x\ncaf\xe8\n",
        );
        assert_eq!((d.additions, d.deletions), (1, 1));
        let expected = "@@ -1,2 +1,2 @@\n x\n-caf\u{fffd}\n+caf\u{fffd}\n";
        assert!(d.section().ends_with(expected), "{}", d.section());

        // A change of line endings only is a change.
        let d = file_diff(&file("c", None, "modified"), b"a\r\n", b"a\n");
        assert_eq!((d.additions, d.deletions), (1, 1));
    }

    #[cfg(feature = "diff")]
    #[test]
    fn sections_round_trip_through_the_diff_parser() {
        let (old, new) = ("a\nb\nc\nd\ne\nf\ng\nh\n", "a\nB\nc\nd\ne\nf\ng\nh\ni\n");
        let d = file_diff(
            &file("dir/my file.rs", None, "modified"),
            old.as_bytes(),
            new.as_bytes(),
        );
        let parsed = crate::diff::parse_unified_diff(&d.section()).unwrap();
        assert_eq!(parsed[0].path, "dir/my file.rs");
        assert_eq!(
            crate::diff::apply_hunks(old, &parsed[0].hunks).unwrap(),
            new
        );
    }
}
