//! High-level, token-budgeted composite views built on top of core forge primitives.
//!
//! Designed for coding agents and terminal workflows that otherwise pay an N+1 round-trip tax
//! calling 5–7 individual endpoints just to orient on a PR, triage a failing CI run, or inspect a
//! local workspace. All sub-requests execute concurrently over the shared HTTP connection pool and
//! ETag cache, and optional forge capabilities degrade gracefully into `warnings`.

use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;

use crate::ci_evidence::{
    CiLogMode, DEFAULT_ERROR_LOG_BYTES_PER_JOB, DEFAULT_ERROR_LOG_LINES_PER_JOB, excerpt_log,
    extract_failed_tests, filter_annotations, is_runner_failed,
};
use crate::error::{Error, Result};
#[cfg(any(feature = "local", all(test, feature = "github")))]
use crate::model::CommitStatusState;
use crate::model::{
    CommitStatus, DiffFile, JobAnnotation, ListWorkflowRunsOpts, PullRequest, ReviewThread,
    WorkflowJob, WorkflowRun, WorkspaceStatus,
};
use crate::repository::Repository;
#[cfg(feature = "local")]
use crate::workspace::Workspace;

/// Default unified-diff byte budget for [`PrContext`] (64 KiB).
pub const DEFAULT_PR_DIFF_BYTES: usize = 64 * 1024;
/// Default maximum failing jobs whose logs are fetched during [`CiTriage`].
pub const DEFAULT_MAX_FAILED_JOBS: usize = 5;
/// Default per-job log tail byte budget for [`CiTriage`] (16 KiB).
pub const DEFAULT_LOG_BYTES_PER_JOB: usize = 16 * 1024;
/// Default per-job log tail line budget for [`CiTriage`].
pub const DEFAULT_LOG_LINES_PER_JOB: usize = 200;

/// Options for [`Repository::pr_context`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrContextOpts {
    /// Include the unified PR diff (default: `true`).
    pub include_diff: bool,
    /// Maximum UTF-8 bytes of unified diff to return (default: 64 KiB).
    pub max_diff_bytes: usize,
    /// Filter review threads to unresolved threads only (default: `true`).
    pub unresolved_threads_only: bool,
}

impl Default for PrContextOpts {
    fn default() -> Self {
        Self {
            include_diff: true,
            max_diff_bytes: DEFAULT_PR_DIFF_BYTES,
            unresolved_threads_only: true,
        }
    }
}

/// Complete, token-budgeted context snapshot for a pull / merge request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrContext {
    pub pr: PullRequest,
    pub status: Option<CommitStatus>,
    pub files: Vec<DiffFile>,
    pub review_threads: Vec<ReviewThread>,
    pub diff: Option<String>,
    pub diff_truncated: bool,
    pub diff_total_bytes: usize,
    /// Head commit that `files` and `diff` are of, to merge or approve exactly that. `None` when it
    /// is not known, or when the files or the requested diff could not be read.
    pub diff_head_sha: Option<String>,
    pub warnings: Vec<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Options for [`Repository::ci_triage`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CiTriageOpts {
    /// Explicit workflow / pipeline run ID; if `None`, picks the latest run (optionally filtered by `branch`).
    pub run_id: Option<String>,
    /// Branch filter used when `run_id` is `None`.
    pub branch: Option<String>,
    /// How each failing job's log is sliced (`error` default: 50 lines / 8 KiB around the first
    /// failed step's error; `tail`: 200 lines / 16 KiB from the end).
    #[serde(default)]
    pub log_mode: CiLogMode,
    /// Maximum number of failing jobs whose logs are fetched concurrently (default: `5`).
    pub max_failed_jobs: usize,
    /// Override byte budget per failing job log (default: 8 KiB in `error` mode, 16 KiB in `tail` mode).
    pub max_log_bytes_per_job: Option<usize>,
    /// Override line budget per failing job log (default: 50 in `error` mode, 200 in `tail` mode).
    pub max_log_lines_per_job: Option<usize>,
    /// Strip ANSI escape codes from log excerpts (default: `true`).
    pub strip_ansi: bool,
}

impl CiTriageOpts {
    /// Resolved byte limit for each job's log excerpt, respecting explicit overrides and mode defaults.
    pub fn effective_max_log_bytes(&self) -> usize {
        self.max_log_bytes_per_job.unwrap_or(match self.log_mode {
            CiLogMode::Error => DEFAULT_ERROR_LOG_BYTES_PER_JOB,
            CiLogMode::Tail => DEFAULT_LOG_BYTES_PER_JOB,
        })
    }

    /// Resolved line limit for each job's log excerpt, respecting explicit overrides and mode defaults.
    pub fn effective_max_log_lines(&self) -> usize {
        self.max_log_lines_per_job.unwrap_or(match self.log_mode {
            CiLogMode::Error => DEFAULT_ERROR_LOG_LINES_PER_JOB,
            CiLogMode::Tail => DEFAULT_LOG_LINES_PER_JOB,
        })
    }
}

impl Default for CiTriageOpts {
    fn default() -> Self {
        Self {
            run_id: None,
            branch: None,
            log_mode: CiLogMode::Error,
            max_failed_jobs: DEFAULT_MAX_FAILED_JOBS,
            max_log_bytes_per_job: None,
            max_log_lines_per_job: None,
            strip_ansi: true,
        }
    }
}

/// Failing CI job paired with its failed step names, structured evidence, and log excerpt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FailedJobSummary {
    pub job: WorkflowJob,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_steps: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub runner_failed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<JobAnnotation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_tests: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped_failed_tests: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub log_truncated: bool,
    pub log_total_bytes: usize,
}

/// Compact CI failure triage report for a workflow / pipeline run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CiTriage {
    pub run: Option<WorkflowRun>,
    pub total_jobs: usize,
    pub failed_job_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_jobs: Vec<FailedJobSummary>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped_failed_jobs: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Options for [`Workspace::brief`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkspaceBriefOpts {
    /// Automatically run compact CI triage when CI is failing on the current branch/PR (default: `true`).
    pub include_ci_triage: bool,
    /// Maximum failing jobs to fetch logs for if CI is failing (default: `3`).
    pub max_failed_jobs: usize,
    /// Optional byte limit per failing job log (defaults to `CiTriageOpts`'s mode default).
    pub max_log_bytes_per_job: Option<usize>,
    /// Optional line limit per failing job log (defaults to `CiTriageOpts`'s mode default).
    pub max_log_lines_per_job: Option<usize>,
}

impl Default for WorkspaceBriefOpts {
    fn default() -> Self {
        Self {
            include_ci_triage: true,
            max_failed_jobs: 3,
            max_log_bytes_per_job: None,
            max_log_lines_per_job: None,
        }
    }
}

/// Single-call orientation snapshot joining local `gix` workspace state with remote PR, CI, and
/// review feedback.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkspaceBrief {
    pub status: WorkspaceStatus,
    pub pr: Option<PullRequest>,
    pub commit_status: Option<CommitStatus>,
    pub unresolved_review_threads: Vec<ReviewThread>,
    pub ci_triage: Option<CiTriage>,
    pub warnings: Vec<String>,
}

