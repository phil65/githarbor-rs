use chrono::Utc;

use crate::error::{Error, Result};
use crate::model::{CreatePullRequest, CreatePullRequestFromDiff, PullRequest};
use crate::traits::ForgeRepository;

/// Kind of file change represented by a unified diff entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed { old_path: String },
}

/// Single line inside a unified diff hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HunkLine {
    Context(String),
    Remove(String),
    Add(String),
}

/// A single `@@ -a,b +c,d @@` hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub lines: Vec<HunkLine>,
}

/// Parsed unified diff for a single file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    pub path: String,
    pub kind: FileChangeKind,
    pub hunks: Vec<Hunk>,
}

/// Which side of a file entry has the mark `\ No newline at end of file`.
#[derive(Debug, Clone, Copy, Default)]
struct NoFinalNewline {
    old: bool,
    new: bool,
}

fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut raw_bytes = Vec::with_capacity(inner.len());
        let bytes = inner.as_bytes();
        let mut idx = 0;
        while idx < bytes.len() {
            if bytes[idx] == b'\\' && idx + 1 < bytes.len() {
                match bytes[idx + 1] {
                    b'"' => {
                        raw_bytes.push(b'"');
                        idx += 2;
                    }
                    b'\\' => {
                        raw_bytes.push(b'\\');
                        idx += 2;
                    }
                    b't' => {
                        raw_bytes.push(b'\t');
                        idx += 2;
                    }
                    b'n' => {
                        raw_bytes.push(b'\n');
                        idx += 2;
                    }
                    b'r' => {
                        raw_bytes.push(b'\r');
                        idx += 2;
                    }
                    b'0'..=b'3'
                        if idx + 3 < bytes.len()
                            && matches!(bytes[idx + 2], b'0'..=b'7')
                            && matches!(bytes[idx + 3], b'0'..=b'7') =>
                    {
                        let val = ((bytes[idx + 1] - b'0') << 6)
                            | ((bytes[idx + 2] - b'0') << 3)
                            | (bytes[idx + 3] - b'0');
                        raw_bytes.push(val);
                        idx += 4;
                    }
                    other => {
                        raw_bytes.push(b'\\');
                        raw_bytes.push(other);
                        idx += 2;
                    }
                }
            } else {
                raw_bytes.push(bytes[idx]);
                idx += 1;
            }
        }
        return String::from_utf8_lossy(&raw_bytes).into_owned();
    }
    trimmed.to_string()
}

fn strip_diff_prefix(raw: &str) -> String {
    let before_tab = raw.split('\t').next().unwrap_or(raw).trim();
    if before_tab == "/dev/null" {
        return "/dev/null".to_string();
    }
    let unquoted = unquote_git_path(before_tab);
    unquoted
        .strip_prefix("a/")
        .or_else(|| unquoted.strip_prefix("b/"))
        .unwrap_or(&unquoted)
        .to_string()
}

fn take_quoted_token(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Some((&s[..=i], s[i + 1..].trim_start()));
        }
        i += 1;
    }
    None
}

fn parse_diff_git_header(rest: &str) -> (String, String) {
    let rest = rest.trim();
    if let Some((first, rem)) = take_quoted_token(rest) {
        let second = take_quoted_token(rem).map_or(rem, |(tok, _)| tok);
        return (strip_diff_prefix(first), strip_diff_prefix(second));
    }
    if rest.ends_with('"')
        && let Some(pos) = rest.find(" \"")
    {
        return (
            strip_diff_prefix(&rest[..pos]),
            strip_diff_prefix(&rest[pos + 1..]),
        );
    }
    // Common case where old and new paths are identical: `a/<p> b/<p>`.
    if rest.starts_with("a/") && rest.len() >= 5 && (rest.len() - 5).is_multiple_of(2) {
        let p_len = (rest.len() - 5) / 2;
        if rest.is_char_boundary(2 + p_len)
            && rest.is_char_boundary(5 + p_len)
            && &rest[2 + p_len..5 + p_len] == " b/"
            && rest[2..2 + p_len] == rest[5 + p_len..]
        {
            let p = rest[2..2 + p_len].to_string();
            return (p.clone(), p);
        }
    }
    if let Some((left, right)) = rest.strip_prefix("a/").and_then(|s| s.split_once(" b/")) {
        return (left.to_string(), right.to_string());
    }
    let mut parts = rest.split_whitespace();
    let old = parts.next().map(strip_diff_prefix).unwrap_or_default();
    let new = parts.next().map(strip_diff_prefix).unwrap_or_default();
    (old, new)
}

fn parse_range(part: &str) -> Result<(usize, usize)> {
    let part = part.trim_start_matches(['-', '+']);
    if let Some((start_s, count_s)) = part.split_once(',') {
        let start = start_s
            .parse::<usize>()
            .map_err(|_| Error::Diff(format!("invalid hunk start '{part}'")))?;
        let count = count_s
            .parse::<usize>()
            .map_err(|_| Error::Diff(format!("invalid hunk count '{part}'")))?;
        Ok((start, count))
    } else {
        let start = part
            .parse::<usize>()
            .map_err(|_| Error::Diff(format!("invalid hunk start '{part}'")))?;
        Ok((start, 1))
    }
}

