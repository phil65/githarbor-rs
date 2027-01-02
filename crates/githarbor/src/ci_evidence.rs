//! Extracting concise failure evidence from CI job logs, steps, and annotations.
//!
//! Error-centered excerpting, runner-image/no-runner detection, and the Vitest/Jest/pytest/
//! go-test/cargo-test/RSpec test-name patterns are adapted from RelayRunner
//! (`apps/api/src/reports/job-failures.ts` and `apps/api/src/checks/failing-tests.ts`,
//! Apache-2.0), extended here with first-failed-step scoping, GitLab markers, and patterns for
//! `bun test`, `cargo nextest`, Playwright, and pytest fatal aborts.

use std::collections::HashSet;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::composite::{is_failed_outcome, strip_ansi_codes};
use crate::model::{JobAnnotation, WorkflowJob, WorkflowStep};

/// Default per-job byte budget in [`CiLogMode::Error`] mode (8 KiB).
pub const DEFAULT_ERROR_LOG_BYTES_PER_JOB: usize = 8 * 1024;
/// Default per-job line budget in [`CiLogMode::Error`] mode.
pub const DEFAULT_ERROR_LOG_LINES_PER_JOB: usize = 50;
/// Maximum annotations kept per failed job in [`crate::composite::CiTriage`].
pub const MAX_ANNOTATIONS_PER_JOB: usize = 10;
/// Maximum unique failed test names kept per failed job in [`crate::composite::CiTriage`].
pub const MAX_FAILED_TESTS_PER_JOB: usize = 20;

const MAX_ANNOTATION_CHARS: usize = 500;
const MAX_TEST_NAME_CHARS: usize = 200;

/// How [`crate::Repository::ci_triage`] slices each failing job's log.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CiLogMode {
    /// Excerpt ending at the first failed step's last `##[error]` (or forge failure marker, else
    /// tail), without timestamps or colour codes (default: 50 lines, 8 KiB).
    #[default]
    Error,
    /// Trailing lines/bytes of the log (default: 200 lines, 16 KiB).
    Tail,
}

/// Strip a leading GitHub-Actions-style ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SS(.frac)?Z ?`),
/// returning the whole-second timestamp and the remaining slice.
pub(crate) fn strip_leading_timestamp(line: &str) -> (Option<DateTime<Utc>>, &str) {
    let bytes = line.as_bytes();
    if bytes.len() < 20 {
        return (None, line);
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return (None, line);
    }
    let parse2 = |i: usize| -> Option<u32> {
        let a = bytes[i].checked_sub(b'0')?;
        let b = bytes[i + 1].checked_sub(b'0')?;
        (a <= 9 && b <= 9).then_some((a as u32) * 10 + (b as u32))
    };
    let Some(year) = parse2(0)
        .zip(parse2(2))
        .map(|(hi, lo)| (hi * 100 + lo) as i32)
    else {
        return (None, line);
    };
    let (Some(month), Some(day), Some(hour), Some(min), Some(sec)) =
        (parse2(5), parse2(8), parse2(11), parse2(14), parse2(17))
    else {
        return (None, line);
    };
    let mut i = 19;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac_start {
            return (None, line);
        }
    }
    if i >= bytes.len() || bytes[i] != b'Z' {
        return (None, line);
    }
    i += 1;
    if i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    let ts = NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|d| d.and_hms_opt(hour, min, sec))
        .map(|dt| DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc));
    match ts {
        Some(dt) => (Some(dt), &line[i..]),
        None => (None, line),
    }
}

/// Extract an error-centered log excerpt from the **whole** log, without timestamps or ANSI codes.
///
/// Searches the full log before cutting:
/// 1. Prefers the last `##[error]` line before `Post job cleanup.` (when an error occurred before
///    post-job cleanup). If `steps` identifies a first failed step with timestamps, scopes the
///    search to that step's `[started_at, completed_at]` window so a later failed step does not
///    hide the first failure.
/// 2. Without any `##[error]` line, falls back to forge-specific failure markers (GitLab's
///    `ERROR: Job failed`), and otherwise the end of the log.
pub fn excerpt_log(
    raw: &str,
    steps: &[WorkflowStep],
    max_lines: usize,
    max_bytes: usize,
    strip_ansi: bool,
) -> (String, bool, usize) {
    let total_bytes = raw.len();
    if max_lines == 0 || max_bytes == 0 {
        return (String::new(), !raw.is_empty(), total_bytes);
    }

    let mut lines: Vec<(Option<DateTime<Utc>>, String)> = raw
        .split('\n')
        .map(|raw_line| {
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            let (ts, rest) = strip_leading_timestamp(line);
            let text = if strip_ansi {
                strip_ansi_codes(rest)
            } else {
                rest.to_string()
            };
            (ts, text)
        })
        .collect();

    while lines.last().is_some_and(|(_, l)| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return (String::new(), false, total_bytes);
    }

    let end_idx = find_error_anchor(&lines, steps);
    let mut start_idx = (end_idx + 1).saturating_sub(max_lines);
    let mut truncated = start_idx > 0 || end_idx + 1 < lines.len();

    let mut bytes: usize = lines[start_idx..=end_idx]
        .iter()
        .map(|(_, l)| l.len())
        .sum::<usize>()
        + (end_idx - start_idx);

    while bytes > max_bytes && start_idx < end_idx {
        bytes -= lines[start_idx].1.len() + 1;
        start_idx += 1;
        truncated = true;
    }

    let mut out = String::with_capacity(bytes.min(max_bytes));
    for (offset, (_, line)) in lines[start_idx..=end_idx].iter().enumerate() {
        if offset > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }

    if out.len() > max_bytes {
        truncated = true;
        let mut cut = out.len() - max_bytes;
        while cut < out.len() && !out.is_char_boundary(cut) {
            cut += 1;
        }
        out = out[cut..].to_string();
    }

    (out, truncated, total_bytes)
}