/// Strip ANSI CSI (`\x1b[...`), OSC (`\x1b]...`), and two-byte escape sequences, and normalize
/// CRLF line endings to LF.
pub fn strip_ansi_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                // CSI sequence: ESC [ ... <0x40..=0x7E>
                b'[' => {
                    i += 2;
                    while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    continue;
                }
                // OSC sequence: ESC ] ... (BEL | ESC \)
                b']' => {
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                // Other 2-byte ESC sequence (e.g. ESC ( B)
                b'(' | b')' | b'*' | b'+' if i + 2 < bytes.len() && bytes[i + 2].is_ascii() => {
                    i += 3;
                    continue;
                }
                b if b.is_ascii() => {
                    i += 2;
                    continue;
                }
                _ => {
                    // Bare ESC followed by a non-ASCII UTF-8 character: drop only the ESC byte so
                    // `i` stays on a valid UTF-8 character boundary.
                    i += 1;
                    continue;
                }
            }
        }
        // Decode next UTF-8 character safely and normalize \r\n -> \n.
        let ch = input[i..].chars().next().unwrap();
        i += ch.len_utf8();
        if ch == '\r' && bytes.get(i) == Some(&b'\n') {
            continue;
        }
        out.push(ch);
    }
    out
}

/// Keep the trailing lines/bytes of a log (where build and test errors live), snapped to valid
/// UTF-8 and line boundaries.
pub fn tail_log(
    raw: &str,
    max_lines: usize,
    max_bytes: usize,
    strip_ansi: bool,
) -> (String, bool, usize) {
    let total_bytes = raw.len();
    let cleaned_owned;
    let text: &str = if strip_ansi {
        cleaned_owned = strip_ansi_codes(raw);
        &cleaned_owned
    } else {
        raw
    };

    if max_lines == 0 || max_bytes == 0 {
        return (String::new(), !text.is_empty(), total_bytes);
    }

    let mut truncated = false;

    // 1. Line cap from the end.
    let mut start = 0usize;
    let line_count = text.lines().count();
    if line_count > max_lines {
        truncated = true;
        let skip = line_count - max_lines;
        let mut seen = 0usize;
        for (idx, b) in text.bytes().enumerate() {
            if b == b'\n' {
                seen += 1;
                if seen == skip {
                    start = idx + 1;
                    break;
                }
            }
        }
    }

    let mut slice = &text[start..];

    // 2. Byte cap from the end, snapped to UTF-8 char boundary + next line start when possible.
    if slice.len() > max_bytes {
        truncated = true;
        let mut byte_start = slice.len() - max_bytes;
        while byte_start < slice.len() && !slice.is_char_boundary(byte_start) {
            byte_start += 1;
        }
        let candidate = &slice[byte_start..];
        if let Some(nl) = candidate.find('\n')
            && nl + 1 < candidate.len()
        {
            slice = &candidate[nl + 1..];
        } else {
            slice = candidate;
        }
    }

    (slice.to_string(), truncated, total_bytes)
}

/// Truncate a UTF-8 string prefix to at most `max_bytes`, preferring a clean newline boundary.
pub fn truncate_utf8_prefix(raw: &str, max_bytes: usize) -> (String, bool, usize) {
    let total_bytes = raw.len();
    if total_bytes <= max_bytes {
        return (raw.to_string(), false, total_bytes);
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &raw[..end];
    let snapped = match prefix.rfind('\n') {
        Some(nl) if nl > 0 => &prefix[..=nl],
        _ => prefix,
    };
    (snapped.to_string(), true, total_bytes)
}

pub(crate) fn is_failed_outcome(status: &str, conclusion: Option<&str>) -> bool {
    let failed_word = |s: &str| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "failure" | "failed" | "timed_out" | "cancelled" | "canceled" | "action_required"
        )
    };
    failed_word(status) || conclusion.is_some_and(failed_word)
}

impl Repository {
    /// Gather PR metadata, combined commit/check status, changed files, review threads, and a
    /// size-bounded unified diff in a single concurrent fan-out.
    ///
    /// Optional sub-queries that are unsupported by the forge or fail transiently degrade into
    /// entries in [`PrContext::warnings`] instead of aborting the call.
    pub async fn pr_context(&self, number: u64, opts: &PrContextOpts) -> Result<PrContext> {
        let (pr, diff_head_sha) = self.get_pr_with_diff_head(number).await?;
        // A fork's branch name means nothing in this repository (or names another branch of it), so
        // the head commit identifies the checks; the name is only a fallback for our own branches.
        let status_ref = match pr.head_sha.as_deref().filter(|sha| !sha.is_empty()) {
            Some(sha) => Some(sha.to_string()),
            None if pr.from_fork == Some(true) || pr.source_branch.is_empty() => None,
            None => Some(pr.source_branch.clone()),
        };

        let status_fut = async {
            match status_ref.as_deref() {
                Some(git_ref) => self.get_commit_status(git_ref).await.map(Some),
                None => Ok(None),
            }
        };
        let files_fut = self.list_pr_files(number);
        let threads_fut = self.list_pr_review_threads(number);
        let diff_fut = async {
            if opts.include_diff {
                self.get_pr_diff(number).await.map(Some)
            } else {
                Ok(None)
            }
        };

        let (status_res, files_res, threads_res, diff_res) =
            tokio::join!(status_fut, files_fut, threads_fut, diff_fut);
        let diff_head_sha = diff_head_sha.filter(|_| files_res.is_ok() && diff_res.is_ok());

        let mut warnings = Vec::new();

        let status = match status_res {
            Ok(None) => {
                warnings.push("commit status unavailable: the forge reports no head commit".into());
                None
            }
            Ok(s) => s,
            Err(e) => {
                warnings.push(format!("commit status unavailable: {e}"));
                None
            }
        };

        let files = match files_res {
            Ok(f) => f,
            Err(e) => {
                warnings.push(format!("PR files unavailable: {e}"));
                Vec::new()
            }
        };

        let mut review_threads = match threads_res {
            Ok(t) => t,
            Err(e) => {
                warnings.push(format!("PR review threads unavailable: {e}"));
                Vec::new()
            }
        };
        if opts.unresolved_threads_only {
            review_threads.retain(|t| !t.is_resolved);
        }

        let (diff, diff_truncated, diff_total_bytes) = match diff_res {
            Ok(Some(raw)) => {
                let (text, trunc, total) = truncate_utf8_prefix(&raw, opts.max_diff_bytes);
                (Some(text), trunc, total)
            }
            Ok(None) => (None, false, 0),
            Err(e) => {
                warnings.push(format!("PR diff unavailable: {e}"));
                (None, false, 0)
            }
        };

        Ok(PrContext {
            pr,
            status,
            files,
            review_threads,
            diff,
            diff_truncated,
            diff_total_bytes,
            diff_head_sha,
            warnings,
        })
    }