fn parse_hunk_header(line: &str) -> Result<(usize, usize, usize, usize)> {
    let inner = line
        .strip_prefix("@@ ")
        .and_then(|rest| rest.split(" @@").next())
        .ok_or_else(|| Error::Diff(format!("malformed hunk header: '{line}'")))?;
    let mut parts = inner.split_whitespace();
    let old_part = parts
        .next()
        .ok_or_else(|| Error::Diff(format!("missing old range in '{line}'")))?;
    let new_part = parts
        .next()
        .ok_or_else(|| Error::Diff(format!("missing new range in '{line}'")))?;
    let (old_start, old_count) = parse_range(old_part)?;
    let (new_start, new_count) = parse_range(new_part)?;
    Ok((old_start, old_count, new_start, new_count))
}

/// `converted`: every line of the diff got a CR, also those of Git.
fn parse_hunks(
    lines: &[&str],
    i: &mut usize,
    converted: bool,
) -> Result<(Vec<Hunk>, NoFinalNewline)> {
    let mut hunks = Vec::new();
    let mut no_newline = NoFinalNewline::default();
    while *i < lines.len() && lines[*i].starts_with("@@ ") {
        let (old_start, old_count, new_start, new_count) = parse_hunk_header(lines[*i])?;
        *i += 1;
        let mut hunk_lines = Vec::new();
        let mut old_rem = old_count;
        let mut new_rem = new_count;
        while *i < lines.len() {
            let mut l = lines[*i];
            if converted {
                l = l.strip_suffix('\r').unwrap_or(l);
            }
            if l.starts_with('\\') {
                // "\ No newline at end of file", about the line before.
                match hunk_lines.last() {
                    Some(HunkLine::Remove(_)) => no_newline.old = true,
                    Some(HunkLine::Add(_)) => no_newline.new = true,
                    // The same on both sides, so the file stays as it is.
                    Some(HunkLine::Context(_)) | None => {}
                }
                *i += 1;
                continue;
            }
            if old_rem == 0 && new_rem == 0 {
                break;
            }
            if let Some(rest) = l.strip_prefix(' ') {
                hunk_lines.push(HunkLine::Context(rest.to_string()));
                old_rem = old_rem.saturating_sub(1);
                new_rem = new_rem.saturating_sub(1);
            } else if let Some(rest) = l.strip_prefix('-') {
                if old_rem == 0 {
                    break;
                }
                hunk_lines.push(HunkLine::Remove(rest.to_string()));
                old_rem = old_rem.saturating_sub(1);
            } else if let Some(rest) = l.strip_prefix('+') {
                if new_rem == 0 {
                    break;
                }
                hunk_lines.push(HunkLine::Add(rest.to_string()));
                new_rem = new_rem.saturating_sub(1);
            } else if matches!(l, "" | "\r") && old_rem > 0 && new_rem > 0 {
                hunk_lines.push(HunkLine::Context(l.to_string()));
                old_rem = old_rem.saturating_sub(1);
                new_rem = new_rem.saturating_sub(1);
            } else {
                break;
            }
            *i += 1;
        }
        hunks.push(Hunk {
            old_start,
            old_count,
            new_start,
            new_count,
            lines: hunk_lines,
        });
    }
    Ok((hunks, no_newline))
}

fn parse_unified_headers_and_hunks(
    lines: &[&str],
    i: &mut usize,
) -> Result<(FilePatch, NoFinalNewline)> {
    let old_path = strip_diff_prefix(&lines[*i][4..]);
    *i += 1;
    if *i >= lines.len() || !lines[*i].starts_with("+++ ") {
        return Err(Error::Diff(format!(
            "expected '+++ ' header after '--- {old_path}'"
        )));
    }
    let new_path = strip_diff_prefix(&lines[*i][4..]);
    // Git ends its own lines with LF. When this one has a CR, the whole diff was converted.
    let converted = lines[*i].ends_with('\r');
    *i += 1;

    let (kind, path) = if old_path == "/dev/null" {
        (FileChangeKind::Added, new_path)
    } else if new_path == "/dev/null" {
        (FileChangeKind::Deleted, old_path)
    } else if old_path != new_path {
        (FileChangeKind::Renamed { old_path }, new_path)
    } else {
        (FileChangeKind::Modified, new_path)
    };

    let (hunks, no_newline) = parse_hunks(lines, i, converted)?;
    Ok((FilePatch { path, kind, hunks }, no_newline))
}

/// Parse a unified diff string into per-file patches.
///
/// A line keeps the `\r` of a CRLF line ending. The marks for a missing final newline are not in the
/// result.
pub fn parse_unified_diff(diff: &str) -> Result<Vec<FilePatch>> {
    Ok(parse_files(diff)?.into_iter().map(|(p, _)| p).collect())
}