fn find_error_anchor(lines: &[(Option<DateTime<Utc>>, String)], steps: &[WorkflowStep]) -> usize {
    let post_cleanup_idx = lines
        .iter()
        .position(|(_, l)| l.trim() == "Post job cleanup.");

    let search_end = match post_cleanup_idx {
        Some(pc) if lines[..pc].iter().any(|(_, l)| l.contains("##[error]")) => pc,
        _ => lines.len(),
    };

    let first_failed_step = steps
        .iter()
        .find(|s| is_failed_outcome(&s.status, s.conclusion.as_deref()));

    if let Some(step) = first_failed_step
        && let (Some(start), Some(end)) = (step.started_at, step.completed_at)
        && let Some(idx) = (0..search_end).rev().find(|&i| {
            lines[i].1.contains("##[error]")
                && lines[i].0.is_some_and(|ts| ts >= start && ts <= end)
        })
    {
        return idx;
    }

    if let Some(idx) = (0..search_end)
        .rev()
        .find(|&i| lines[i].1.contains("##[error]"))
    {
        return idx;
    }

    // Forge-specific failure markers when no `##[error]` exists (e.g. GitLab Runner).
    if let Some(idx) = (0..lines.len())
        .rev()
        .find(|&i| lines[i].1.contains("ERROR: Job failed"))
    {
        return idx;
    }

    lines.len() - 1
}

/// Filter noisy annotations for CI triage and cap to [`MAX_ANNOTATIONS_PER_JOB`].
///
/// Drops GitHub runner-image migration notices (pattern from RelayRunner, Apache-2.0) and generic
/// `"Process completed with exit code N"` lines.
pub fn filter_annotations(annotations: Vec<JobAnnotation>) -> Vec<JobAnnotation> {
    annotations
        .into_iter()
        .filter(|a| !is_image_notice(&a.message) && !is_exit_code_notice(&a.message))
        .take(MAX_ANNOTATIONS_PER_JOB)
        .map(|mut a| {
            a.message = truncate_chars(&a.message, MAX_ANNOTATION_CHARS);
            a
        })
        .collect()
}

/// Detect whether the job failed due to runner infrastructure rather than user code.
///
/// True when no user step ever ran, or when GitHub annotations report that the job was not
/// acquired by a runner or lost communication with its runner (no-runner pattern from RelayRunner,
/// Apache-2.0).
pub fn is_runner_failed(job: &WorkflowJob, raw_annotations: &[JobAnnotation]) -> bool {
    if raw_annotations
        .iter()
        .any(|a| is_runner_failure_annotation(&a.message))
    {
        return true;
    }
    if !job.steps.is_empty() {
        return !job.steps.iter().any(step_ran);
    }
    job.runner_name.is_none() && job.started_at.is_none()
}

fn step_ran(step: &WorkflowStep) -> bool {
    let name = step.name.trim();
    if name.eq_ignore_ascii_case("set up job") || name.eq_ignore_ascii_case("complete job") {
        return false;
    }
    let conclusion_skipped = step
        .conclusion
        .as_deref()
        .is_some_and(|c| c.trim().eq_ignore_ascii_case("skipped"));
    if conclusion_skipped {
        return false;
    }
    if step.started_at.is_some() {
        return true;
    }
    !matches!(
        step.status.trim().to_ascii_lowercase().as_str(),
        "queued" | "pending" | "waiting" | "skipped"
    )
}

fn is_runner_failure_annotation(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("not acquired by runner")
        || lower.contains("no runner matching")
        || lower.contains("lost communication with the server")
        || lower.contains("the runner has received a shutdown signal")
}

/// Matches GitHub runner-image migration/redirect notices (e.g. "The ubuntu-latest label will
/// migrate to Ubuntu 24.04"). Pattern from RelayRunner (`job-failures.ts`, Apache-2.0).
fn is_image_notice(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let has_label = ["ubuntu-latest", "windows-latest", "macos-latest"]
        .iter()
        .any(|label| contains_word(&lower, label));
    has_label
        && (contains_word_prefix(&lower, "migrat") || contains_word_prefix(&lower, "redirect"))
}