    /// Triage a workflow / pipeline run by finding failing jobs, extracting their failed step
    /// names, and fetching ANSI-stripped, tail-truncated logs for failing jobs in parallel.
    pub async fn ci_triage(&self, opts: &CiTriageOpts) -> Result<CiTriage> {
        let run = match opts.run_id.as_deref() {
            Some(id) => Some(self.get_workflow_run(id).await?),
            None => self
                .list_workflow_runs(&ListWorkflowRunsOpts {
                    branch: opts.branch.clone(),
                    limit: Some(1),
                    ..Default::default()
                })
                .await?
                .into_iter()
                .next(),
        };

        let Some(run) = run else {
            return Ok(CiTriage {
                run: None,
                total_jobs: 0,
                failed_job_count: 0,
                failed_jobs: Vec::new(),
                skipped_failed_jobs: 0,
                warnings: Vec::new(),
            });
        };

        self.triage_run(run, opts).await
    }

    /// Triage an already-fetched [`WorkflowRun`] without requesting the run record again.
    pub async fn triage_run(&self, run: WorkflowRun, opts: &CiTriageOpts) -> Result<CiTriage> {
        let jobs = match self.list_workflow_jobs(&run.id).await {
            Ok(jobs) => jobs,
            Err(e) => {
                return Ok(CiTriage {
                    warnings: vec![format!(
                        "workflow jobs unavailable for run '{}': {e}",
                        run.id
                    )],
                    run: Some(run),
                    total_jobs: 0,
                    failed_job_count: 0,
                    failed_jobs: Vec::new(),
                    skipped_failed_jobs: 0,
                });
            }
        };
        let total_jobs = jobs.len();
        let all_failed: Vec<WorkflowJob> = jobs
            .into_iter()
            .filter(|j| is_failed_outcome(&j.status, j.conclusion.as_deref()))
            .collect();
        let failed_job_count = all_failed.len();

        let cap = opts.max_failed_jobs;
        let selected: Vec<WorkflowJob> = all_failed.into_iter().take(cap).collect();
        let skipped_failed_jobs = failed_job_count.saturating_sub(selected.len());

        let log_mode = opts.log_mode;
        let max_lines = opts.effective_max_log_lines();
        let max_bytes = opts.effective_max_log_bytes();
        let strip_ansi = opts.strip_ansi;

        let mut join_set = JoinSet::new();
        for (idx, job) in selected.into_iter().enumerate() {
            let repo = self.clone();
            join_set.spawn(async move {
                let failed_steps: Vec<String> = job
                    .steps
                    .iter()
                    .filter(|s| is_failed_outcome(&s.status, s.conclusion.as_deref()))
                    .map(|s| s.name.clone())
                    .collect();

                let (log_res, ann_res) = tokio::join!(
                    repo.get_job_logs(&job.id),
                    repo.list_job_annotations(&job.id),
                );

                let mut job_warnings = Vec::new();
                let raw_annotations = match ann_res {
                    Ok(anns) => anns,
                    Err(Error::NotSupported { .. }) => Vec::new(),
                    Err(e) => {
                        job_warnings.push(format!(
                            "annotations unavailable for job '{}' ({}): {e}",
                            job.name, job.id
                        ));
                        Vec::new()
                    }
                };

                let raw_log = match log_res {
                    Ok(raw) => Some(raw),
                    Err(e) => {
                        job_warnings.push(format!(
                            "logs unavailable for job '{}' ({}): {e}",
                            job.name, job.id
                        ));
                        None
                    }
                };

                let runner_failed = is_runner_failed(&job, &raw_annotations, raw_log.as_deref());
                let (failed_tests, skipped_failed_tests) =
                    extract_failed_tests(&raw_annotations, raw_log.as_deref());
                let annotations = filter_annotations(raw_annotations);

                let (log_excerpt, log_truncated, log_total_bytes) = match raw_log.as_deref() {
                    Some(raw) => {
                        let (excerpt, trunc, total) = match log_mode {
                            CiLogMode::Error => {
                                excerpt_log(raw, &job.steps, max_lines, max_bytes, strip_ansi)
                            }
                            CiLogMode::Tail => tail_log(raw, max_lines, max_bytes, strip_ansi),
                        };
                        (Some(excerpt), trunc, total)
                    }
                    None => (None, false, 0),
                };

                (
                    idx,
                    FailedJobSummary {
                        job,
                        failed_steps,
                        runner_failed,
                        annotations,
                        failed_tests,
                        skipped_failed_tests,
                        log_excerpt,
                        log_truncated,
                        log_total_bytes,
                    },
                    job_warnings,
                )
            });
        }

        let mut indexed = Vec::with_capacity(failed_job_count.min(cap));
        let mut warnings = Vec::new();
        while let Some(res) = join_set.join_next().await {
            match res {
                Ok((idx, summary, job_warnings)) => {
                    warnings.extend(job_warnings);
                    indexed.push((idx, summary));
                }
                Err(e) => warnings.push(format!("job log fetch task failed: {e}")),
            }
        }
        indexed.sort_by_key(|(idx, _)| *idx);
        let failed_jobs = indexed.into_iter().map(|(_, s)| s).collect();

        Ok(CiTriage {
            run: Some(run),
            total_jobs,
            failed_job_count,
            failed_jobs,
            skipped_failed_jobs,
            warnings,
        })
    }
}

/// Newest runs of a branch that are looked through for those of a commit.
#[cfg(feature = "local")]
const RUNS_OF_COMMIT: usize = 50;
/// Runs of a commit whose jobs are read to find the failed ones.
#[cfg(feature = "local")]
const TRIAGED_RUNS: usize = 5;