fn parse_files(diff: &str) -> Result<Vec<(FilePatch, NoFinalNewline)>> {
    let lines: Vec<&str> = diff
        .strip_suffix('\n')
        .unwrap_or(diff)
        .split('\n')
        .collect();
    let mut patches = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let (git_old, git_new) = parse_diff_git_header(rest);
            i += 1;

            let mut new_file_mode = false;
            let mut deleted_file_mode = false;
            let mut mode_change = false;
            let mut rename_from: Option<String> = None;
            let mut rename_to: Option<String> = None;
            let mut copy_from: Option<String> = None;
            let mut copy_to: Option<String> = None;
            let mut is_binary = false;
            let mut special = None;

            while i < lines.len()
                && !lines[i].starts_with("diff --git ")
                && !lines[i].starts_with("--- ")
            {
                let h = lines[i].trim_end();
                if h.starts_with("new file mode ") || h.starts_with("index ") {
                    if h.ends_with(" 120000") {
                        special = Some("symbolic link");
                    } else if h.ends_with(" 160000") {
                        special = Some("submodule");
                    }
                }
                if h.starts_with("new file mode ") {
                    new_file_mode = true;
                } else if h.starts_with("deleted file mode ") {
                    deleted_file_mode = true;
                } else if h.starts_with("old mode ") || h.starts_with("new mode ") {
                    mode_change = true;
                } else if let Some(p) = h.strip_prefix("rename from ") {
                    rename_from = Some(unquote_git_path(p));
                } else if let Some(p) = h.strip_prefix("rename to ") {
                    rename_to = Some(unquote_git_path(p));
                } else if let Some(p) = h.strip_prefix("copy from ") {
                    copy_from = Some(unquote_git_path(p));
                } else if let Some(p) = h.strip_prefix("copy to ") {
                    copy_to = Some(unquote_git_path(p));
                } else if h.starts_with("Binary files ") || h == "GIT binary patch" {
                    is_binary = true;
                    break;
                }
                i += 1;
            }

            if is_binary {
                let target = rename_to
                    .as_deref()
                    .or(copy_to.as_deref())
                    .unwrap_or(&git_new);
                return Err(Error::Diff(format!(
                    "binary file change is not supported: '{target}'"
                )));
            }
            // Their text would become the content of a regular file.
            if let Some(what) = special {
                return Err(Error::Diff(format!(
                    "{what} change is not supported: '{git_new}'"
                )));
            }
            if copy_from.is_some() || copy_to.is_some() {
                let from = copy_from.as_deref().unwrap_or(&git_old);
                let to = copy_to.as_deref().unwrap_or(&git_new);
                return Err(Error::Diff(format!(
                    "file copy is not supported: '{from}' -> '{to}'"
                )));
            }

            if i < lines.len() && lines[i].starts_with("--- ") {
                let (mut patch, no_newline) = parse_unified_headers_and_hunks(&lines, &mut i)?;
                if let (Some(old_path), Some(new_path)) = (rename_from, rename_to) {
                    patch.kind = FileChangeKind::Renamed { old_path };
                    patch.path = new_path;
                }
                patches.push((patch, no_newline));
            } else if let (Some(old_path), Some(new_path)) = (rename_from, rename_to) {
                patches.push((
                    FilePatch {
                        path: new_path,
                        kind: FileChangeKind::Renamed { old_path },
                        hunks: Vec::new(),
                    },
                    NoFinalNewline::default(),
                ));
            } else if new_file_mode {
                patches.push((
                    FilePatch {
                        path: git_new,
                        kind: FileChangeKind::Added,
                        hunks: Vec::new(),
                    },
                    NoFinalNewline::default(),
                ));
            } else if deleted_file_mode {
                patches.push((
                    FilePatch {
                        path: git_old,
                        kind: FileChangeKind::Deleted,
                        hunks: Vec::new(),
                    },
                    NoFinalNewline::default(),
                ));
            } else if mode_change {
                return Err(Error::Diff(format!(
                    "file mode change is not supported: '{git_new}'"
                )));
            }
            continue;
        }

        if line.starts_with("Binary files ") || line.trim_end() == "GIT binary patch" {
            return Err(Error::Diff(format!(
                "binary file change is not supported: {line}"
            )));
        }

        if line.starts_with("--- ") {
            patches.push(parse_unified_headers_and_hunks(&lines, &mut i)?);
            continue;
        }

        i += 1;
    }

    if patches.is_empty() {
        return Err(Error::Diff("no file patches found in diff".into()));
    }
    Ok(patches)
}