fn is_exit_code_notice(message: &str) -> bool {
    let trimmed = message.trim().trim_end_matches('.');
    let lower = trimmed.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("process completed with exit code ") else {
        return false;
    };
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let hb = haystack.as_bytes();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let left_ok = abs == 0 || !is_word_byte(hb[abs - 1]);
        let right_idx = abs + needle.len();
        let right_ok = right_idx == hb.len() || !is_word_byte(hb[right_idx]);
        if left_ok && right_ok {
            return true;
        }
        start = abs + needle.len();
    }
    false
}

fn contains_word_prefix(haystack: &str, prefix: &str) -> bool {
    let hb = haystack.as_bytes();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(prefix) {
        let abs = start + pos;
        if abs == 0 || !is_word_byte(hb[abs - 1]) {
            return true;
        }
        start = abs + prefix.len();
    }
    false
}

/// Extract unique failed test names for a job: from failure annotations if they name tests, else
/// from the whole log. Caps at [`MAX_FAILED_TESTS_PER_JOB`] and returns `(names, omitted_count)`.
pub fn extract_failed_tests(
    annotations: &[JobAnnotation],
    raw_log: Option<&str>,
) -> (Vec<String>, usize) {
    let mut names: Vec<String> = annotations
        .iter()
        .filter_map(test_from_annotation)
        .collect();
    if names.is_empty()
        && let Some(log) = raw_log
    {
        names = tests_from_log(log);
    }

    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for name in names {
        if seen.insert(name.clone()) {
            unique.push(name);
        }
    }
    let total = unique.len();
    unique.truncate(MAX_FAILED_TESTS_PER_JOB);
    (unique, total.saturating_sub(MAX_FAILED_TESTS_PER_JOB))
}

/// Extract a test name from a failure annotation on a test file (adapted from RelayRunner
/// `failing-tests.ts`, Apache-2.0). Skips error-summary titles (e.g. Bun's
/// `error: expect(received)...`) so log parsing can recover the real test names.
pub fn test_from_annotation(annotation: &JobAnnotation) -> Option<String> {
    if !annotation
        .level
        .as_deref()
        .is_some_and(|l| l.eq_ignore_ascii_case("failure"))
    {
        return None;
    }
    let raw_path = annotation.path.as_deref()?;
    let path = raw_path.replace('\\', "/");
    if !is_test_file(&path) {
        return None;
    }
    if let Some(title) = annotation
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        if looks_like_error_title(title) {
            return None;
        }
        let combined = if title.contains(&path) {
            title.to_string()
        } else {
            format!("{path} > {title}")
        };
        return Some(clean_test_name(&combined));
    }
    Some(clean_test_name(&match annotation.start_line {
        Some(line) => format!("{path}:{line}"),
        None => path,
    }))
}

fn looks_like_error_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    if lower.starts_with("error:") {
        return true;
    }
    if let Some((prefix, _)) = title.split_once(':') {
        let p = prefix.trim();
        if !p.is_empty()
            && p.ends_with("Error")
            && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return true;
        }
    }
    false
}

/// Heuristic test-file path check (adapted from RelayRunner `failing-tests.ts`, Apache-2.0).
fn is_test_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    for seg in lower.split('/') {
        if matches!(seg, "test" | "tests" | "__tests__" | "spec" | "specs") {
            return true;
        }
    }
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    if file.starts_with("test_") && file.ends_with(".py") {
        return true;
    }
    if file.ends_with("_spec.rb")
        || file.ends_with("_test.go")
        || file.ends_with("_test.py")
        || file.ends_with("_test.rb")
        || file.ends_with("_test.ex")
        || file.ends_with("_test.exs")
    {
        return true;
    }
    for ext in [".js", ".jsx", ".ts", ".tsx", ".cjs", ".mjs", ".cts", ".mts"] {
        if let Some(stem) = file.strip_suffix(ext)
            && (stem.ends_with(".test")
                || stem.ends_with("_test")
                || stem.ends_with("-test")
                || stem.ends_with(".spec")
                || stem.ends_with("_spec")
                || stem.ends_with("-spec"))
        {
            return true;
        }
    }
    false
}

/// Extract failed test names from a whole CI log across Vitest, Jest, pytest, go test, cargo test,
/// RSpec, `bun test`, `cargo nextest`, and Playwright.
///
/// Patterns for Vitest, Jest, pytest, go test, cargo test, and RSpec are adapted from RelayRunner
/// (`apps/api/src/checks/failing-tests.ts`, Apache-2.0).
pub fn tests_from_log(raw: &str) -> Vec<String> {
    let lines: Vec<String> = raw
        .split('\n')
        .map(|l| {
            let line = l.strip_suffix('\r').unwrap_or(l);
            let (_, rest) = strip_leading_timestamp(line);
            let clean = strip_ansi_codes(rest);
            clean
                .strip_prefix("##[error]")
                .unwrap_or(&clean)
                .to_string()
        })
        .collect();

    let mut names = Vec::new();
    let mut jest_file = String::new();

    for (index, line) in lines.iter().enumerate() {
        if let Some(file) = parse_jest_file_line(line) {
            jest_file = file.to_string();
            continue;
        }
        if let Some(name) = match_test_failure(line, &jest_file, &lines, index) {
            names.push(clean_test_name(&name));
        }
    }

    names
}