/// Triage the run that made the status of `commit` red, with warnings for what it does not show.
///
/// A commit can have several runs, one for each workflow on GitHub, so the newest one of the branch
/// need not be the one that failed.
#[cfg(feature = "local")]
async fn triage_commit(
    remote: &Repository,
    red: &CommitStatus,
    commit: &str,
    opts: &CiTriageOpts,
) -> Result<(Option<CiTriage>, Vec<String>)> {
    let runs = remote
        .list_workflow_runs(&ListWorkflowRunsOpts {
            branch: opts.branch.clone(),
            limit: Some(RUNS_OF_COMMIT),
            ..Default::default()
        })
        .await?;
    let is_of_commit = |run: &&WorkflowRun| {
        let sha = run.commit_sha.as_deref();
        sha.is_none_or(|sha| sha.eq_ignore_ascii_case(commit) || sha.eq_ignore_ascii_case(&red.sha))
    };
    let of_commit: Vec<&WorkflowRun> = runs.iter().filter(is_of_commit).collect();
    let short = commit.get(..12).unwrap_or(commit);
    if of_commit.is_empty()
        && let Some(newest) = runs.first()
    {
        // Runs for a merge of the branch into its target have the commit of the merge.
        let warning = format!(
            "no CI run of commit {short} found, so the triage is of the newest run of the branch"
        );
        return Ok((
            Some(remote.triage_run(newest.clone(), opts).await?),
            vec![warning],
        ));
    }

    // Failed ones, then stopped ones, then those that go on after a job has failed.
    let rank = |run: &WorkflowRun| {
        let mut outcome = [Some(run.status.as_str()), run.conclusion.as_deref()]
            .into_iter()
            .flatten()
            .map(|word| word.trim().to_ascii_lowercase());
        let stopped =
            |word: String| matches!(word.as_str(), "cancelled" | "canceled" | "action_required");
        if !is_failed_outcome(&run.status, run.conclusion.as_deref()) {
            (!run.is_finished()).then_some(2)
        } else {
            Some(usize::from(outcome.any(stopped)))
        }
    };
    let mut suspects: Vec<(usize, &WorkflowRun)> = of_commit
        .into_iter()
        .filter_map(|run| Some((rank(run)?, run)))
        .collect();
    suspects.sort_by_key(|(rank, _)| *rank);
    let mut without_failure: Option<CiTriage> = None;
    let mut skipped_warnings: Vec<String> = Vec::new();
    for &(_, run) in suspects.iter().take(TRIAGED_RUNS) {
        let triage = remote.triage_run(run.clone(), opts).await?;
        if triage.failed_job_count == 0 {
            if without_failure.is_none() {
                without_failure = Some(triage);
            } else {
                skipped_warnings.extend(triage.warnings);
            }
            continue;
        }
        let others: Vec<String> = suspects
            .iter()
            .filter(|(rank, other)| *rank == 0 && other.id != run.id)
            .map(|(_, other)| format!("{} ({})", other.name, other.id))
            .collect();
        let mut warnings = Vec::new();
        if let Some(prev) = without_failure {
            warnings.extend(prev.warnings);
        }
        warnings.extend(skipped_warnings);
        if !others.is_empty() {
            let others = others.join(", ");
            warnings.push(format!(
                "the CI triage is of one run; others of the commit failed as well: {others}"
            ));
        }
        return Ok((Some(triage), warnings));
    }
    let failing: Vec<&str> = red
        .checks
        .iter()
        .filter(|check| {
            matches!(
                check.state,
                CommitStatusState::Failure | CommitStatusState::Error
            )
        })
        .map(|check| check.context.as_str())
        .collect();
    let mut warning = format!("no CI run of commit {short} with a failed job found");
    if !failing.is_empty() {
        warning.push_str(&format!("; the failing checks are: {}", failing.join(", ")));
    }
    skipped_warnings.push(warning);
    Ok((without_failure, skipped_warnings))
}

#[cfg(feature = "local")]
impl Workspace {
    /// Gather [`PrContext`] for the current branch's open PR, or `Ok(None)` if no open PR exists.
    pub async fn current_pr_context(&self, opts: &PrContextOpts) -> Result<Option<PrContext>> {
        let Some(pr) = self.current_pr().await? else {
            return Ok(None);
        };
        self.remote().pr_context(pr.number, opts).await.map(Some)
    }

    /// Triage the latest CI workflow run on the current local branch (or explicit `opts.run_id`).
    pub async fn ci_triage(&self, opts: &CiTriageOpts) -> Result<CiTriage> {
        let mut resolved = opts.clone();
        if resolved.run_id.is_none() && resolved.branch.is_none() {
            resolved.branch = self.current_branch()?;
        }
        self.remote().ci_triage(&resolved).await
    }