/// Line of a file or a diff without its line ending.
fn without_cr(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

/// A line of the new text, up to its LF.
enum NewLine<'a> {
    /// Line of the original text with this index.
    Kept(usize),
    /// Added before the line of the original text with this index.
    Added(&'a str, usize),
}

/// Apply parsed hunks to the original text of a file, returning the updated text.
///
/// Line endings are those of the diff. Where its lines match the original ones only without the
/// `\r`, added lines get the ending of the line next to them. A final newline stays as it is, as
/// the hunks do not say whether it changes.
pub fn apply_hunks(original: &str, hunks: &[Hunk]) -> Result<String> {
    apply(original, hunks, None)
}

/// [`apply_hunks`] with what the diff says about the final newline.
fn apply(original: &str, hunks: &[Hunk], marks: Option<NoFinalNewline>) -> Result<String> {
    let orig_lines: Vec<&str> = if original.is_empty() {
        Vec::new()
    } else {
        original
            .strip_suffix('\n')
            .unwrap_or(original)
            .split('\n')
            .collect()
    };
    let had_trailing_newline = original.ends_with('\n');
    let has_ending = |idx: usize| idx + usize::from(!had_trailing_newline) < orig_lines.len();

    let mut out: Vec<NewLine> = Vec::with_capacity(orig_lines.len());
    let mut orig_idx: usize = 0; // 0-based index into orig_lines
    // Whether there were lines to compare, and all had the same ending in the diff.
    let (mut compared, mut same_endings) = (false, true);

    for hunk in hunks {
        // In unified diff format, when `old_count == 0` (zero-context insertion), `old_start`
        // denotes the 1-based line *after* which to insert (`0` = before line 1).
        let target_idx = if hunk.old_count == 0 {
            hunk.old_start
        } else {
            hunk.old_start.saturating_sub(1)
        };
        if target_idx < orig_idx {
            return Err(Error::Diff("overlapping hunks in patch".into()));
        }
        if target_idx > orig_lines.len() {
            return Err(Error::Diff(format!(
                "hunk start line {} exceeds file length {}",
                hunk.old_start,
                orig_lines.len()
            )));
        }

        out.extend((orig_idx..target_idx).map(NewLine::Kept));
        orig_idx = target_idx;

        for hl in &hunk.lines {
            match hl {
                HunkLine::Context(expected) => {
                    let actual = orig_lines.get(orig_idx).ok_or_else(|| {
                        Error::Diff(format!(
                            "unexpected EOF while matching context line '{expected}'"
                        ))
                    })?;
                    if without_cr(actual) != without_cr(expected) {
                        return Err(Error::Diff(format!(
                            "context mismatch at line {}: expected '{}', found '{}'",
                            orig_idx + 1,
                            expected,
                            actual
                        )));
                    }
                    if has_ending(orig_idx) {
                        (compared, same_endings) = (true, same_endings && actual == expected);
                    }
                    out.push(NewLine::Kept(orig_idx));
                    orig_idx += 1;
                }
                HunkLine::Remove(expected) => {
                    let actual = orig_lines.get(orig_idx).ok_or_else(|| {
                        Error::Diff(format!("unexpected EOF while removing line '{expected}'"))
                    })?;
                    if without_cr(actual) != without_cr(expected) {
                        return Err(Error::Diff(format!(
                            "deletion mismatch at line {}: expected '{}', found '{}'",
                            orig_idx + 1,
                            expected,
                            actual
                        )));
                    }
                    if has_ending(orig_idx) {
                        (compared, same_endings) = (true, same_endings && actual == expected);
                    }
                    orig_idx += 1;
                }
                HunkLine::Add(added) => {
                    out.push(NewLine::Added(added, orig_idx));
                }
            }
        }
    }

    let rest_is_kept = orig_idx < orig_lines.len();
    out.extend((orig_idx..orig_lines.len()).map(NewLine::Kept));

    let trailing_newline = match marks {
        // A diff that does not mark the old side says nothing about the new one either.
        Some(marks)
            if !rest_is_kept && (had_trailing_newline || original.is_empty() || marks.old) =>
        {
            !marks.new
        }
        _ => had_trailing_newline || original.is_empty(),
    };
    let exact = if compared {
        same_endings
    } else {
        original.is_empty()
            || out
                .iter()
                .any(|line| matches!(line, NewLine::Added(added, _) if added.ends_with('\r')))
    };
    // `\r` or nothing: the ending of the line before the one with this index, or of the next one.
    let ending_near = |idx: usize| {
        let near = [idx.checked_sub(1), idx.checked_sub(2), Some(idx)];
        let line = near.into_iter().flatten().find(|i| has_ending(*i));
        match line {
            Some(i) if orig_lines[i].ends_with('\r') => "\r",
            _ => "",
        }
    };

    let mut result = String::with_capacity(original.len());
    let last = out.len().saturating_sub(1);
    for (i, line) in out.iter().enumerate() {
        let ends = i < last || trailing_newline;
        let (text, near) = match *line {
            NewLine::Kept(idx) => (orig_lines[idx], idx),
            NewLine::Added(added, idx) if exact => (added, idx),
            NewLine::Added(added, idx) => (without_cr(added), idx),
        };
        result.push_str(text);
        let without_ending = match *line {
            NewLine::Kept(idx) => idx + 1 == orig_lines.len() && !had_trailing_newline,
            NewLine::Added(..) => true,
        };
        if ends && !exact && without_ending {
            result.push_str(ending_near(near));
        }
        if ends {
            result.push('\n');
        }
    }
    Ok(result)
}

enum PlannedChange {
    Upsert {
        path: String,
        content: Vec<u8>,
        message: String,
        existing_sha: Option<String>,
    },
    Delete {
        path: String,
        message: String,
        existing_sha: Option<String>,
    },
}

/// Orchestrate creating a branch, applying a unified diff via forge file APIs, and opening a PR.
///
/// All patches are fetched against `base_branch` and applied in memory *before* creating the
/// remote branch so a context mismatch or missing file never leaves an orphaned branch behind.
pub(crate) async fn create_pr_from_diff(
    repo: &dyn ForgeRepository,
    req: &CreatePullRequestFromDiff,
) -> Result<PullRequest> {
    let patches = parse_files(&req.diff)?;
    let base = repo.get_branch(&req.base_branch).await?;
    let head_branch = req
        .head_branch
        .clone()
        .unwrap_or_else(|| format!("githarbor/pr-{}", Utc::now().timestamp()));

    // Phase 1: Validate and compute all file mutations in memory against base SHA.
    let mut planned = Vec::with_capacity(patches.len());
    for (patch, no_newline) in &patches {
        match patch.kind {
            FileChangeKind::Added => {
                let content = apply("", &patch.hunks, Some(*no_newline))?;
                planned.push(PlannedChange::Upsert {
                    path: patch.path.clone(),
                    content: content.into_bytes(),
                    message: format!("Add {}", patch.path),
                    existing_sha: None,
                });
            }
            FileChangeKind::Deleted => {
                let existing = repo.get_file(&patch.path, Some(&base.sha)).await?;
                planned.push(PlannedChange::Delete {
                    path: patch.path.clone(),
                    message: format!("Delete {}", patch.path),
                    existing_sha: existing.sha,
                });
            }
            FileChangeKind::Modified => {
                let existing = repo.get_file(&patch.path, Some(&base.sha)).await?;
                let orig_text = existing.text().map_err(|e| {
                    Error::Diff(format!("file '{}' is not valid UTF-8: {e}", patch.path))
                })?;
                let updated = apply(orig_text, &patch.hunks, Some(*no_newline))?;
                planned.push(PlannedChange::Upsert {
                    path: patch.path.clone(),
                    content: updated.into_bytes(),
                    message: format!("Update {}", patch.path),
                    existing_sha: existing.sha,
                });
            }
            FileChangeKind::Renamed { ref old_path } => {
                let existing = repo.get_file(old_path, Some(&base.sha)).await?;
                let content = if patch.hunks.is_empty() {
                    existing.bytes.clone()
                } else {
                    let orig_text = existing.text().map_err(|e| {
                        Error::Diff(format!("file '{old_path}' is not valid UTF-8: {e}"))
                    })?;
                    apply(orig_text, &patch.hunks, Some(*no_newline))?.into_bytes()
                };
                planned.push(PlannedChange::Upsert {
                    path: patch.path.clone(),
                    content,
                    message: format!("Rename {old_path} to {}", patch.path),
                    existing_sha: None,
                });
                planned.push(PlannedChange::Delete {
                    path: old_path.clone(),
                    message: format!("Rename {old_path} to {}", patch.path),
                    existing_sha: existing.sha,
                });
            }
        }
    }

    // Phase 2: All patches validated — create remote branch, commit changes, and open PR.
    repo.create_branch(&head_branch, &base.sha).await?;

    for change in &planned {
        match change {
            PlannedChange::Upsert {
                path,
                content,
                message,
                existing_sha,
            } => {
                repo.upsert_file(
                    path,
                    &head_branch,
                    content,
                    message,
                    existing_sha.as_deref(),
                )
                .await?;
            }
            PlannedChange::Delete {
                path,
                message,
                existing_sha,
            } => {
                repo.delete_file(path, &head_branch, message, existing_sha.as_deref())
                    .await?;
            }
        }
    }

    repo.create_pull_request(&CreatePullRequest {
        title: req.title.clone(),
        body: req.body.clone(),
        head_branch,
        base_branch: req.base_branch.clone(),
        draft: req.draft,
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "github")]
    const BASE: &str = "ba5eba5eba5eba5eba5eba5eba5eba5eba5eba5e";

    #[test]
    fn parses_and_applies_modify_add_delete_diffs() {
        let diff = r#"diff --git a/hello.txt b/hello.txt
--- a/hello.txt
+++ b/hello.txt
@@ -1,3 +1,3 @@
 line1
-line2
+line2-edited
 line3
diff --git a/new.txt b/new.txt
--- /dev/null
+++ b/new.txt
@@ -0,0 +1,2 @@
+alpha
+beta
diff --git a/old.txt b/old.txt
--- a/old.txt
+++ /dev/null
@@ -1,1 +0,0 @@
-gone
"#;

        let patches = parse_unified_diff(diff).unwrap();
        assert_eq!(patches.len(), 3);
        assert_eq!(patches[0].kind, FileChangeKind::Modified);
        assert_eq!(patches[1].kind, FileChangeKind::Added);
        assert_eq!(patches[2].kind, FileChangeKind::Deleted);

        let updated = apply_hunks("line1\nline2\nline3\n", &patches[0].hunks).unwrap();
        assert_eq!(updated, "line1\nline2-edited\nline3\n");

        let added = apply_hunks("", &patches[1].hunks).unwrap();
        assert_eq!(added, "alpha\nbeta\n");
    }

    #[test]
    fn detects_context_mismatch() {
        let diff = "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,2 @@\n wrong\n-old\n+new\n";
        let patches = parse_unified_diff(diff).unwrap();
        let err = apply_hunks("actual\nold\n", &patches[0].hunks).unwrap_err();
        assert!(matches!(err, Error::Diff(_)));
    }

    #[cfg(feature = "github")]
    #[tokio::test]
    async fn end_to_end_pr_from_diff_on_github() {
        use crate::{ClientOptions, open_url};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/branches/main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "main",
                "commit": {"sha": BASE, "commit": {"message": "init"}}
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/git/refs"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {"sha": BASE}
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/contents/hello.txt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "path": "hello.txt",
                "sha": "file_sha_1",
                "size": 12,
                "content": "b2xkMQpvbGQyCg=="
            })))
            .mount(&server)
            .await;

        Mock::given(method("PUT"))
            .and(path("/repos/o/r/contents/hello.txt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "commit": {"sha": "newcommit"}
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "number": 42,
                "title": "Fix greeting",
                "body": "Automated",
                "state": "open",
                "head": {"ref": "feat/diff"},
                "base": {"ref": "main"}
            })))
            .mount(&server)
            .await;

        let repo = open_url(
            "https://github.com/o/r",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("tok"),
        )
        .unwrap();

        let pr = repo
            .create_pull_request_from_diff(&CreatePullRequestFromDiff {
                title: "Fix greeting".into(),
                body: "Automated".into(),
                base_branch: "main".into(),
                diff: "--- a/hello.txt\n+++ b/hello.txt\n@@ -1,2 +1,2 @@\n old1\n-old2\n+new2\n"
                    .into(),
                head_branch: Some("feat/diff".into()),
                draft: false,
            })
            .await
            .unwrap();

        assert_eq!(pr.number, 42);
        assert_eq!(pr.source_branch, "feat/diff");
    }

    #[test]
    fn preserves_crlf_and_parses_quoted_paths() {
        let diff = "--- \"a/dir/my file.txt\"\n+++ \"b/dir/my file.txt\"\n@@ -1,2 +1,2 @@\n first\n-second\n+SECOND\n";
        let patches = parse_unified_diff(diff).unwrap();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].path, "dir/my file.txt");

        let updated = apply_hunks("first\r\nsecond\r\n", &patches[0].hunks).unwrap();
        assert_eq!(updated, "first\r\nSECOND\r\n");
    }

    #[cfg(feature = "github")]
    #[tokio::test]
    async fn pr_from_diff_prevalidates_before_creating_branch() {
        use crate::{ClientOptions, open_url};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/branches/main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "main",
                "commit": {"sha": BASE, "commit": {"message": "init"}}
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/contents/hello.txt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "path": "hello.txt",
                "sha": "file_sha_1",
                "size": 12,
                "content": "b2xkMQpvbGQyCg=="
            })))
            .mount(&server)
            .await;

        // Branch creation must NEVER be called when hunk validation fails!
        Mock::given(method("POST"))
            .and(path("/repos/o/r/git/refs"))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&server)
            .await;

        let repo = open_url(
            "https://github.com/o/r",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("tok"),
        )
        .unwrap();

        let err = repo
            .create_pull_request_from_diff(&CreatePullRequestFromDiff {
                title: "Bad patch".into(),
                body: "".into(),
                base_branch: "main".into(),
                diff: "--- a/hello.txt\n+++ b/hello.txt\n@@ -1,2 +1,2 @@\n wrong_context\n-old2\n+new2\n"
                    .into(),
                head_branch: Some("feat/orphan".into()),
                draft: false,
            })
            .await
            .unwrap_err();

        assert!(matches!(err, Error::Diff(_)));
    }

    #[test]
    fn parses_deleted_double_dash_lines_zero_context_inserts_and_renames() {
        // 1. Deleting a line starting with "-- " must not terminate the hunk.
        let sql_diff = "--- a/query.sql\n+++ b/query.sql\n@@ -1,3 +1,2 @@\n SELECT 1;\n--- old comment\n SELECT 2;\n";
        let patches = parse_unified_diff(sql_diff).unwrap();
        assert_eq!(patches.len(), 1);
        let applied =
            apply_hunks("SELECT 1;\n-- old comment\nSELECT 2;\n", &patches[0].hunks).unwrap();
        assert_eq!(applied, "SELECT 1;\nSELECT 2;\n");

        // 2. Zero-context insertion (old_count == 0) inserts AFTER old_start.
        let zero_ctx = "--- a/list.txt\n+++ b/list.txt\n@@ -2,0 +3,1 @@\n+inserted\n";
        let patches = parse_unified_diff(zero_ctx).unwrap();
        let applied = apply_hunks("line1\nline2\nline3\n", &patches[0].hunks).unwrap();
        assert_eq!(applied, "line1\nline2\ninserted\nline3\n");

        // 3. Octal UTF-8 path escapes and renames.
        let rename_diff = "--- \"a/caf\\303\\251.txt\"\n+++ \"b/menu/caf\\303\\251.txt\"\n@@ -1,1 +1,1 @@\n-old\n+new\n";
        let patches = parse_unified_diff(rename_diff).unwrap();
        assert_eq!(
            patches[0].kind,
            FileChangeKind::Renamed {
                old_path: "café.txt".to_string()
            }
        );
        assert_eq!(patches[0].path, "menu/café.txt");
    }

    #[test]
    fn parses_pure_renames_and_empty_files_and_rejects_binary_copy_and_mode_only() {
        // Pure rename + empty new file + empty deleted file alongside a modified file.
        let diff = concat!(
            "diff --git a/del_empty b/del_empty\n",
            "deleted file mode 100644\n",
            "index e69de29..0000000\n",
            "diff --git a/__init__.py b/__init__.py\n",
            "new file mode 100644\n",
            "index 0000000..e69de29\n",
            "diff --git a/mv.txt b/moved.txt\n",
            "similarity index 100%\n",
            "rename from mv.txt\n",
            "rename to moved.txt\n",
            "diff --git a/keep.txt b/keep.txt\n",
            "--- a/keep.txt\n",
            "+++ b/keep.txt\n",
            "@@ -1 +1 @@\n",
            "-old\n",
            "+new\n",
        );
        let patches = parse_unified_diff(diff).unwrap();
        assert_eq!(patches.len(), 4);
        assert_eq!(patches[0].path, "del_empty");
        assert_eq!(patches[0].kind, FileChangeKind::Deleted);
        assert!(patches[0].hunks.is_empty());

        assert_eq!(patches[1].path, "__init__.py");
        assert_eq!(patches[1].kind, FileChangeKind::Added);
        assert!(patches[1].hunks.is_empty());

        assert_eq!(patches[2].path, "moved.txt");
        assert_eq!(
            patches[2].kind,
            FileChangeKind::Renamed {
                old_path: "mv.txt".to_string()
            }
        );
        assert!(patches[2].hunks.is_empty());

        assert_eq!(patches[3].path, "keep.txt");
        assert_eq!(patches[3].kind, FileChangeKind::Modified);

        // Binary diff (summary line) must fail naming the file, even alongside text edits.
        let bin_diff = concat!(
            "diff --git a/keep.txt b/keep.txt\n",
            "--- a/keep.txt\n",
            "+++ b/keep.txt\n",
            "@@ -1 +1 @@\n",
            "-a\n",
            "+b\n",
            "diff --git a/bin.dat b/bin.dat\n",
            "Binary files a/bin.dat and b/bin.dat differ\n",
        );
        let err = parse_unified_diff(bin_diff).unwrap_err();
        assert!(
            matches!(err, Error::Diff(ref m) if m.contains("bin.dat")),
            "{err:?}"
        );

        // GIT binary patch must also fail naming the file.
        let git_bin_diff = concat!(
            "diff --git a/img.png b/img.png\n",
            "new file mode 100644\n",
            "index 0000000..1234567\n",
            "GIT binary patch\n",
            "literal 4\n",
            "LcmZQzU|<0R00031\n",
        );
        let err = parse_unified_diff(git_bin_diff).unwrap_err();
        assert!(
            matches!(err, Error::Diff(ref m) if m.contains("img.png")),
            "{err:?}"
        );

        // Copy must fail naming the file.
        let copy_diff = concat!(
            "diff --git a/src.txt b/dst.txt\n",
            "similarity index 100%\n",
            "copy from src.txt\n",
            "copy to dst.txt\n",
        );
        let err = parse_unified_diff(copy_diff).unwrap_err();
        assert!(
            matches!(err, Error::Diff(ref m) if m.contains("dst.txt")),
            "{err:?}"
        );

        // A link or a submodule would become a regular file. Deleting it is fine.
        for mode in ["120000", "160000"] {
            let text = "--- /dev/null\n+++ b/ln\n@@ -0,0 +1 @@\n+target\n";
            let added = format!("diff --git a/ln b/ln\nnew file mode {mode}\n{text}");
            let text = "--- a/ln\n+++ b/ln\n@@ -1 +1 @@\n-old\n+target\n";
            let modified = format!("diff --git a/ln b/ln\nindex 1234567..89abcde {mode}\n{text}");
            for diff in [added, modified] {
                let err = parse_unified_diff(&diff).unwrap_err();
                assert!(
                    matches!(err, Error::Diff(ref m) if m.contains("'ln'")),
                    "{err:?}"
                );
            }
        }
        let deleted = "diff --git a/ln b/ln\ndeleted file mode 120000\n--- a/ln\n+++ /dev/null\n@@ -1 +0,0 @@\n-target\n";
        assert_eq!(
            parse_unified_diff(deleted).unwrap()[0].kind,
            FileChangeKind::Deleted
        );

        // Mode-only change must fail naming the file.
        let mode_diff = concat!(
            "diff --git a/run.sh b/run.sh\n",
            "old mode 100644\n",
            "new mode 100755\n",
        );
        let err = parse_unified_diff(mode_diff).unwrap_err();
        assert!(
            matches!(err, Error::Diff(ref m) if m.contains("run.sh")),
            "{err:?}"
        );
    }

    #[cfg(feature = "github")]
    #[tokio::test]
    async fn end_to_end_pr_from_diff_applies_pure_rename_and_empty_files() {
        use crate::{ClientOptions, open_url};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/branches/main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "main",
                "commit": {"sha": BASE, "commit": {"message": "init"}}
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/contents/mv.txt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "path": "mv.txt",
                "sha": "mv_sha",
                "size": 5,
                "content": "aGVsbG8="
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/contents/del_empty"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "path": "del_empty",
                "sha": "del_sha",
                "size": 0,
                "content": ""
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/git/refs"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {"sha": BASE}
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("PUT"))
            .and(path("/repos/o/r/contents/moved.txt"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "commit": {"sha": "c1"}
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/repos/o/r/contents/mv.txt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "commit": {"sha": "c2"}
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("PUT"))
            .and(path("/repos/o/r/contents/__init__.py"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "commit": {"sha": "c3"}
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/repos/o/r/contents/del_empty"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "commit": {"sha": "c4"}
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "number": 99,
                "title": "Rename and empty files",
                "body": "",
                "state": "open",
                "head": {"ref": "feat/rename"},
                "base": {"ref": "main"}
            })))
            .expect(1)
            .mount(&server)
            .await;

        let repo = open_url(
            "https://github.com/o/r",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("tok"),
        )
        .unwrap();

        let diff = concat!(
            "diff --git a/mv.txt b/moved.txt\n",
            "similarity index 100%\n",
            "rename from mv.txt\n",
            "rename to moved.txt\n",
            "diff --git a/__init__.py b/__init__.py\n",
            "new file mode 100644\n",
            "index 0000000..e69de29\n",
            "diff --git a/del_empty b/del_empty\n",
            "deleted file mode 100644\n",
            "index e69de29..0000000\n",
        );

        let pr = repo
            .create_pull_request_from_diff(&CreatePullRequestFromDiff {
                title: "Rename and empty files".into(),
                body: String::new(),
                base_branch: "main".into(),
                diff: diff.into(),
                head_branch: Some("feat/rename".into()),
                draft: false,
            })
            .await
            .unwrap();
        assert_eq!(pr.number, 99);
    }

    /// The text that a diff of one file with these hunks makes of `original`.
    fn applied(original: &str, hunks: &str) -> String {
        let diff = format!("--- a/f\n+++ b/f\n{hunks}");
        let (patch, marks) = parse_files(&diff).unwrap().remove(0);
        apply(original, &patch.hunks, Some(marks)).unwrap()
    }

    const NO_NEWLINE: &str = "\\ No newline at end of file\n";

    #[test]
    fn a_final_newline_is_added_and_removed() {
        let added = format!("@@ -1,2 +1,2 @@\n a\n-b\n{NO_NEWLINE}+b\n");
        assert_eq!(applied("a\nb", &added), "a\nb\n");
        let removed = format!("@@ -1,2 +1,2 @@\n a\n-b\n+b\n{NO_NEWLINE}");
        assert_eq!(applied("a\nb\n", &removed), "a\nb");
        let appended = format!("@@ -1 +1,2 @@\n-a\n{NO_NEWLINE}+a\n+b\n{NO_NEWLINE}");
        assert_eq!(applied("a", &appended), "a\nb");
        let context = format!("@@ -1,2 +1,2 @@\n-a\n+x\n b\n{NO_NEWLINE}");
        assert_eq!(applied("a\nb", &context), "x\nb");
        let cut = format!("@@ -1,2 +1 @@\n-a\n-b\n+a\n{NO_NEWLINE}");
        assert_eq!(applied("a\nb\n", &cut), "a");
        let new_file = format!("@@ -0,0 +1,2 @@\n+a\n+b\n{NO_NEWLINE}");
        assert_eq!(applied("", &new_file), "a\nb");
        assert_eq!(applied("", "@@ -0,0 +1 @@\n+a\n"), "a\n");
        // The end of the file is not in the hunks, or there is no mark for how it was.
        assert_eq!(applied("a\nb\nc", "@@ -1 +1 @@\n-a\n+x\n"), "x\nb\nc");
        assert_eq!(applied("a\nb", "@@ -1,2 +1,2 @@\n a\n-b\n+c\n"), "a\nc");
    }

    #[test]
    fn git_headers_are_read_in_a_diff_converted_to_crlf() {
        let diff = "diff --git a/x b/y\nsimilarity index 100%\nrename from x\nrename to y\n\
                    diff --git a/e b/e\nnew file mode 100644\nindex 0000000..e69de29\n";
        let crlf = diff.replace('\n', "\r\n");
        assert_eq!(
            parse_unified_diff(&crlf).unwrap(),
            parse_unified_diff(diff).unwrap()
        );
        let binary = "diff --git a/i b/i\r\nindex 1..2 100644\r\nGIT binary patch\r\n";
        assert!(parse_unified_diff(binary).is_err());
    }

    #[test]
    fn a_mark_after_a_context_line_changes_nothing() {
        // Written by hand or by a model: the file has a final newline.
        let marked = format!("@@ -1,2 +1,2 @@\n-a\n+x\n b\n{NO_NEWLINE}");
        assert_eq!(applied("a\nb\n", &marked), "x\nb\n");
        assert_eq!(applied("a\r\nb\r\n", &marked), "x\r\nb\r\n");
    }

    #[test]
    fn a_last_line_without_an_ending_says_nothing_about_endings() {
        assert_eq!(applied("a\r\nb", "@@ -2 +2,2 @@\n b\n+c\n"), "a\r\nb\r\nc");
        let marked = format!("@@ -2 +2,2 @@\n-b\n{NO_NEWLINE}+b\n+c\n");
        assert_eq!(applied("a\r\nb", &marked), "a\r\nb\r\nc\r\n");
        assert_eq!(applied("a\nb", &marked), "a\nb\nc\n");
    }

    #[test]
    fn line_endings_are_those_of_the_diff() {
        assert_eq!(applied("", "@@ -0,0 +1,2 @@\n+a\r\n+b\r\n"), "a\r\nb\r\n");
        // Files with both, and changes of nothing else.
        let mixed = "@@ -1,3 +1,4 @@\n a\r\n-b\n+x\r\n+y\n c\r\n";
        assert_eq!(applied("a\r\nb\nc\r\nd\n", mixed), "a\r\nx\r\ny\nc\r\nd\n");
        let to_lf = "@@ -1,2 +1,2 @@\n-a\r\n-b\r\n+a\n+b\n";
        assert_eq!(applied("a\r\nb\r\n", to_lf), "a\nb\n");
        let to_crlf = "@@ -1,2 +1,2 @@\n-a\n-b\n+a\r\n+b\r\n";
        assert_eq!(applied("a\nb\n", to_crlf), "a\r\nb\r\n");
    }

    #[test]
    fn a_diff_with_other_line_endings_does_not_change_those_of_the_file() {
        // The CR got lost on the way, as in text that was pasted.
        let lf = "@@ -1,2 +1,3 @@\n a\n-b\n+x\n+y\n";
        assert_eq!(applied("a\r\nb\r\n", lf), "a\r\nx\r\ny\r\n");
        assert_eq!(applied("a\r\nb", lf), "a\r\nx\r\ny");
        assert_eq!(applied("a\nb\r\nc\n", lf), "a\nx\r\ny\r\nc\n");
        // The whole diff was converted to CRLF.
        let crlf = format!("--- a/f\n+++ b/f\n{lf}").replace('\n', "\r\n");
        for (original, expected) in [("a\nb\n", "a\nx\ny\n"), ("a\r\nb\r\n", "a\r\nx\r\ny\r\n")] {
            let (patch, marks) = parse_files(&crlf).unwrap().remove(0);
            assert_eq!(patch.path, "f");
            assert_eq!(
                apply(original, &patch.hunks, Some(marks)).unwrap(),
                expected
            );
            assert_eq!(apply_hunks(original, &patch.hunks).unwrap(), expected);
        }
    }
}