fn match_test_failure(
    line: &str,
    jest_file: &str,
    lines: &[String],
    index: usize,
) -> Option<String> {
    // 1. cargo nextest: "        FAIL [   0.042s] crate::bin module::test"
    if let Some(name) = parse_nextest_failure(line) {
        return Some(name);
    }
    // 2. Vitest: " FAIL  test/a.spec.ts > suite > case" (optional "|project| " prefix)
    if let Some(name) = parse_vitest_failure(line) {
        return Some(name);
    }
    // 3. Jest: "  ● suite › case"
    if let Some(name) = parse_jest_failure(line, jest_file) {
        return Some(name);
    }
    // 4. pytest: "FAILED tests/test_a.py::test_case - AssertionError" or fatal abort line
    if let Some(name) = parse_pytest_failure(line) {
        return Some(name);
    }
    // 5. go test: "--- FAIL: TestCase (0.01s)"
    if let Some(name) = parse_go_test_failure(line, lines, index) {
        return Some(name);
    }
    // 6. cargo test: "test module::case ... FAILED"
    if let Some(name) = parse_cargo_test_failure(line) {
        return Some(name);
    }
    // 7. RSpec: "rspec ./spec/a_spec.rb:12 # Thing does it"
    if let Some(name) = parse_rspec_failure(line) {
        return Some(name);
    }
    // 8. bun test: "(fail) suite > case [1.23ms]" or "✗ suite > case [1.23ms]"
    if let Some(name) = parse_bun_test_failure(line) {
        return Some(name);
    }
    // 9. Playwright: "  1) [chromium] › tests/a.spec.ts:12:5 › suite › case ───"
    if let Some(name) = parse_playwright_failure(line) {
        return Some(name);
    }
    None
}

fn parse_jest_file_line(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("FAIL")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    // Exclude Vitest ("file > suite") and nextest ("FAIL [ 0.01s]").
    if rest.starts_with('[') || rest.contains(" > ") {
        return None;
    }
    let file = rest.split_whitespace().next()?;
    let after = rest[file.len()..].trim();
    if !after.is_empty() && !(after.starts_with('(') && after.ends_with(')')) {
        return None;
    }
    let lower = file.to_ascii_lowercase();
    let js_ext = [".js", ".jsx", ".ts", ".tsx", ".cjs", ".mjs", ".cts", ".mts"]
        .iter()
        .any(|ext| lower.ends_with(ext));
    js_ext.then_some(file)
}

fn parse_vitest_failure(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("FAIL")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut rest = rest.trim_start();
    if rest.starts_with('|') {
        let close = rest[1..].find('|')?;
        rest = rest[close + 2..].trim_start();
    }
    // Vitest prints "<file> > <suite> > <case>".
    let (head, _) = rest.split_once(" > ")?;
    if head.is_empty() || head.contains(char::is_whitespace) {
        return None;
    }
    Some(rest.trim_end().to_string())
}

fn parse_jest_failure(line: &str, jest_file: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("● ")?;
    if !rest.contains(" › ") {
        return None;
    }
    if jest_file.is_empty() {
        Some(rest.trim().to_string())
    } else {
        Some(format!("{jest_file} › {}", rest.trim()))
    }
}

fn parse_pytest_failure(line: &str) -> Option<String> {
    if let Some(rest) = line.strip_prefix("FAILED ") {
        let node = rest.split_once(" - ").map_or(rest, |(left, _)| left).trim();
        if node.contains("::") {
            return Some(node.to_string());
        }
    }
    if let Some((before, _)) = line.split_once(" Fatal Python error:") {
        let node = before.trim();
        if node.contains("::") && !node.contains(char::is_whitespace) {
            return Some(node.to_string());
        }
    }
    None
}

fn parse_go_test_failure(line: &str, lines: &[String], index: usize) -> Option<String> {
    let rest = line.trim_start().strip_prefix("--- FAIL: ")?;
    let test = rest.split_whitespace().next()?;
    if test.is_empty() {
        return None;
    }
    let file = go_test_file(lines, index, test);
    Some(match file {
        Some(f) => format!("{f} > {test}"),
        None => test.to_string(),
    })
}

fn go_location(line: &str) -> Option<&str> {
    let trimmed = line
        .strip_prefix(|c: char| c.is_ascii_whitespace())?
        .trim_start();
    let (file, rest) = trimmed.split_once(':')?;
    if !file.ends_with("_test.go") || file.contains(char::is_whitespace) {
        return None;
    }
    let (digits, _) = rest.split_once(':')?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(file)
}

