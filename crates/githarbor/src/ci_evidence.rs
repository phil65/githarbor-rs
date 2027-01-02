//! Extracting concise failure evidence from CI job logs, steps, and annotations.
//!
//! Error-centered excerpting, runner-image/no-runner detection, and the Vitest/Jest/pytest/
//! go-test/cargo-test/RSpec test-name patterns are adapted from RelayRunner
//! (`apps/api/src/reports/job-failures.ts` and `apps/api/src/checks/failing-tests.ts`,
//! Apache-2.0), extended here with streaming single-pass scanning, first-failed-step scoping,
//! GitLab markers, and patterns for `bun test`, `cargo nextest`, Playwright, and pytest fatal
//! aborts.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};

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
const RUNNER_LOG_TAIL_LINES: usize = 20;
const GO_LOOKBACK_LINES: usize = 50;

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
/// preserving fractional seconds up to nanosecond precision.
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
    let mut nanos: u32 = 0;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        let mut scale: u32 = 100_000_000;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            if scale > 0 {
                nanos += (bytes[i] - b'0') as u32 * scale;
                scale /= 10;
            }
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
        .and_then(|d| d.and_hms_nano_opt(hour, min, sec, nanos))
        .map(|dt| DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc));
    match ts {
        Some(dt) => (Some(dt), &line[i..]),
        None => (None, line),
    }
}

/// Iterate lines of `raw` as borrowed slices with their `(start, end)` byte offsets (excluding `\n`
/// and any trailing `\r`), without allocating.
fn iter_lines(raw: &str) -> impl Iterator<Item = (usize, usize, &str)> {
    let bytes = raw.as_bytes();
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        if pos >= bytes.len() {
            return None;
        }
        let start = pos;
        let rel_end = bytes[start..]
            .iter()
            .position(|&b| b == b'\n')
            .unwrap_or(bytes.len() - start);
        let end = start + rel_end;
        pos = end + 1;
        let line = raw[start..end]
            .strip_suffix('\r')
            .unwrap_or(&raw[start..end]);
        Some((start, end, line))
    })
}

fn clean_ansi(s: &str, strip_ansi: bool) -> Cow<'_, str> {
    if !strip_ansi || !s.as_bytes().contains(&0x1b) {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(strip_ansi_codes(s))
    }
}

#[derive(Clone, Copy)]
struct StepWindow {
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    next_start: Option<DateTime<Utc>>,
}

/// Classify whether a log line timestamp falls in `[start, end]` of the first failed step.
///
/// Returns `Some(true)` for a clear match, `Some(false)` when the step has whole-second precision
/// only and the line's second also fits `next_start`, or `None` when outside the step window.
fn classify_step_ts(ts: DateTime<Utc>, win: StepWindow) -> Option<bool> {
    if ts < win.start {
        return None;
    }
    if win.end.timestamp_subsec_nanos() != 0 {
        return (ts <= win.end).then_some(true);
    }
    // Whole-second step end: the entire last second belongs to the step.
    if ts.timestamp() > win.end.timestamp() {
        return None;
    }
    let ambiguous = win.next_start.is_some_and(|ns| {
        if ns.timestamp_subsec_nanos() != 0 {
            ts >= ns
        } else {
            ts.timestamp() >= ns.timestamp()
        }
    });
    Some(!ambiguous)
}