    /// Single-call orientation snapshot joining local `gix` status, current branch's open PR,
    /// combined CI status, unresolved review threads, and (when CI is failing) compact CI triage.
    pub async fn brief(&self, opts: &WorkspaceBriefOpts) -> Result<WorkspaceBrief> {
        let status = self.status()?;
        let status_ref = status
            .head_sha
            .clone()
            .or_else(|| status.branch.clone())
            .unwrap_or_default();

        let pr_fut = self.current_pr();
        let cs_fut = async {
            if status_ref.is_empty() {
                Ok(None)
            } else {
                self.remote().get_commit_status(&status_ref).await.map(Some)
            }
        };

        let (pr_res, cs_res) = tokio::join!(pr_fut, cs_fut);

        let mut warnings = Vec::new();
        let pr = match pr_res {
            Ok(p) => p,
            Err(e) => {
                warnings.push(format!("current PR lookup unavailable: {e}"));
                None
            }
        };
        let commit_status = match cs_res {
            Ok(cs) => cs,
            Err(e) => {
                warnings.push(format!("commit status unavailable: {e}"));
                None
            }
        };

        let ci_failing = commit_status.as_ref().is_some_and(|cs| {
            matches!(
                cs.state,
                CommitStatusState::Failure | CommitStatusState::Error
            )
        });
        let triage_branch = pr
            .as_ref()
            .map(|p| p.source_branch.clone())
            .or_else(|| status.branch.clone());

        let threads_fut = async {
            let Some(ref p) = pr else {
                return Ok(Vec::new());
            };
            self.remote().list_pr_review_threads(p.number).await
        };

        let triage_fut = async {
            if !(opts.include_ci_triage && ci_failing && self.remote().capabilities().workflows) {
                return Ok((None, Vec::new()));
            }
            let triage = CiTriageOpts {
                branch: triage_branch.clone(),
                max_failed_jobs: opts.max_failed_jobs,
                max_log_bytes_per_job: opts.max_log_bytes_per_job,
                max_log_lines_per_job: opts.max_log_lines_per_job,
                ..Default::default()
            };
            match commit_status {
                Some(ref red) => triage_commit(self.remote(), red, &status_ref, &triage).await,
                None => Ok((None, Vec::new())),
            }
        };

        let (threads_res, triage_res) = tokio::join!(threads_fut, triage_fut);

        let mut unresolved_review_threads = match threads_res {
            Ok(t) => t,
            Err(e) => {
                warnings.push(format!("PR review threads unavailable: {e}"));
                Vec::new()
            }
        };
        unresolved_review_threads.retain(|t| !t.is_resolved);

        let ci_triage = match triage_res {
            Ok((triage, notes)) => {
                warnings.extend(notes);
                triage
            }
            Err(Error::NotSupported { .. }) => None,
            Err(e) => {
                warnings.push(format!("CI triage unavailable: {e}"));
                None
            }
        };

        Ok(WorkspaceBrief {
            status,
            pr,
            commit_status,
            unresolved_review_threads,
            ci_triage,
            warnings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_ansi_and_tail_log_keep_bottom_lines_safely() {
        let raw = "\x1b[32mPASS\x1b[0m line 1\r\nline 2\r\n\x1b]0;title\x07line 3\r\n\x1b[31;1mFAIL: café assertion\x1b[0m\r\n";
        let cleaned = strip_ansi_codes(raw);
        assert_eq!(
            cleaned,
            "PASS line 1\nline 2\nline 3\nFAIL: café assertion\n"
        );

        let (tail, trunc, total) = tail_log(raw, 2, 1024, true);
        assert!(trunc);
        assert_eq!(total, raw.len());
        assert_eq!(tail, "line 3\nFAIL: café assertion\n");

        // Tight byte budget forces snapping safely on UTF-8 boundary.
        let (tight, trunc2, _) = tail_log(raw, 10, 22, true);
        assert!(trunc2);
        assert!(tight.contains("assertion"));
        assert!(tight.len() <= 22);
    }

    #[test]
    fn truncate_utf8_prefix_snaps_to_newline_and_char_boundary() {
        let diff = "--- a/f\n+++ b/f\n+héllo\n+world\n";
        let (out, trunc, total) = truncate_utf8_prefix(diff, 20);
        assert!(trunc);
        assert_eq!(total, diff.len());
        assert_eq!(out, "--- a/f\n+++ b/f\n");
    }

    #[cfg(feature = "github")]
    #[tokio::test]
    async fn pr_context_and_ci_triage_fan_out_and_degrade_gracefully() {
        use crate::{ClientOptions, open};
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/pulls/7"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "number": 7,
                "title": "Fix bug",
                "body": "Body",
                "state": "open",
                "draft": false,
                "head": { "ref": "feat/fix" },
                "base": { "ref": "main" },
                "user": { "login": "phil65" },
                "html_url": "https://github.com/phil65/githarbor/pull/7"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/commits/feat%2Ffix/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "sha": "abc123",
                "state": "failure",
                "statuses": [{ "context": "ci/test", "state": "failure", "description": "1 failed" }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/repos/phil65/githarbor/commits/feat%2Ffix/check-runs",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "total_count": 0,
                "check_runs": []
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/pulls/7/files"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "filename": "src/lib.rs",
                    "status": "modified",
                    "additions": 3,
                    "deletions": 1
                }])),
            )
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {
                    "repository": {
                        "pullRequest": {
                            "reviewThreads": {
                                "nodes": [
                                    {
                                        "id": "PRRT_open",
                                        "isResolved": false,
                                        "isOutdated": false,
                                        "path": "src/lib.rs",
                                        "line": 42,
                                        "comments": { "nodes": [{
                                            "databaseId": 100,
                                            "body": "Please handle None",
                                            "author": { "login": "reviewer" },
                                            "createdAt": "2026-01-01T00:00:00Z",
                                            "url": "https://github.com/phil65/githarbor/pull/7#discussion_r100"
                                        }]}
                                    },
                                    {
                                        "id": "PRRT_done",
                                        "isResolved": true,
                                        "isOutdated": false,
                                        "path": "src/lib.rs",
                                        "line": 10,
                                        "comments": { "nodes": [] }
                                    }
                                ]
                            }
                        }
                    }
                }
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/pulls/7"))
            .and(header("accept", "application/vnd.github.v3.diff"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(
                    "--- a/src/lib.rs\n+++ b/src/lib.rs\n+line1\n+line2\n+line3\n",
                ),
            )
            .with_priority(1)
            .mount(&server)
            .await;

        // Workflow run + 3 jobs (1 passed, 2 failed; second failed job's logs expired with 410)
        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/runs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "workflow_runs": [{
                    "id": 900,
                    "workflow_id": 10,
                    "name": "CI",
                    "status": "completed",
                    "conclusion": "failure",
                    "head_branch": "feat/fix",
                    "head_sha": "abc123"
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/runs/900/jobs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jobs": [
                    { "id": 1, "run_id": 900, "name": "fmt", "status": "completed", "conclusion": "success", "steps": [] },
                    {
                        "id": 2, "run_id": 900, "name": "test-linux", "status": "completed", "conclusion": "failure",
                        "steps": [
                            { "name": "Checkout", "status": "completed", "conclusion": "success", "number": 1 },
                            { "name": "cargo test", "status": "completed", "conclusion": "failure", "number": 2 }
                        ]
                    },
                    {
                        "id": 3, "run_id": 900, "name": "test-macos", "status": "completed", "conclusion": "failure",
                        "steps": [{ "name": "cargo test", "status": "completed", "conclusion": "failure", "number": 1 }]
                    }
                ]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/jobs/2/logs"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                "line1\nline2\nline3\n\x1b[31merror[E0308]: mismatched types\x1b[0m\n",
            ))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/jobs/3/logs"))
            .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
                "message": "Not Found"
            })))
            .mount(&server)
            .await;

        let repo = open(
            "https://github.com/phil65/githarbor",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("ghp_test")
                .with_cli_credentials(false),
        )
        .unwrap();

        let ctx = repo
            .pr_context(
                7,
                &PrContextOpts {
                    include_diff: true,
                    max_diff_bytes: 40,
                    unresolved_threads_only: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(ctx.pr.number, 7);
        assert_eq!(
            ctx.status.as_ref().unwrap().state,
            CommitStatusState::Failure
        );
        assert_eq!(ctx.files.len(), 1);
        assert_eq!(ctx.review_threads.len(), 1);
        assert_eq!(ctx.review_threads[0].id, "PRRT_open");
        assert!(ctx.diff_truncated);
        assert!(ctx.diff.as_deref().unwrap().starts_with("--- a/src/lib.rs"));
        assert!(ctx.warnings.is_empty());

        let triage = repo
            .ci_triage(&CiTriageOpts {
                branch: Some("feat/fix".into()),
                max_failed_jobs: 5,
                max_log_lines_per_job: Some(2),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(triage.total_jobs, 3);
        assert_eq!(triage.failed_job_count, 2);
        assert_eq!(triage.skipped_failed_jobs, 0);
        assert_eq!(triage.failed_jobs.len(), 2);
        assert_eq!(triage.failed_jobs[0].job.name, "test-linux");
        assert_eq!(triage.failed_jobs[0].failed_steps, vec!["cargo test"]);
        assert_eq!(
            triage.failed_jobs[0].log_excerpt.as_deref(),
            Some("line3\nerror[E0308]: mismatched types")
        );
        assert!(triage.failed_jobs[0].log_truncated);
        // Second failing job had 404 logs -> degraded cleanly into warnings
        assert!(triage.failed_jobs[1].log_excerpt.is_none());
        assert!(
            triage
                .warnings
                .iter()
                .any(|w| w.contains("logs unavailable for job"))
        );
    }

    /// Open a mocked pull request 7 with the given `head` and return its context.
    #[cfg(feature = "github")]
    async fn context_of_pr_with_head(head: serde_json::Value) -> PrContext {
        use crate::{ClientOptions, open};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r/pulls/7"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "number": 7,
                "title": "From a fork",
                "state": "open",
                "head": head,
                "base": { "ref": "main", "repo": { "full_name": "o/r" } }
            })))
            .mount(&server)
            .await;
        // `main` of the base repository is green, the pull request's own head is not.
        for (git_ref, conclusion) in [("main", "success"), ("forksha", "failure")] {
            Mock::given(method("GET"))
                .and(path(format!("/repos/o/r/commits/{git_ref}/status")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "sha": git_ref, "state": "pending", "statuses": []
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/repos/o/r/commits/{git_ref}/check-runs")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "check_runs": [
                        { "name": "ci", "status": "completed", "conclusion": conclusion }
                    ]
                })))
                .mount(&server)
                .await;
        }
        let repo = open(
            "https://github.com/o/r",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("t"),
        )
        .unwrap();
        repo.pr_context(
            7,
            &PrContextOpts {
                include_diff: false,
                ..Default::default()
            },
        )
        .await
        .unwrap()
    }

    #[cfg(feature = "github")]
    #[tokio::test]
    async fn pr_context_reads_the_checks_of_a_forks_head_commit() {
        let fork = serde_json::json!({ "full_name": "someone/r" });
        let ctx = context_of_pr_with_head(
            serde_json::json!({ "ref": "main", "sha": "forksha", "repo": fork }),
        )
        .await;
        let status = ctx.status.unwrap();
        assert_eq!(status.sha, "forksha");
        assert_eq!(status.state, CommitStatusState::Failure);

        // Without a head commit, the base repository's `main` must not stand in for the fork's.
        let ctx = context_of_pr_with_head(serde_json::json!({ "ref": "main", "repo": fork })).await;
        assert!(ctx.status.is_none());
        assert!(
            ctx.warnings
                .iter()
                .any(|w| w.contains("reports no head commit"))
        );
    }

    #[cfg(all(feature = "github", feature = "local"))]
    #[tokio::test]
    async fn workspace_brief_joins_local_status_pr_threads_and_ci_triage() {
        use std::process::Command;

        use crate::{ClientOptions, open_workspace};
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let tmp = tempfile::tempdir().unwrap();
        let run_git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(tmp.path())
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["init", "-b", "feat/triage"]);
        run_git(&[
            "remote",
            "add",
            "origin",
            "https://github.com/phil65/githarbor.git",
        ]);
        std::fs::write(tmp.path().join("README.md"), "hi\n").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-m", "init"]);

        let head_sha = String::from_utf8(
            Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(tmp.path())
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();

        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/pulls"))
            .and(query_param("head", "phil65:feat/triage"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "number": 12,
                    "title": "Add triage",
                    "body": "",
                    "state": "open",
                    "draft": false,
                    "head": { "ref": "feat/triage" },
                    "base": { "ref": "main" }
                }])),
            )
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path(format!(
                "/repos/phil65/githarbor/commits/{head_sha}/status"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "sha": head_sha,
                "state": "failure",
                "statuses": [{ "context": "ci", "state": "failure" }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path(format!(
                "/repos/phil65/githarbor/commits/{head_sha}/check-runs"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "total_count": 0,
                "check_runs": []
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": { "repository": { "pullRequest": { "reviewThreads": { "nodes": [{
                    "id": "PRRT_99",
                    "isResolved": false,
                    "isOutdated": false,
                    "path": "README.md",
                    "line": 1,
                    "comments": { "nodes": [] }
                }]}}}}
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/runs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "workflow_runs": [{
                    "id": 404,
                    "workflow_id": 1,
                    "name": "CI",
                    "status": "completed",
                    "conclusion": "failure",
                    "head_branch": "feat/triage"
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/runs/404/jobs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jobs": [{
                    "id": 55,
                    "run_id": 404,
                    "name": "lint",
                    "status": "completed",
                    "conclusion": "failure",
                    "steps": [{ "name": "clippy", "status": "completed", "conclusion": "failure", "number": 1 }]
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/jobs/55/logs"))
            .respond_with(ResponseTemplate::new(200).set_body_string("warning: unused variable\n"))
            .mount(&server)
            .await;

        let ws = open_workspace(
            tmp.path(),
            None,
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("ghp_test")
                .with_cli_credentials(false),
        )
        .unwrap();

        let brief = ws.brief(&WorkspaceBriefOpts::default()).await.unwrap();
        assert_eq!(brief.status.branch.as_deref(), Some("feat/triage"));
        assert_eq!(brief.pr.as_ref().unwrap().number, 12);
        assert_eq!(
            brief.commit_status.as_ref().unwrap().state,
            CommitStatusState::Failure
        );
        assert_eq!(brief.unresolved_review_threads.len(), 1);
        let triage = brief.ci_triage.as_ref().unwrap();
        assert_eq!(triage.failed_jobs.len(), 1);
        assert_eq!(triage.failed_jobs[0].failed_steps, vec!["clippy"]);
        assert_eq!(
            triage.failed_jobs[0].log_excerpt.as_deref(),
            Some("warning: unused variable")
        );
    }

    /// Triage commit `c1` with these runs (id, commit, conclusion; none for one that goes on), of
    /// which those in `broken` have a failed job. Returns the triaged run and the warnings.
    #[cfg(all(feature = "github", feature = "local"))]
    async fn triaged(
        runs: &[(u64, &str, Option<&str>)],
        broken: &[u64],
    ) -> (Option<String>, Vec<String>) {
        use crate::{ClientOptions, StatusCheck};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let listed: Vec<_> = runs
            .iter()
            .map(|(id, sha, conclusion)| {
                serde_json::json!({
                    "id": id, "workflow_id": id, "name": format!("wf{id}"), "head_sha": sha,
                    "status": if conclusion.is_some() { "completed" } else { "in_progress" },
                    "conclusion": conclusion, "head_branch": "dev"
                })
            })
            .collect();
        Mock::given(method("GET"))
            .and(path("/repos/o/r/actions/runs"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "workflow_runs": listed })),
            )
            .mount(&server)
            .await;
        for (id, ..) in runs {
            let conclusion = if broken.contains(id) {
                "failure"
            } else {
                "success"
            };
            let jobs = serde_json::json!({ "jobs": [{
                "id": id, "run_id": id, "name": "job", "status": "completed",
                "conclusion": conclusion
            }] });
            Mock::given(method("GET"))
                .and(path(format!("/repos/o/r/actions/runs/{id}/jobs")))
                .respond_with(ResponseTemplate::new(200).set_body_json(jobs))
                .mount(&server)
                .await;
        }
        let opts = ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t");
        let repo = crate::open_url("https://github.com/o/r", opts).unwrap();
        let red = CommitStatus {
            sha: "c1".into(),
            state: CommitStatusState::Failure,
            checks: vec![StatusCheck {
                context: "external/ci".into(),
                state: CommitStatusState::Failure,
                description: None,
                target_url: None,
                created_at: None,
                updated_at: None,
            }],
        };
        let opts = CiTriageOpts {
            branch: Some("dev".into()),
            ..Default::default()
        };
        let (triage, warnings) = triage_commit(&repo, &red, "c1", &opts).await.unwrap();
        (triage.and_then(|t| t.run).map(|run| run.id), warnings)
    }

    #[cfg(all(feature = "github", feature = "local"))]
    #[tokio::test]
    async fn the_failed_run_of_the_commit_is_triaged() {
        let (ok, failed) = (Some("success"), Some("failure"));
        // Not the newest run, and not one of another commit.
        let runs = [
            (4, "c2", failed),
            (3, "c1", ok),
            (2, "c1", failed),
            (1, "c0", failed),
        ];
        let (run, warnings) = triaged(&runs, &[4, 2, 1]).await;
        assert_eq!((run.as_deref(), warnings.len()), (Some("2"), 0));

        // One that goes on with a failed job, after a cancelled one without.
        let runs = [(3, "c1", None), (2, "c1", Some("cancelled")), (1, "c1", ok)];
        let (run, warnings) = triaged(&runs, &[3]).await;
        assert_eq!((run.as_deref(), warnings.len()), (Some("3"), 0));

        let (run, warnings) = triaged(&[(2, "c1", failed), (1, "c1", failed)], &[1, 2]).await;
        assert_eq!(run.as_deref(), Some("2"));
        assert!(warnings[0].contains("wf1 (1)"), "{warnings:?}");
    }

    #[cfg(all(feature = "github", feature = "local"))]
    #[tokio::test]
    async fn a_triage_that_does_not_explain_the_status_says_so() {
        let (run, warnings) = triaged(&[(1, "c1", Some("success"))], &[]).await;
        assert_eq!(run, None);
        assert!(
            warnings[0].contains("checks are: external/ci"),
            "{warnings:?}"
        );

        let (run, warnings) = triaged(&[(1, "merge", Some("failure"))], &[1]).await;
        assert_eq!(run.as_deref(), Some("1"));
        assert!(
            warnings[0].contains("no CI run of commit c1 found"),
            "{warnings:?}"
        );

        assert_eq!(triaged(&[], &[]).await.0, None);
    }

    #[test]
    fn strip_ansi_codes_handles_esc_before_multibyte_utf8() {
        assert_eq!(strip_ansi_codes("\x1bé"), "é");
        assert_eq!(strip_ansi_codes("\x1b(é"), "é");
        assert_eq!(strip_ansi_codes("ok\x1b[31mred\x1b[0m café"), "okred café");
    }

    #[test]
    fn ci_triage_opts_mode_defaults_and_overrides() {
        let err_default = CiTriageOpts::default();
        assert_eq!(err_default.log_mode, CiLogMode::Error);
        assert_eq!(err_default.effective_max_log_lines(), 50);
        assert_eq!(err_default.effective_max_log_bytes(), 8 * 1024);

        let tail_default = CiTriageOpts {
            log_mode: CiLogMode::Tail,
            ..Default::default()
        };
        assert_eq!(tail_default.effective_max_log_lines(), 200);
        assert_eq!(tail_default.effective_max_log_bytes(), 16 * 1024);

        let custom = CiTriageOpts {
            log_mode: CiLogMode::Error,
            max_log_lines_per_job: Some(12),
            max_log_bytes_per_job: Some(512),
            ..Default::default()
        };
        assert_eq!(custom.effective_max_log_lines(), 12);
        assert_eq!(custom.effective_max_log_bytes(), 512);
    }

    #[cfg(feature = "github")]
    #[tokio::test]
    async fn github_dispatch_returns_run_details_and_triage_extracts_evidence() {
        use crate::{ClientOptions, DispatchWorkflow, open};
        use wiremock::matchers::{body_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/actions/workflows/ci.yml/dispatches"))
            .and(body_json(serde_json::json!({
                "ref": "main",
                "return_run_details": true
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "workflow_run_id": 98765,
                "run_url": "https://api.github.com/repos/o/r/actions/runs/98765",
                "html_url": "https://github.com/o/r/actions/runs/98765"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/actions/runs/98765"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": 98765,
                "workflow_id": 1,
                "name": "CI",
                "status": "completed",
                "conclusion": "failure",
                "head_branch": "main"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/actions/runs/98765/jobs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jobs": [{
                    "id": 501,
                    "run_id": 98765,
                    "name": "test",
                    "status": "completed",
                    "conclusion": "failure",
                    "runner_name": "GitHub Actions 1",
                    "started_at": "2027-01-01T10:00:00Z",
                    "completed_at": "2027-01-01T10:00:10Z",
                    "steps": [
                        {
                            "name": "Set up job",
                            "status": "completed",
                            "conclusion": "success",
                            "number": 1,
                            "started_at": "2027-01-01T10:00:00Z",
                            "completed_at": "2027-01-01T10:00:01Z"
                        },
                        {
                            "name": "Run tests",
                            "status": "completed",
                            "conclusion": "failure",
                            "number": 2,
                            "started_at": "2027-01-01T10:00:01Z",
                            "completed_at": "2027-01-01T10:00:08Z"
                        }
                    ]
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/check-runs/501/annotations"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "path": ".github",
                    "start_line": 1,
                    "end_line": 1,
                    "annotation_level": "warning",
                    "title": "",
                    "message": "The ubuntu-latest label will migrate to Ubuntu 24.04"
                },
                {
                    "path": ".github",
                    "start_line": 2,
                    "end_line": 2,
                    "annotation_level": "failure",
                    "title": "",
                    "message": "Process completed with exit code 1."
                },
                {
                    "path": "src/lib.rs",
                    "start_line": 42,
                    "end_line": 42,
                    "annotation_level": "failure",
                    "title": "clippy",
                    "message": "unused variable `x`"
                }
            ])))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/actions/jobs/501/logs"))
            .respond_with(ResponseTemplate::new(200).set_body_string(concat!(
                "2027-01-01T10:00:05.000Z test math::adds ... FAILED\n",
                "2027-01-01T10:00:07.500Z ##[error]Process completed with exit code 1.\n",
                "2027-01-01T10:00:08.000Z Post job cleanup.\n",
                "2027-01-01T10:00:09.000Z cleanup done\n"
            )))
            .mount(&server)
            .await;

        let repo = open(
            "https://github.com/o/r",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("t"),
        )
        .unwrap();

        let dispatched = repo
            .dispatch_workflow(&DispatchWorkflow {
                workflow_id: "ci.yml".into(),
                git_ref: "main".into(),
                inputs: Default::default(),
            })
            .await
            .unwrap();
        assert_eq!(dispatched.run_id.as_deref(), Some("98765"));
        assert_eq!(
            dispatched.url.as_deref(),
            Some("https://github.com/o/r/actions/runs/98765")
        );

        let triage = repo
            .ci_triage(&CiTriageOpts {
                run_id: dispatched.run_id,
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(triage.warnings.is_empty());
        let fj = &triage.failed_jobs[0];
        assert!(!fj.runner_failed);
        assert_eq!(fj.annotations.len(), 1);
        assert_eq!(fj.annotations[0].message, "unused variable `x`");
        assert_eq!(fj.failed_tests, vec!["math::adds"]);
        assert_eq!(fj.skipped_failed_tests, 0);
        assert_eq!(
            fj.log_excerpt.as_deref(),
            Some("test math::adds ... FAILED\n##[error]Process completed with exit code 1.")
        );

        // Serialized JSON omits `false`, empty lists, and zero `skipped_failed_tests`.
        let json = serde_json::to_value(&triage).unwrap();
        assert!(json.get("warnings").is_none());
        assert!(json.get("skipped_failed_jobs").is_none());
        assert!(json["failed_jobs"][0].get("runner_failed").is_none());
        assert!(json["failed_jobs"][0].get("skipped_failed_tests").is_none());
    }

    #[cfg(feature = "gitlab")]
    #[tokio::test]
    async fn gitlab_triage_skips_unsupported_annotations_without_warning() {
        use crate::{ClientOptions, open};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/org%2Fapp/pipelines/77"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": 77,
                "status": "failed",
                "ref": "main"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/org%2Fapp/pipelines/77/jobs"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "id": 808,
                    "name": "cargo-test",
                    "status": "failed",
                    "runner": { "description": "shared-linux" },
                    "started_at": "2027-01-01T10:00:00Z"
                }])),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/org%2Fapp/jobs/808/trace"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                "test unit::bad ... FAILED\nERROR: Job failed: exit code 1\ncleaning up\n",
            ))
            .mount(&server)
            .await;

        let repo = open(
            "https://gitlab.com/org/app",
            ClientOptions::default()
                .with_base_url(format!("{}/api/v4", server.uri()))
                .with_token("gltok"),
        )
        .unwrap();

        let triage = repo
            .ci_triage(&CiTriageOpts {
                run_id: Some("77".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(triage.warnings.is_empty(), "{:?}", triage.warnings);
        let fj = &triage.failed_jobs[0];
        assert!(!fj.runner_failed);
        assert!(fj.annotations.is_empty());
        assert_eq!(fj.failed_tests, vec!["unit::bad"]);
        assert_eq!(
            fj.log_excerpt.as_deref(),
            Some("test unit::bad ... FAILED\nERROR: Job failed: exit code 1")
        );
    }

    #[cfg(all(feature = "github", feature = "local"))]
    #[tokio::test]
    async fn triage_commit_keeps_warnings_from_earlier_candidate_when_later_run_has_failed_jobs() {
        use crate::{ClientOptions, StatusCheck};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r/actions/runs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "workflow_runs": [
                    { "id": 10, "workflow_id": 1, "name": "wf10", "head_sha": "c1", "status": "completed", "conclusion": "failure", "head_branch": "dev" },
                    { "id": 11, "workflow_id": 2, "name": "wf11", "head_sha": "c1", "status": "completed", "conclusion": "failure", "head_branch": "dev" }
                ]
            })))
            .mount(&server)
            .await;
        // First candidate fails to list jobs -> returns 0 failed jobs + warning.
        Mock::given(method("GET"))
            .and(path("/repos/o/r/actions/runs/10/jobs"))
            .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
            .mount(&server)
            .await;
        // Second candidate succeeds with a failed job.
        Mock::given(method("GET"))
            .and(path("/repos/o/r/actions/runs/11/jobs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jobs": [{ "id": 110, "run_id": 11, "name": "test", "status": "completed", "conclusion": "failure" }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r/actions/jobs/110/logs"))
            .respond_with(ResponseTemplate::new(200).set_body_string("boom\n"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r/check-runs/110/annotations"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .mount(&server)
            .await;

        let repo = crate::open_url(
            "https://github.com/o/r",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("t")
                .with_max_retries(0),
        )
        .unwrap();
        let red = CommitStatus {
            sha: "c1".into(),
            state: CommitStatusState::Failure,
            checks: vec![StatusCheck {
                context: "ci".into(),
                state: CommitStatusState::Failure,
                description: None,
                target_url: None,
                created_at: None,
                updated_at: None,
            }],
        };
        let (triage, warnings) = triage_commit(
            &repo,
            &red,
            "c1",
            &CiTriageOpts {
                branch: Some("dev".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(triage.unwrap().run.unwrap().id, "11");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("workflow jobs unavailable for run '10'")),
            "{warnings:?}"
        );
    }
}