fn go_test_file<'a>(lines: &'a [String], index: usize, test: &str) -> Option<&'a str> {
    if let Some(next) = lines.get(index + 1)
        && let Some(file) = go_location(next)
    {
        return Some(file);
    }
    let run_marker = format!("=== RUN   {test}");
    let start = index.saturating_sub(50);
    let mut found = None;
    for i in (start..index).rev() {
        if lines[i].trim_end() == run_marker {
            return found;
        }
        if found.is_none() {
            found = go_location(&lines[i]);
        }
    }
    None
}

fn parse_cargo_test_failure(line: &str) -> Option<String> {
    let mid = line
        .strip_prefix("test ")?
        .strip_suffix(" ... FAILED")?
        .trim();
    (!mid.is_empty()).then(|| mid.to_string())
}

fn parse_rspec_failure(line: &str) -> Option<String> {
    let rest = line.strip_prefix("rspec ")?;
    let (loc, desc) = rest.split_once(" # ")?;
    if loc.is_empty() || loc.contains(char::is_whitespace) || desc.trim().is_empty() {
        return None;
    }
    Some(format!("{loc} # {}", desc.trim()))
}

fn parse_bun_test_failure(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix("(fail) ")
        .or_else(|| trimmed.strip_prefix("✗ "))?;
    let name = strip_trailing_duration_brackets(rest.trim_end());
    (!name.is_empty()).then(|| name.to_string())
}

fn strip_trailing_duration_brackets(s: &str) -> &str {
    let Some(without_close) = s.strip_suffix(']') else {
        return s;
    };
    let Some((prefix, inner)) = without_close.rsplit_once(" [") else {
        return s;
    };
    let is_dur = !inner.is_empty()
        && (inner.ends_with("ms")
            || inner.ends_with("us")
            || inner.ends_with("µs")
            || inner.ends_with("ns")
            || inner.ends_with('s'))
        && inner.as_bytes()[0].is_ascii_digit();
    if is_dur { prefix.trim_end() } else { s }
}

fn parse_nextest_failure(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let rest = ["FAIL", "TIMEOUT", "LEAK-FAIL", "ABORT"]
        .iter()
        .find_map(|tag| trimmed.strip_prefix(tag))?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let after_open = rest.strip_prefix('[')?;
    let (dur, after_close) = after_open.split_once(']')?;
    let dur = dur.trim();
    if !dur.ends_with('s') || !dur.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let mut name = after_close.trim();
    // Optional retry attempt badge such as "(1/2) " or "(2/3) ".
    if let Some(after_paren) = name.strip_prefix('(')
        && let Some((badge, tail)) = after_paren.split_once(')')
        && badge.contains('/')
        && badge.bytes().all(|b| b.is_ascii_digit() || b == b'/')
    {
        name = tail.trim_start();
    }
    (!name.is_empty() && name.contains(char::is_whitespace)).then(|| name.to_string())
}

fn parse_playwright_failure(line: &str) -> Option<String> {
    let trimmed = line.trim();
    // Summary form: "1) [chromium] › tests/a.spec.ts:12:5 › suite › case ─────"
    // List form:    "✘  1 [chromium] › tests/a.spec.ts:12:5 › suite › case (1.2s)"
    let rest = if let Some(after_mark) = trimmed
        .strip_prefix('✘')
        .or_else(|| trimmed.strip_prefix('×'))
    {
        let after_ws = after_mark.trim_start();
        let digits_end = after_ws.bytes().take_while(u8::is_ascii_digit).count();
        if digits_end == 0 {
            return None;
        }
        let after_num = &after_ws[digits_end..];
        if !after_num.starts_with(char::is_whitespace) {
            return None;
        }
        after_num.trim_start()
    } else {
        let digits_end = trimmed.bytes().take_while(u8::is_ascii_digit).count();
        if digits_end == 0 {
            return None;
        }
        let after_num = &trimmed[digits_end..];
        let after_paren = after_num.strip_prefix(')')?;
        if !after_paren.starts_with(char::is_whitespace) {
            return None;
        }
        after_paren.trim_start()
    };

    let sep = if rest.contains(" › ") {
        " › "
    } else if rest.contains(" > ") {
        " > "
    } else {
        return None;
    };

    // Strip trailing box-drawing dashes ("───") and trailing "(1.2s)" duration.
    let mut cleaned = rest.trim_end_matches(['─', '-', ' ']);
    if let Some(without_close) = cleaned.strip_suffix(')')
        && let Some((prefix, inner)) = without_close.rsplit_once(" (")
        && !inner.is_empty()
        && inner.as_bytes()[0].is_ascii_digit()
        && (inner.ends_with("ms") || inner.ends_with('s') || inner.ends_with('m'))
    {
        cleaned = prefix.trim_end();
    }

    // Require at least one segment that looks like a test file (optionally with :line:col).
    let mut has_spec_segment = false;
    let parts: Vec<String> = cleaned
        .split(sep)
        .map(|part| {
            let stripped = strip_line_col(part.trim());
            if stripped != part.trim() || is_test_file(stripped) {
                has_spec_segment = true;
            }
            stripped.to_string()
        })
        .collect();
    if !has_spec_segment || parts.len() < 2 {
        return None;
    }
    Some(parts.join(sep))
}