/// Extract an error-centered log excerpt from the **whole** log in a single borrowed pass,
/// stripping timestamps and ANSI codes only from lines that can match or are kept.
///
/// Order of trust for the excerpt's end:
/// 1. When `steps` gives timestamps for the first failed step: the last marked line (`##[error]`,
///    or `ERROR: Job failed`) within that step's time window (even if after `Post job cleanup.`),
///    preferring lines that do not overlap the next step's start second, except for the line with
///    the step's exit code. If that step has no marked line, ends at the last line within its time window rather than another step's error.
/// 2. Without step timestamps (or if no log lines carry timestamps inside the step): the last
///    `##[error]` before `Post job cleanup.` (if any precedes cleanup), else the last `##[error]`,
///    else GitLab's `ERROR: Job failed`, else the tail.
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

    let step_window = first_failed_step_window(steps);

    let mut last_non_blank_end: Option<usize> = None;
    let mut post_cleanup_seen = false;
    let mut err_before_cleanup: Option<usize> = None;
    let mut err_any: Option<usize> = None;
    let mut gitlab_any: Option<usize> = None;

    let mut step_clear_err: Option<usize> = None;
    let mut step_ambig_err: Option<usize> = None;
    let mut step_clear_gitlab: Option<usize> = None;
    let mut step_ambig_gitlab: Option<usize> = None;
    let mut step_exit_seen = false;
    let mut step_clear_last: Option<usize> = None;
    let mut step_ambig_last: Option<usize> = None;

    for (_start, end, raw_line) in iter_lines(raw) {
        let (ts, rest) = strip_leading_timestamp(raw_line);
        let has_esc = strip_ansi && rest.as_bytes().contains(&0x1b);

        let is_blank = if !has_esc {
            rest.trim().is_empty()
        } else {
            clean_ansi(rest, true).trim().is_empty()
        };
        if is_blank {
            continue;
        }
        last_non_blank_end = Some(end);

        // Only strip ANSI when a marker substring could possibly be present.
        let maybe_error = rest.contains("##[error]") || (has_esc && rest.contains("error]"));
        let maybe_gitlab =
            rest.contains("ERROR: Job failed") || (has_esc && rest.contains("Job failed"));
        let maybe_cleanup = !post_cleanup_seen && rest.contains("Post job cleanup.");

        let (is_error, is_gitlab, is_cleanup) = if maybe_error || maybe_gitlab || maybe_cleanup {
            let text = clean_ansi(rest, strip_ansi);
            (
                text.contains("##[error]"),
                text.contains("ERROR: Job failed"),
                !post_cleanup_seen && text.trim() == "Post job cleanup.",
            )
        } else {
            (false, false, false)
        };

        if is_cleanup {
            post_cleanup_seen = true;
        }
        if is_error {
            err_any = Some(end);
            if !post_cleanup_seen {
                err_before_cleanup = Some(end);
            }
        } else if is_gitlab {
            gitlab_any = Some(end);
        }

        if let (Some(win), Some(line_ts)) = (step_window, ts)
            && let Some(is_clear) = classify_step_ts(line_ts, win)
        {
            // The runner closes a failed step with its exit code, mostly in the second in which the
            // next step starts: the first such line is this step's.
            let is_exit =
                is_error && !is_clear && !step_exit_seen && rest.contains(" with exit code ");
            step_exit_seen |= is_exit;
            if is_clear || is_exit {
                step_clear_last = Some(end);
                if is_error {
                    step_clear_err = Some(end);
                } else if is_gitlab {
                    step_clear_gitlab = Some(end);
                }
            } else {
                step_ambig_last = Some(end);
                if is_error {
                    step_ambig_err = Some(end);
                } else if is_gitlab {
                    step_ambig_gitlab = Some(end);
                }
            }
        }
    }

    let Some(last_nb) = last_non_blank_end else {
        return (String::new(), false, total_bytes);
    };

    let anchor_end = if step_window.is_some() {
        step_clear_err
            .or(step_ambig_err)
            .or(step_clear_gitlab)
            .or(step_ambig_gitlab)
            .or(step_clear_last)
            .or(step_ambig_last)
            .or(err_before_cleanup)
            .or(err_any)
            .or(gitlab_any)
            .unwrap_or(last_nb)
    } else {
        err_before_cleanup
            .or(err_any)
            .or(gitlab_any)
            .unwrap_or(last_nb)
    };

    let anchor_end = message_end(raw, anchor_end, max_lines / 2);

    // Walk backwards from `anchor_end`, keeping at most `max_lines` and `max_bytes`.
    let mut kept: Vec<String> = Vec::with_capacity(max_lines.min(64));
    let mut kept_bytes = 0usize;
    let mut cursor = anchor_end;
    let mut truncated = anchor_end < last_nb;

    while kept.len() < max_lines {
        let line_start = raw[..cursor].rfind('\n').map_or(0, |nl| nl + 1);
        let raw_line = raw[line_start..cursor]
            .strip_suffix('\r')
            .unwrap_or(&raw[line_start..cursor]);
        let (_, rest) = strip_leading_timestamp(raw_line);
        let cleaned = clean_ansi(rest, strip_ansi);

        let added = cleaned.len() + usize::from(!kept.is_empty());
        if !kept.is_empty() && kept_bytes + added > max_bytes {
            truncated = true;
            break;
        }
        kept_bytes += added;
        kept.push(cleaned.into_owned());

        if line_start == 0 {
            break;
        }
        cursor = line_start - 1;
        if kept.len() == max_lines {
            // There is at least one line before `line_start`.
            truncated = true;
        }
    }

    kept.reverse();
    let mut out = String::with_capacity(kept_bytes.min(max_bytes));
    for (idx, line) in kept.iter().enumerate() {
        if idx > 0 {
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

/// Where the message of the marked line that ends at `end` is over: GitHub stamps only the first line
/// of a message, so the lines without a time after it belong to it.
fn message_end(raw: &str, end: usize, max_more: usize) -> usize {
    let line_start = raw[..end].rfind('\n').map_or(0, |nl| nl + 1);
    let (ts, rest) = strip_leading_timestamp(&raw[line_start..end]);
    if ts.is_none() || !rest.contains("##[error]") || end >= raw.len() {
        return end;
    }
    let from = end + 1;
    let mut last = end;
    for (_, line_end, line) in iter_lines(&raw[from..]).take(max_more) {
        if strip_leading_timestamp(line).0.is_some() {
            break;
        }
        if !clean_ansi(line, true).trim().is_empty() {
            last = from + line_end;
        }
    }
    last
}

fn first_failed_step_window(steps: &[WorkflowStep]) -> Option<StepWindow> {
    let fi = steps
        .iter()
        .position(|s| is_failed_outcome(&s.status, s.conclusion.as_deref()))?;
    let step = &steps[fi];
    let (start, end) = (step.started_at?, step.completed_at?);
    let next_start = steps[fi + 1..]
        .iter()
        .filter_map(|s| s.started_at)
        .find(|&ns| ns >= start);
    Some(StepWindow {
        start,
        end,
        next_start,
    })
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
/// True when:
/// - GitHub annotations report no runner acquired or lost runner communication (adapted from
///   RelayRunner, Apache-2.0),
/// - The end of the log has a runner-emitted `##[error]` line reporting runner shutdown or lost
///   communication (not plain stdout inside a test), or
/// - The job is not cancelled, reports steps, and no user step ever ran.
///
/// Never true for a cancelled job without an explicit runner-failure sign, and never inferred from
/// missing `runner_name` / `started_at` alone on forges that do not report steps.
pub fn is_runner_failed(
    job: &WorkflowJob,
    raw_annotations: &[JobAnnotation],
    raw_log: Option<&str>,
) -> bool {
    if raw_annotations
        .iter()
        .any(|a| is_runner_failure_annotation(&a.message))
    {
        return true;
    }
    if raw_log.is_some_and(log_tail_has_runner_failure) {
        return true;
    }
    if is_cancelled_outcome(&job.status, job.conclusion.as_deref()) {
        return false;
    }
    if !job.steps.is_empty() {
        return !job.steps.iter().any(step_ran);
    }
    false
}

fn is_cancelled_outcome(status: &str, conclusion: Option<&str>) -> bool {
    let is_cancel = |s: &str| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "cancelled" | "canceled"
        )
    };
    is_cancel(status) || conclusion.is_some_and(is_cancel)
}

fn log_tail_has_runner_failure(raw_log: &str) -> bool {
    let mut cursor = raw_log.len();
    let mut seen_non_blank = 0usize;
    while seen_non_blank < RUNNER_LOG_TAIL_LINES {
        let line_start = raw_log[..cursor].rfind('\n').map_or(0, |nl| nl + 1);
        let raw_line = raw_log[line_start..cursor]
            .strip_suffix('\r')
            .unwrap_or(&raw_log[line_start..cursor]);
        let (_, rest) = strip_leading_timestamp(raw_line);
        let cleaned = clean_ansi(rest, true);
        let trimmed = cleaned.trim();
        if !trimmed.is_empty() {
            seen_non_blank += 1;
            if let Some(msg) = trimmed.strip_prefix("##[error]") {
                let lower = msg.to_ascii_lowercase();
                if lower.contains("the runner has received a shutdown signal")
                    || lower.contains("lost communication with the server")
                {
                    return true;
                }
            }
        }
        if line_start == 0 {
            break;
        }
        cursor = line_start - 1;
    }
    false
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

/// Extract unique failed test names for a job: names found in the whole log go first, and
/// failure annotations on test files fill in if the log yielded none. Caps at
/// [`MAX_FAILED_TESTS_PER_JOB`] and returns `(names, omitted_count)`.
pub fn extract_failed_tests(
    annotations: &[JobAnnotation],
    raw_log: Option<&str>,
) -> (Vec<String>, usize) {
    let mut names = raw_log.map(tests_from_log).unwrap_or_default();
    if names.is_empty() {
        names = annotations
            .iter()
            .filter_map(test_from_annotation)
            .collect();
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
/// `failing-tests.ts`, Apache-2.0). Requires a non-empty, non-error title so title-less or
/// linter/Bun error annotations do not pose as test names.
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
    let title = annotation
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())?;
    if looks_like_error_title(title) {
        return None;
    }
    let combined = if title.contains(&path) {
        title.to_string()
    } else {
        format!("{path} > {title}")
    };
    Some(clean_test_name(&combined))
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
    has_js_test_suffix(file)
}

fn has_js_ext(file: &str) -> bool {
    let lower = file.to_ascii_lowercase();
    [".js", ".jsx", ".ts", ".tsx", ".cjs", ".mjs", ".cts", ".mts"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn has_js_test_suffix(file_lower: &str) -> bool {
    for ext in [".js", ".jsx", ".ts", ".tsx", ".cjs", ".mjs", ".cts", ".mts"] {
        if let Some(stem) = file_lower.strip_suffix(ext)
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum PwSection {
    None,
    Failed,
    Flaky,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NextestOutcome {
    Failed,
    Passed,
}

/// Fast ASCII/UTF-8 hint check so 100 MB logs with colour codes skip `strip_ansi_codes` on
/// ordinary lines that cannot match any runner pattern or summary header.
fn line_could_match_test(rest: &str) -> bool {
    rest.contains("FAIL")
        || rest.contains("●")
        || rest.contains("Fatal Python error:")
        || rest.contains("rspec ")
        || rest.contains("(fail)")
        || rest.contains("TIMEOUT")
        || rest.contains("ABORT")
        || rest.contains("PASS")
        || rest.contains("FLAKY")
        || rest.contains("›")
        || rest.contains(" > ")
        || rest.contains("failed")
        || rest.contains("flaky")
        || rest.contains("passed")
        || rest.contains("skipped")
        || rest.contains("did not run")
        || rest.contains("timed out")
}

/// Extract failed test names from a whole CI log in a single borrowed streaming pass across
/// Vitest, Jest, pytest, `go test`, `cargo test`, RSpec, `bun test`, `cargo nextest`, and
/// Playwright.
///
/// Patterns for Vitest, Jest, pytest, `go test`, `cargo test`, and RSpec are adapted from
/// RelayRunner (`apps/api/src/checks/failing-tests.ts`, Apache-2.0).
pub fn tests_from_log(raw: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut jest_file = String::new();
    let mut prev_raw_lines: VecDeque<&str> = VecDeque::with_capacity(GO_LOOKBACK_LINES + 1);

    // Track nextest outcomes so tests that fail on try 1 and pass on retry are excluded.
    let mut nextest_order: Vec<String> = Vec::new();
    let mut nextest_failed: HashMap<String, bool> = HashMap::new();

    // Track Playwright end summary (`N failed` / `N flaky`) vs inline failures.
    let mut pw_section = PwSection::None;
    let mut pw_summary_failed: Vec<String> = Vec::new();
    let mut pw_summary_flaky: HashSet<String> = HashSet::new();
    let mut pw_inline: Vec<String> = Vec::new();

    let mut lines = iter_lines(raw).peekable();
    while let Some((_start, _end, raw_line)) = lines.next() {
        let (_, rest) = strip_leading_timestamp(raw_line);
        if line_could_match_test(rest) {
            let cleaned_cow = clean_ansi(rest, true);
            let line = cleaned_cow
                .strip_prefix("##[error]")
                .unwrap_or(&cleaned_cow);

            if let Some(new_section) = parse_playwright_section_header(line) {
                pw_section = new_section;
            } else if pw_section != PwSection::None {
                if line.trim().is_empty() || line.starts_with("##[") {
                    pw_section = PwSection::None;
                } else if let Some(entry) = parse_playwright_entry(line.trim()) {
                    let clean = clean_test_name(&entry);
                    match pw_section {
                        PwSection::Failed => pw_summary_failed.push(clean),
                        PwSection::Flaky => {
                            pw_summary_flaky.insert(clean);
                        }
                        PwSection::None => {}
                    }
                    push_prev_line(&mut prev_raw_lines, raw_line);
                    continue;
                } else {
                    pw_section = PwSection::None;
                }
            }

            if let Some(file) = parse_jest_file_line(line) {
                jest_file.clear();
                jest_file.push_str(file);
            } else if let Some((outcome, name)) = parse_nextest_event(line) {
                let clean = clean_test_name(&name);
                match outcome {
                    NextestOutcome::Failed => {
                        if !nextest_failed.contains_key(&clean) {
                            nextest_order.push(clean.clone());
                        }
                        nextest_failed.insert(clean, true);
                    }
                    NextestOutcome::Passed => {
                        nextest_failed.insert(clean, false);
                    }
                }
            } else if let Some(name) = parse_vitest_failure(line) {
                names.push(clean_test_name(&name));
            } else if let Some(name) = parse_jest_failure(line, &jest_file) {
                names.push(clean_test_name(&name));
            } else if let Some(name) = parse_pytest_failure(line) {
                names.push(clean_test_name(&name));
            } else if let Some(name) =
                parse_go_test_failure(line, &prev_raw_lines, lines.peek().map(|&(_, _, l)| l))
            {
                names.push(clean_test_name(&name));
            } else if let Some(name) = parse_cargo_test_failure(line) {
                names.push(clean_test_name(&name));
            } else if let Some(name) = parse_rspec_failure(line) {
                names.push(clean_test_name(&name));
            } else if let Some(name) = parse_bun_test_failure(line) {
                names.push(clean_test_name(&name));
            } else if let Some(name) = parse_playwright_inline(line) {
                pw_inline.push(clean_test_name(&name));
            }
        } else if pw_section != PwSection::None
            && (rest.trim().is_empty() || rest.starts_with("##["))
        {
            pw_section = PwSection::None;
        }

        push_prev_line(&mut prev_raw_lines, raw_line);
    }

    for name in nextest_order {
        if nextest_failed.get(&name) == Some(&true) {
            names.push(name);
        }
    }

    if !pw_summary_failed.is_empty() || !pw_summary_flaky.is_empty() {
        names.extend(pw_summary_failed);
    } else {
        names.extend(
            pw_inline
                .into_iter()
                .filter(|name| !pw_summary_flaky.contains(name)),
        );
    }

    names
}

fn push_prev_line<'a>(buf: &mut VecDeque<&'a str>, line: &'a str) {
    if buf.len() == GO_LOOKBACK_LINES {
        buf.pop_front();
    }
    buf.push_back(line);
}

fn parse_jest_file_line(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("FAIL")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    if rest.starts_with('[') || rest.contains(" > ") {
        return None;
    }
    let file = rest.split_whitespace().next()?;
    let after = rest[file.len()..].trim();
    if !after.is_empty() && !(after.starts_with('(') && after.ends_with(')')) {
        return None;
    }
    has_js_ext(file).then_some(file)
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
    let (head, _) = rest.split_once(" > ")?;
    if head.is_empty() || head.contains(char::is_whitespace) || !has_js_ext(head) {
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

/// Cut a pytest `FAILED <nodeid> - <reason>` line at `" - "` only when outside `[...]` brackets,
/// so parametrized IDs containing spaces or `" - "` stay intact.
fn split_pytest_node_id(rest: &str) -> &str {
    let bytes = rest.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b' ' if depth == 0 && rest[i..].starts_with(" - ") => {
                return rest[..i].trim();
            }
            _ => {}
        }
        i += 1;
    }
    rest.trim()
}

fn is_pytest_node_id(node: &str) -> bool {
    let Some((file, test)) = node.split_once("::") else {
        return false;
    };
    !test.is_empty() && file.ends_with(".py") && !file.contains(char::is_whitespace)
}

fn parse_pytest_failure(line: &str) -> Option<String> {
    if let Some(rest) = line.strip_prefix("FAILED ") {
        let node = split_pytest_node_id(rest);
        if is_pytest_node_id(node) {
            return Some(node.to_string());
        }
    }
    if let Some((before, _)) = line.split_once(" Fatal Python error:") {
        let node = before.trim();
        if is_pytest_node_id(node) && !node.contains(char::is_whitespace) {
            return Some(node.to_string());
        }
    }
    None
}

fn parse_go_test_failure(
    line: &str,
    prev_raw_lines: &VecDeque<&str>,
    next_raw_line: Option<&str>,
) -> Option<String> {
    let rest = line.trim_start().strip_prefix("--- FAIL: ")?;
    let mut parts = rest.split_whitespace();
    let test = parts.next()?;
    let dur = parts.next()?;
    if test.is_empty() || !(dur.starts_with('(') && dur.ends_with("s)")) {
        return None;
    }
    let file = go_test_file(prev_raw_lines, next_raw_line, test);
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

fn go_test_file(
    prev_raw_lines: &VecDeque<&str>,
    next_raw_line: Option<&str>,
    test: &str,
) -> Option<String> {
    if let Some(next_raw) = next_raw_line {
        let (_, next_rest) = strip_leading_timestamp(next_raw);
        let next_clean = clean_ansi(next_rest, true);
        if let Some(file) = go_location(&next_clean) {
            return Some(file.to_string());
        }
    }
    let run_marker = format!("=== RUN   {test}");
    let mut found: Option<String> = None;
    for &raw in prev_raw_lines.iter().rev() {
        let (_, rest) = strip_leading_timestamp(raw);
        let clean = clean_ansi(rest, true);
        if clean.trim_end() == run_marker {
            return found;
        }
        if found.is_none()
            && let Some(file) = go_location(&clean)
        {
            found = Some(file.to_string());
        }
    }
    None
}

fn parse_cargo_test_failure(line: &str) -> Option<String> {
    let mid = line
        .strip_prefix("test ")?
        .strip_suffix(" ... FAILED")?
        .trim();
    if mid.is_empty() {
        return None;
    }
    let is_unit = !mid.contains(char::is_whitespace);
    let is_doctest = mid.contains(" - ") && mid.contains("(line ");
    (is_unit || is_doctest).then(|| mid.to_string())
}

fn parse_rspec_failure(line: &str) -> Option<String> {
    let rest = line.strip_prefix("rspec ")?;
    let (loc, desc) = rest.split_once(" # ")?;
    if loc.is_empty() || loc.contains(char::is_whitespace) || desc.trim().is_empty() {
        return None;
    }
    if !(loc.contains("_spec.rb") || loc.contains(".rb:")) {
        return None;
    }
    Some(format!("{loc} # {}", desc.trim()))
}

fn parse_bun_test_failure(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("(fail) ")?;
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

fn parse_nextest_event(line: &str) -> Option<(NextestOutcome, String)> {
    let mut trimmed = line.trim_start();
    // Optional retry prefix: "TRY 2 FAIL [ 0.118s] ..." or "TRY 2 PASS [ 0.095s] ..."
    let mut had_try_prefix = false;
    if let Some(after_try) = trimmed.strip_prefix("TRY ") {
        let digits = after_try.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && after_try[digits..].starts_with(char::is_whitespace) {
            had_try_prefix = true;
            trimmed = after_try[digits..].trim_start();
        }
    }

    let (outcome, rest) = if let Some(r) = ["FAIL", "TIMEOUT", "LEAK-FAIL", "ABORT"]
        .iter()
        .find_map(|tag| trimmed.strip_prefix(tag))
    {
        (NextestOutcome::Failed, r)
    } else if let Some(r) = trimmed.strip_prefix("FLAKY") {
        (NextestOutcome::Passed, r)
    } else {
        (NextestOutcome::Passed, trimmed.strip_prefix("PASS")?)
    };

    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut rest = rest.trim_start();

    // FLAKY may carry "2/2 " before "[ 0.042s]".
    if !rest.starts_with('[')
        && let Some((ratio, after_ratio)) = rest.split_once(char::is_whitespace)
        && ratio.contains('/')
        && ratio.bytes().all(|b| b.is_ascii_digit() || b == b'/')
    {
        rest = after_ratio.trim_start();
    }

    let after_open = rest.strip_prefix('[')?;
    let (dur, after_close) = after_open.split_once(']')?;
    let dur = dur.trim();
    if !dur.ends_with('s') || !dur.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return None;
    }

    let mut name = after_close.trim();
    let mut had_retry_badge = false;
    if let Some(after_paren) = name.strip_prefix('(')
        && let Some((badge, tail)) = after_paren.split_once(')')
        && badge.contains('/')
        && badge.bytes().all(|b| b.is_ascii_digit() || b == b'/')
    {
        had_retry_badge = true;
        name = tail.trim_start();
    }

    // Ignore plain non-retry PASS lines to keep the map small on large passing suites.
    if outcome == NextestOutcome::Passed
        && !had_try_prefix
        && !had_retry_badge
        && !trimmed.starts_with("FLAKY")
    {
        return None;
    }

    (!name.is_empty() && name.contains(char::is_whitespace)).then(|| (outcome, name.to_string()))
}

fn parse_playwright_section_header(line: &str) -> Option<PwSection> {
    let trimmed = line.trim();
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = trimmed[digits..].strip_prefix(' ')?;
    if rest == "failed" {
        Some(PwSection::Failed)
    } else if rest == "flaky" {
        Some(PwSection::Flaky)
    } else if rest.starts_with("passed")
        || rest.starts_with("skipped")
        || rest.starts_with("did not run")
        || rest.starts_with("timed out")
    {
        Some(PwSection::None)
    } else {
        None
    }
}

fn parse_playwright_inline(line: &str) -> Option<String> {
    let trimmed = line.trim();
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
    parse_playwright_entry(rest)
}

fn parse_playwright_entry(rest: &str) -> Option<String> {
    let rest = rest.strip_prefix("- ").unwrap_or(rest).trim();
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
    fn excerpt_error_mode_centers_on_error_and_ignores_post_cleanup_without_step_times() {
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
    fn excerpt_trusts_first_failed_step_even_after_cleanup_or_without_error_marker() {
        // 1. Only Post step failed, even though an earlier continue-on-error step emitted ##[error].
        let post_steps = vec![
            step(
                "Run tests",
                "completed",
                Some("success"),
                Some("2027-01-01T10:00:00Z"),
                Some("2027-01-01T10:00:05Z"),
            ),
            step(
                "Post Cache",
                "completed",
                Some("failure"),
                Some("2027-01-01T10:00:06Z"),
                Some("2027-01-01T10:00:09Z"),
            ),
        ];
        let post_log = "\
2027-01-01T10:00:03.000Z ##[error]ignored continue-on-error\n\
2027-01-01T10:00:06.000Z Post job cleanup.\n\
2027-01-01T10:00:08.000Z cache upload failed\n\
2027-01-01T10:00:09.100Z ##[error]Post cache failed\n";
        let (ex, _, _) = excerpt_log(post_log, &post_steps, 50, 8192, true);
        assert!(ex.ends_with("##[error]Post cache failed"), "{ex}");

        // 2. First failed step has NO ##[error] line -> end at its last line, not step 2's error.
        let no_mark_steps = vec![
            step(
                "Build",
                "completed",
                Some("failure"),
                Some("2027-01-01T10:00:00Z"),
                Some("2027-01-01T10:00:04Z"),
            ),
            step(
                "After",
                "completed",
                Some("failure"),
                Some("2027-01-01T10:00:05Z"),
                Some("2027-01-01T10:00:08Z"),
            ),
        ];
        let no_mark_log = "\
2027-01-01T10:00:02.000Z linker error in Build\n\
2027-01-01T10:00:06.000Z After step failed\n\
2027-01-01T10:00:07.000Z ##[error]After error\n";
        let (ex2, trunc2, _) = excerpt_log(no_mark_log, &no_mark_steps, 50, 8192, true);
        assert!(trunc2);
        assert_eq!(ex2, "linker error in Build");
    }

    #[test]
    fn excerpt_subsecond_and_boundary_second_tie_breaking() {
        // Fractional step timestamps compare with fractional precision.
        let frac_steps = vec![
            step(
                "Step A",
                "completed",
                Some("failure"),
                Some("2027-01-01T10:00:01.000Z"),
                Some("2027-01-01T10:00:01.500Z"),
            ),
            step(
                "Step B",
                "completed",
                Some("failure"),
                Some("2027-01-01T10:00:01.600Z"),
                Some("2027-01-01T10:00:01.900Z"),
            ),
        ];
        let frac_log = "\
2027-01-01T10:00:01.400Z ##[error]error A\n\
2027-01-01T10:00:01.700Z ##[error]error B\n";
        let (ex, _, _) = excerpt_log(frac_log, &frac_steps, 50, 8192, true);
        assert_eq!(ex, "##[error]error A");

        // Whole-second step end overlapping next step's start: clear match beats boundary second.
        let whole_steps = vec![
            step(
                "Step A",
                "completed",
                Some("failure"),
                Some("2027-01-01T10:00:01Z"),
                Some("2027-01-01T10:00:05Z"),
            ),
            step(
                "Step B",
                "completed",
                Some("failure"),
                Some("2027-01-01T10:00:05Z"),
                Some("2027-01-01T10:00:08Z"),
            ),
        ];
        let whole_log = "\
2027-01-01T10:00:04.800Z ##[error]clear error A\n\
2027-01-01T10:00:05.200Z ##[error]boundary error B\n";
        let (ex2, _, _) = excerpt_log(whole_log, &whole_steps, 50, 8192, true);
        assert_eq!(ex2, "##[error]clear error A");

        // When no earlier clear match exists, the boundary second still belongs to Step A.
        let only_boundary = "2027-01-01T10:00:05.100Z ##[error]only boundary error\n";
        let (ex3, _, _) = excerpt_log(only_boundary, &whole_steps, 50, 8192, true);
        assert_eq!(ex3, "##[error]only boundary error");
    }

    #[test]
    fn excerpt_ends_at_the_exit_code_and_keeps_messages_of_several_lines() {
        let steps = |failed_end: &str| {
            vec![
                step(
                    "Run e2e",
                    "completed",
                    Some("failure"),
                    Some("2027-01-01T10:00:00Z"),
                    Some(failed_end),
                ),
                step(
                    "App log",
                    "completed",
                    Some("success"),
                    Some("2027-01-01T10:05:07Z"),
                    Some("2027-01-01T10:05:07Z"),
                ),
            ]
        };
        // As Playwright's reporter writes it: the message first, later the list, then the exit code
        // in the second in which the next step starts.
        let log = "2027-01-01T10:01:25.5Z ##[error]  1) [app] > a.spec.ts:34:1 > saves\n\
                   \x20   Error: expect(received).toBe(expected)\n\n\
                   \x20   Expected: 400\n\
                   \x20   Received: 401\n\n\
                   2027-01-01T10:05:07.1Z   1 failed\n\
                   2027-01-01T10:05:07.5Z ##[error]Process completed with exit code 1.\n\
                   2027-01-01T10:05:07.6Z ##[group]Run cat app.log\n\
                   2027-01-01T10:05:07.7Z ##[error]The tool failed with exit code 3\n";
        let (excerpt, _, _) = excerpt_log(log, &steps("2027-01-01T10:05:07Z"), 50, 8192, true);
        assert!(excerpt.contains("Received: 401"), "{excerpt}");
        assert!(
            excerpt.ends_with("##[error]Process completed with exit code 1."),
            "{excerpt}"
        );

        // Without such a line the whole message is there, and nothing after it.
        let log = "2027-01-01T10:01:25.5Z ##[error]expect(received).toBe(expected)\n\
                   Expected: 400\n\
                   Received: 401\n\n\
                   2027-01-01T10:01:26.0Z (pass) another one\n";
        let (excerpt, truncated, _) =
            excerpt_log(log, &steps("2027-01-01T10:05:06Z"), 50, 8192, true);
        assert!(excerpt.ends_with("Received: 401"), "{excerpt}");
        assert!(truncated);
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
    fn runner_failed_rules_cover_steps_annotations_log_tail_and_cancellations() {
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
        assert!(is_runner_failed(&base_job, &[], None));

        // Cancelled job without an explicit runner sign is NOT runner_failed.
        let cancelled = WorkflowJob {
            conclusion: Some("cancelled".into()),
            ..base_job.clone()
        };
        assert!(!is_runner_failed(&cancelled, &[], None));

        let ran_job = WorkflowJob {
            steps: vec![
                step("Set up job", "completed", Some("success"), None, None),
                step("Run tests", "completed", Some("failure"), None, None),
            ],
            ..base_job.clone()
        };
        assert!(!is_runner_failed(&ran_job, &[], None));

        // Log tail runner ##[error] counts; plain stdout inside a test does not.
        let runner_log =
            "2027-01-01T10:00:09Z ##[error]The runner has received a shutdown signal.\n";
        assert!(is_runner_failed(&ran_job, &[], Some(runner_log)));
        assert!(is_runner_failed(&cancelled, &[], Some(runner_log)));

        let test_stdout = "assert msg == 'The runner has received a shutdown signal.'\n##[error]Process completed with exit code 1.\n";
        assert!(!is_runner_failed(&ran_job, &[], Some(test_stdout)));

        // Forge without steps + missing runner_name/started_at alone is NOT runner_failed.
        let no_steps = WorkflowJob {
            runner_name: None,
            started_at: None,
            steps: vec![],
            ..base_job
        };
        assert!(!is_runner_failed(&no_steps, &[], None));

        let lost_ann = vec![JobAnnotation {
            path: None,
            start_line: None,
            end_line: None,
            level: Some("failure".into()),
            title: None,
            message: "The hosted runner: GitHub Actions 1 lost communication with the server."
                .into(),
        }];
        assert!(is_runner_failed(&no_steps, &lost_ann, None));
    }

    #[test]
    fn tests_from_log_parses_all_runners_filters_false_positives_and_handles_retries() {
        let log = concat!(
            "✗ Build failed in 7ms\n",
            "FAIL status > 0\n",
            "test the server ... FAILED\n",
            "FAILED foo::bar - not python\n",
            "2027-01-01T00:00:01Z  FAIL  |unit| test/a.spec.ts > suite > vitest case\n",
            " FAIL  src/b.test.ts (2 s)\n",
            "  ● suite › jest case\n",
            "FAILED tests/test_c.py::test_py[a - b] - AssertionError: boom\n",
            "FAILED tests/test_c.py::test_space[hello world] - ValueError\n",
            "tests/test_crash.py::test_abort Fatal Python error: Aborted\n",
            "=== RUN   TestMath\n",
            "    math_test.go:7: want 2\n",
            "--- FAIL: TestMath (0.01s)\n",
            "test mod_a::case_one ... FAILED\n",
            "rspec ./spec/d_spec.rb:12 # Thing does it\n",
            "(fail) bun suite > fails cleanly [12.34ms]\n",
            "(fail) bun suite > fails cleanly [12.34ms]\n",
            "        FAIL [   0.042s] (1/2) my-crate::unit tests::flaky_nextest\n",
            "  TRY 2 PASS [   0.041s] my-crate::unit tests::flaky_nextest\n",
            "  TRY 2 FAIL [   0.118s] my-crate::unit tests::nextest_case\n",
            "  1) [chromium] › tests/e2e/flaky.spec.ts:5:3 › Flaky › recovers ─────\n",
            "  2) [chromium] › tests/e2e/login.spec.ts:12:5 › Login › rejects bad pw ─────\n",
            "  1 flaky\n",
            "    [chromium] › tests/e2e/flaky.spec.ts:5:3 › Flaky › recovers ─────\n",
            "  1 failed\n",
            "    [chromium] › tests/e2e/login.spec.ts:12:5 › Login › rejects bad pw ─────\n",
            "  10 passed (5.0s)\n",
        );

        let (found, skipped) = extract_failed_tests(&[], Some(log));
        assert_eq!(skipped, 0);
        assert_eq!(
            found,
            vec![
                "test/a.spec.ts > suite > vitest case",
                "src/b.test.ts › suite › jest case",
                "tests/test_c.py::test_py[a - b]",
                "tests/test_c.py::test_space[hello world]",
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
    fn extract_failed_tests_prefers_log_over_lint_or_titleless_annotations_and_caps_at_20() {
        let lint_ann = vec![
            JobAnnotation {
                path: Some("tests/test_a.py".into()),
                start_line: Some(10),
                end_line: Some(10),
                level: Some("failure".into()),
                title: Some("ruff F401".into()),
                message: "unused import".into(),
            },
            JobAnnotation {
                path: Some("tests/test_b.py".into()),
                start_line: Some(5),
                end_line: Some(5),
                level: Some("failure".into()),
                title: None,
                message: "syntax error".into(),
            },
        ];
        let mut log = String::new();
        for i in 0..25 {
            log.push_str(&format!("(fail) suite > case {i} [1.0ms]\n"));
        }
        // Log names win even when annotations exist on test files.
        let (found, skipped) = extract_failed_tests(&lint_ann, Some(&log));
        assert_eq!(found.len(), 20);
        assert_eq!(skipped, 5);
        assert_eq!(found[0], "suite > case 0");

        // Title-less annotations are ignored even when log has no test names.
        let (no_title, _) = extract_failed_tests(&lint_ann[1..], Some("plain failure\n"));
        assert!(no_title.is_empty());

        // Named test annotation fills in when log yielded none.
        let vitest_ann = vec![JobAnnotation {
            path: Some("test/a.spec.ts".into()),
            start_line: Some(10),
            end_line: Some(10),
            level: Some("failure".into()),
            title: Some("test/a.spec.ts > math > adds".into()),
            message: "expected 3".into(),
        }];
        let (from_ann, skipped_ann) = extract_failed_tests(&vitest_ann, Some("plain failure\n"));
        assert_eq!(from_ann, vec!["test/a.spec.ts > math > adds"]);
        assert_eq!(skipped_ann, 0);
    }

    /// Evaluate excerpt extraction, annotation filtering, and test-name parsing against the
    /// folder of saved CI logs in `GITHARBOR_CI_LOGS_DIR`: for each job `<name>.log`,
    /// `<name>.job.json` and `<name>.annotations.json`. Run with:
    /// `GITHARBOR_CI_LOGS_DIR=... mbx test -p githarbor --all-features -- --ignored --nocapture eval_saved_logs`
    #[test]
    #[ignore = "reads external saved CI logs directory"]
    fn eval_saved_logs() {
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

        let dir = std::env::var("GITHARBOR_CI_LOGS_DIR").expect("GITHARBOR_CI_LOGS_DIR is set");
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

            let runner_failed = is_runner_failed(&job, &anns, Some(&raw_log));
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

    /// Benchmark `excerpt_log` + `tests_from_log` on a synthetic 100 MB log with short lines.
    /// Run with:
    /// `mbx test -p githarbor --all-features --release --lib -- --ignored --nocapture bench_100mb_log`
    #[test]
    #[ignore = "100 MB synthetic benchmark"]
    fn bench_100mb_log() {
        let line = "2027-01-01T10:00:01.123Z ok step line 1234567890\n";
        let target = 100 * 1024 * 1024;
        let mut raw = String::with_capacity(target + 256);
        while raw.len() < target {
            raw.push_str(line);
        }
        raw.push_str(
            "2027-01-01T10:00:02.000Z FAILED tests/test_big.py::test_x - AssertionError\n",
        );
        raw.push_str("2027-01-01T10:00:02.100Z ##[error]Process completed with exit code 1.\n");

        let rss_before = read_vm_rss_kib();
        let start = std::time::Instant::now();
        let (ex, trunc, total) = excerpt_log(&raw, &[], 50, 8192, true);
        let t_excerpt = start.elapsed();
        let t2 = std::time::Instant::now();
        let (tests, _) = extract_failed_tests(&[], Some(&raw));
        let t_tests = t2.elapsed();
        let rss_after = read_vm_rss_kib();
        let hwm = read_vm_hwm_kib();

        assert!(trunc);
        assert_eq!(total, raw.len());
        assert!(ex.contains("test_big.py::test_x"));
        assert_eq!(tests, vec!["tests/test_big.py::test_x"]);
        println!(
            "BENCH 100MB: bytes={} excerpt={:?} tests={:?} total={:?} rss_before={}KiB rss_after={}KiB hwm={}KiB",
            raw.len(),
            t_excerpt,
            t_tests,
            t_excerpt + t_tests,
            rss_before,
            rss_after,
            hwm
        );
    }

    fn read_vm_status_kib(prefix: &str) -> u64 {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines().find_map(|l| {
                    l.strip_prefix(prefix)?
                        .split_whitespace()
                        .next()?
                        .parse()
                        .ok()
                })
            })
            .unwrap_or(0)
    }

    fn read_vm_rss_kib() -> u64 {
        read_vm_status_kib("VmRSS:")
    }

    fn read_vm_hwm_kib() -> u64 {
        read_vm_status_kib("VmHWM:")
    }
}