/// Strip trailing `:line:col` from a file path segment (e.g. `tests/a.spec.ts:12:5`).
fn strip_line_col(seg: &str) -> &str {
    let Some((before_col, col)) = seg.rsplit_once(':') else {
        return seg;
    };
    if col.is_empty() || !col.bytes().all(|b| b.is_ascii_digit()) {
        return seg;
    }
    let Some((path, line)) = before_col.rsplit_once(':') else {
        return seg;
    };
    if line.is_empty() || !line.bytes().all(|b| b.is_ascii_digit()) || path.is_empty() {
        return seg;
    }
    path
}

fn clean_test_name(raw: &str) -> String {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, MAX_TEST_NAME_CHARS)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_none() {
        prefix
    } else {
        let mut out: String = prefix.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(
        name: &str,
        status: &str,
        conclusion: Option<&str>,
        started_at: Option<&str>,
        completed_at: Option<&str>,
    ) -> WorkflowStep {
        WorkflowStep {
            name: name.into(),
            status: status.into(),
            conclusion: conclusion.map(str::to_string),
            number: None,
            started_at: started_at.map(|s| s.parse().unwrap()),
            completed_at: completed_at.map(|s| s.parse().unwrap()),
        }
    }

    #[test]
    fn excerpt_error_mode_centers_on_error_and_ignores_post_cleanup() {
        let log = "\
2027-01-01T10:00:01.000Z line before\n\
2027-01-01T10:00:02.100Z \x1b[31massertion failed: 1 != 2\x1b[0m\n\
2027-01-01T10:00:02.200Z ##[error]Process completed with exit code 1.\n\
2027-01-01T10:00:02.300Z Post job cleanup.\n\
2027-01-01T10:00:03.000Z ##[error]Cleanup warning\n";

        let (ex, truncated, total) = excerpt_log(log, &[], 50, 8192, true);
        assert_eq!(total, log.len());
        assert!(truncated);
        assert_eq!(
            ex,
            "line before\nassertion failed: 1 != 2\n##[error]Process completed with exit code 1."
        );
    }

    #[test]
    fn excerpt_error_mode_picks_first_failed_step_when_multiple_fail() {
        let steps = vec![
            step(
                "Run tests",
                "completed",
                Some("failure"),
                Some("2027-01-01T10:00:00Z"),
                Some("2027-01-01T10:00:05Z"),
            ),
            step(
                "Upload report",
                "completed",
                Some("failure"),
                Some("2027-01-01T10:00:06Z"),
                Some("2027-01-01T10:00:10Z"),
            ),
        ];
        let log = "\
2027-01-01T10:00:04.000Z test_alpha FAILED\n\
2027-01-01T10:00:05.100Z ##[error]Process completed with exit code 1.\n\
2027-01-01T10:00:08.000Z upload failed\n\
2027-01-01T10:00:09.100Z ##[error]Process completed with exit code 2.\n";

        let (ex, truncated, _) = excerpt_log(log, &steps, 50, 8192, true);
        assert!(truncated);
        assert!(ex.contains("test_alpha FAILED"));
        assert!(!ex.contains("upload failed"));
    }

    #[test]
    fn excerpt_error_mode_uses_gitlab_marker_and_tail_fallback() {
        let gitlab = "compiling...\nerror[E0308]: mismatched types\nERROR: Job failed: exit code 1\ncleaning up\n";
        let (ex, trunc, _) = excerpt_log(gitlab, &[], 50, 8192, true);
        assert!(trunc);
        assert!(ex.ends_with("ERROR: Job failed: exit code 1"));
        assert!(!ex.contains("cleaning up"));

        let plain = "a\nb\nc\nd\n";
        let (ex2, trunc2, _) = excerpt_log(plain, &[], 2, 8192, true);
        assert!(trunc2);
        assert_eq!(ex2, "c\nd");
    }

    #[test]
    fn filter_annotations_drops_noise_and_caps_at_ten() {
        let mut anns = vec![
            JobAnnotation {
                path: Some(".github".into()),
                start_line: Some(1),
                end_line: Some(1),
                level: Some("warning".into()),
                title: None,
                message: "The ubuntu-latest label will migrate to Ubuntu 24.04".into(),
            },
            JobAnnotation {
                path: Some(".github".into()),
                start_line: Some(2),
                end_line: Some(2),
                level: Some("failure".into()),
                title: None,
                message: "Process completed with exit code 101.".into(),
            },
        ];
        for i in 0..12 {
            anns.push(JobAnnotation {
                path: Some("src/lib.rs".into()),
                start_line: Some(i),
                end_line: Some(i),
                level: Some("failure".into()),
                title: Some(format!("err {i}")),
                message: format!("real error {i}"),
            });
        }
        let kept = filter_annotations(anns);
        assert_eq!(kept.len(), 10);
        assert_eq!(kept[0].message, "real error 0");
    }

    #[test]
    fn runner_failed_detects_unstarted_and_lost_runner() {
        let base_job = WorkflowJob {
            id: "1".into(),
            run_id: "10".into(),
            name: "test".into(),
            status: "completed".into(),
            conclusion: Some("failure".into()),
            runner_name: Some("hosted-1".into()),
            url: None,
            started_at: Some("2027-01-01T10:00:00Z".parse().unwrap()),
            completed_at: Some("2027-01-01T10:00:10Z".parse().unwrap()),
            steps: vec![
                step("Set up job", "completed", Some("failure"), None, None),
                step("Run tests", "queued", Some("skipped"), None, None),
            ],
        };
        assert!(is_runner_failed(&base_job, &[]));

        let ran_job = WorkflowJob {
            steps: vec![
                step("Set up job", "completed", Some("success"), None, None),
                step("Run tests", "completed", Some("failure"), None, None),
            ],
            ..base_job.clone()
        };
        assert!(!is_runner_failed(&ran_job, &[]));

        let lost_ann = vec![JobAnnotation {
            path: None,
            start_line: None,
            end_line: None,
            level: Some("failure".into()),
            title: None,
            message: "The hosted runner: GitHub Actions 1 lost communication with the server."
                .into(),
        }];
        assert!(is_runner_failed(&ran_job, &lost_ann));

        // GitLab jobs have no steps, but runner_name/started_at show it ran.
        let gitlab_ran = WorkflowJob {
            steps: vec![],
            ..base_job.clone()
        };
        assert!(!is_runner_failed(&gitlab_ran, &[]));

        let never_picked_up = WorkflowJob {
            runner_name: None,
            started_at: None,
            steps: vec![],
            ..base_job
        };
        assert!(is_runner_failed(&never_picked_up, &[]));
    }

    #[test]
    fn tests_from_log_parses_all_nine_runners_and_deduplicates() {
        let log = concat!(
            "2027-01-01T00:00:01Z  FAIL  |unit| test/a.spec.ts > suite > vitest case\n",
            " FAIL  src/b.test.ts (2 s)\n",
            "  ● suite › jest case\n",
            "FAILED tests/test_c.py::test_py - AssertionError: boom\n",
            "tests/test_crash.py::test_abort Fatal Python error: Aborted\n",
            "=== RUN   TestMath\n",
            "    math_test.go:7: want 2\n",
            "--- FAIL: TestMath (0.01s)\n",
            "test mod_a::case_one ... FAILED\n",
            "rspec ./spec/d_spec.rb:12 # Thing does it\n",
            "(fail) bun suite > fails cleanly [12.34ms]\n",
            "(fail) bun suite > fails cleanly [12.34ms]\n",
            "        FAIL [   0.042s] (1/2) my-crate::unit tests::nextest_case\n",
            "  1) [chromium] › tests/e2e/login.spec.ts:12:5 › Login › rejects bad pw ─────\n",
            "  ✘  1 [chromium] › tests/e2e/login.spec.ts:12:5 › Login › rejects bad pw (1.2s)\n",
        );

        let (found, skipped) = extract_failed_tests(&[], Some(log));
        assert_eq!(skipped, 0);
        assert_eq!(
            found,
            vec![
                "test/a.spec.ts > suite > vitest case",
                "src/b.test.ts › suite › jest case",
                "tests/test_c.py::test_py",
                "tests/test_crash.py::test_abort",
                "math_test.go > TestMath",
                "mod_a::case_one",
                "./spec/d_spec.rb:12 # Thing does it",
                "bun suite > fails cleanly",
                "my-crate::unit tests::nextest_case",
                "[chromium] › tests/e2e/login.spec.ts › Login › rejects bad pw",
            ]
        );
    }

    #[test]
    fn extract_failed_tests_skips_bun_error_title_and_uses_log_and_caps_at_20() {
        let bun_ann = vec![JobAnnotation {
            path: Some("test/standard.test.ts".into()),
            start_line: Some(42),
            end_line: Some(42),
            level: Some("failure".into()),
            title: Some("error: expect(received).toEqual(expected)".into()),
            message: "Expected: 1\nReceived: 2".into(),
        }];
        let mut log = String::new();
        for i in 0..25 {
            log.push_str(&format!("(fail) suite > case {i} [1.0ms]\n"));
        }
        let (found, skipped) = extract_failed_tests(&bun_ann, Some(&log));
        assert_eq!(found.len(), 20);
        assert_eq!(skipped, 5);
        assert_eq!(found[0], "suite > case 0");

        let vitest_ann = vec![JobAnnotation {
            path: Some("test/a.spec.ts".into()),
            start_line: Some(10),
            end_line: Some(10),
            level: Some("failure".into()),
            title: Some("test/a.spec.ts > math > adds".into()),
            message: "expected 3".into(),
        }];
        let (from_ann, skipped_ann) = extract_failed_tests(&vitest_ann, Some(&log));
        assert_eq!(from_ann, vec!["test/a.spec.ts > math > adds"]);
        assert_eq!(skipped_ann, 0);
    }

    /// Evaluate excerpt extraction, annotation filtering, and test-name parsing against the
    /// external saved public CI logs corpus (`GITHARBOR_CI_LOGS_DIR`, defaulting to
    /// `/home/phil65/dev/.oss-worktrees/ghr-ci-logs/public`). Run with:
    /// `mbx test -p githarbor --all-features -- --ignored --nocapture eval_saved_public_logs`
    #[test]
    #[ignore = "reads external saved CI logs directory"]
    fn eval_saved_public_logs() {
        #[derive(Deserialize)]
        struct RawStep {
            name: String,
            status: Option<String>,
            conclusion: Option<String>,
            number: Option<u64>,
            started_at: Option<DateTime<Utc>>,
            completed_at: Option<DateTime<Utc>>,
        }
        #[derive(Deserialize)]
        struct RawJob {
            id: u64,
            run_id: Option<u64>,
            name: String,
            status: Option<String>,
            conclusion: Option<String>,
            runner_name: Option<String>,
            html_url: Option<String>,
            started_at: Option<DateTime<Utc>>,
            completed_at: Option<DateTime<Utc>>,
            #[serde(default)]
            steps: Vec<RawStep>,
        }
        #[derive(Deserialize)]
        struct RawAnn {
            path: Option<String>,
            start_line: Option<u64>,
            end_line: Option<u64>,
            annotation_level: Option<String>,
            title: Option<String>,
            #[serde(default)]
            message: String,
        }

        let dir = std::env::var("GITHARBOR_CI_LOGS_DIR")
            .unwrap_or_else(|_| "/home/phil65/dev/.oss-worktrees/ghr-ci-logs/public".into());
        let mut logs: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .expect("read saved CI logs directory")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("log"))
            .collect();
        logs.sort();

        let dump_dir = std::env::var("GITHARBOR_CI_DUMP_EXCERPTS").ok();
        let mut total_excerpt_bytes = 0usize;
        let mut max_excerpt_bytes = 0usize;
        let mut max_excerpt_name = String::new();

        for log_path in &logs {
            let stem = log_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let job_path = log_path.with_extension("job.json");
            let ann_path = log_path.with_extension("annotations.json");

            let raw_log = std::fs::read_to_string(log_path).unwrap_or_default();
            let raw_job: RawJob =
                serde_json::from_str(&std::fs::read_to_string(&job_path).unwrap()).unwrap();
            let raw_anns: Vec<RawAnn> =
                serde_json::from_str(&std::fs::read_to_string(&ann_path).unwrap()).unwrap();

            let job = WorkflowJob {
                id: raw_job.id.to_string(),
                run_id: raw_job.run_id.unwrap_or_default().to_string(),
                name: raw_job.name,
                status: raw_job.status.unwrap_or_default(),
                conclusion: raw_job.conclusion,
                runner_name: raw_job.runner_name,
                url: raw_job.html_url,
                started_at: raw_job.started_at,
                completed_at: raw_job.completed_at,
                steps: raw_job
                    .steps
                    .into_iter()
                    .map(|s| WorkflowStep {
                        name: s.name,
                        status: s.status.unwrap_or_default(),
                        conclusion: s.conclusion,
                        number: s.number,
                        started_at: s.started_at,
                        completed_at: s.completed_at,
                    })
                    .collect(),
            };
            let anns: Vec<JobAnnotation> = raw_anns
                .into_iter()
                .map(|a| JobAnnotation {
                    path: a.path.filter(|s| !s.is_empty()),
                    start_line: a.start_line,
                    end_line: a.end_line,
                    level: a.annotation_level.filter(|s| !s.is_empty()),
                    title: a.title.filter(|s| !s.is_empty()),
                    message: a.message,
                })
                .collect();

            let runner_failed = is_runner_failed(&job, &anns);
            let (failed_tests, skipped_tests) = extract_failed_tests(&anns, Some(&raw_log));
            let filtered_anns = filter_annotations(anns);
            let (excerpt, _trunc, _total) = excerpt_log(
                &raw_log,
                &job.steps,
                DEFAULT_ERROR_LOG_LINES_PER_JOB,
                DEFAULT_ERROR_LOG_BYTES_PER_JOB,
                true,
            );

            let bytes = excerpt.len();
            total_excerpt_bytes += bytes;
            if bytes > max_excerpt_bytes {
                max_excerpt_bytes = bytes;
                max_excerpt_name = format!("{stem} ({})", job.name);
            }
            println!(
                "{stem} | {} | {} B | runner_failed={} | tests={} (+{}) {:?} | anns={}",
                job.name,
                bytes,
                runner_failed,
                failed_tests.len(),
                skipped_tests,
                failed_tests,
                filtered_anns.len(),
            );
            if dump_dir.as_deref() == Some("1") {
                println!("--- EXCERPT {stem} ---\n{excerpt}\n--- END {stem} ---");
            }
        }
        let mean = if logs.is_empty() {
            0
        } else {
            total_excerpt_bytes / logs.len()
        };
        println!(
            "SUMMARY: jobs={} mean_bytes={} max_bytes={} ({})",
            logs.len(),
            mean,
            max_excerpt_bytes,
            max_excerpt_name
        );
    }
}
