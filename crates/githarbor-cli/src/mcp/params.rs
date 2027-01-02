use std::collections::BTreeMap;

use githarbor::{DiffSide, ReviewLineComment};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RepoParam {
    /// Repository URL (HTTPS/SSH) or local checkout path (defaults to bound repo or ".").
    pub repo: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListCommitsParam {
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub author: Option<String>,
    pub path: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CompareParam {
    pub repo: Option<String>,
    pub base: String,
    pub head: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListIssuesParam {
    pub repo: Option<String>,
    /// Filter by state: "open", "closed", or "all".
    pub state: Option<String>,
    pub labels: Option<Vec<String>>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NumberParam {
    pub repo: Option<String>,
    pub number: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateIssueParam {
    pub repo: Option<String>,
    pub title: String,
    pub body: String,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListPrsParam {
    pub repo: Option<String>,
    /// Filter by state: "open", "closed", or "all".
    pub state: Option<String>,
    /// Optional head/source branch name filter.
    pub head_branch: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PrDiffParam {
    pub repo: Option<String>,
    pub number: u64,
    /// Maximum UTF-8 bytes to return before truncating (defaults to 262144).
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreatePrParam {
    pub repo: Option<String>,
    pub title: String,
    pub body: String,
    pub head_branch: String,
    pub base_branch: String,
    pub draft: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CommentParam {
    pub repo: Option<String>,
    pub number: u64,
    pub body: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListReleasesParam {
    pub repo: Option<String>,
    pub include_drafts: Option<bool>,
    pub include_prereleases: Option<bool>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetFileParam {
    pub repo: Option<String>,
    pub path: String,
    pub git_ref: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListTreeParam {
    pub repo: Option<String>,
    pub path: Option<String>,
    pub git_ref: Option<String>,
    pub recursive: Option<bool>,
    /// Maximum number of entries to return (defaults to 500).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct StatusParam {
    pub repo: Option<String>,
    pub git_ref: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateIssueParam {
    pub repo: Option<String>,
    pub number: u64,
    pub title: Option<String>,
    pub body: Option<String>,
    /// "open" or "closed"
    pub state: Option<String>,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SubmitReviewParam {
    pub repo: Option<String>,
    pub number: u64,
    /// "approve", "request_changes", or "comment"
    pub event: String,
    pub body: String,
    /// Line comments posted with the review (at most 50).
    pub comments: Option<Vec<ReviewLineComment>>,
    /// Head SHA you reviewed (default: the one last shown here); refused if the PR moved on.
    pub expected_head_sha: Option<String>,
    /// false: skip the head check; true: also check a plain comment.
    pub check_head: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MergePrParam {
    pub repo: Option<String>,
    pub number: u64,
    /// "merge", "squash", or "rebase"
    pub method: Option<String>,
    pub commit_title: Option<String>,
    pub commit_message: Option<String>,
    pub delete_branch: Option<bool>,
    /// Head SHA you reviewed (default: the one last shown here); refused if the PR moved on.
    pub expected_head_sha: Option<String>,
    /// false: skip the head check.
    pub check_head: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateReleaseParam {
    pub repo: Option<String>,
    pub tag_name: String,
    pub name: Option<String>,
    pub body: Option<String>,
    pub target_commitish: Option<String>,
    pub draft: Option<bool>,
    pub prerelease: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UploadReleaseAssetParam {
    pub repo: Option<String>,
    pub tag_name: String,
    /// Local path to the file to upload as a release asset.
    pub file_path: String,
    /// Optional asset name override (defaults to the file's basename).
    pub name: Option<String>,
    /// Optional human-readable label (GitHub).
    pub label: Option<String>,
    /// Optional MIME content type (guessed from filename if omitted).
    pub content_type: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchIssuesParam {
    pub repo: Option<String>,
    pub query: String,
    /// Optional state filter: "open", "closed", or "all" (defaults to all).
    pub state: Option<String>,
    pub labels: Option<Vec<String>>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchCodeParam {
    pub repo: Option<String>,
    pub query: String,
    pub git_ref: Option<String>,
    pub path: Option<String>,
    pub extension: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListWorkflowRunsParam {
    pub repo: Option<String>,
    pub workflow_id: Option<String>,
    pub branch: Option<String>,
    pub status: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RunIdParam {
    pub repo: Option<String>,
    pub run_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RerunWorkflowParam {
    pub repo: Option<String>,
    pub run_id: String,
    pub failed_only: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct JobIdParam {
    pub repo: Option<String>,
    pub job_id: String,
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct JobAnnotationsParam {
    pub repo: Option<String>,
    pub job_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DispatchWorkflowParam {
    pub repo: Option<String>,
    pub workflow_id: String,
    pub git_ref: String,
    pub inputs: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateLabelParam {
    pub repo: Option<String>,
    pub name: String,
    pub color: String,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteLabelParam {
    pub repo: Option<String>,
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListMilestonesParam {
    pub repo: Option<String>,
    pub state: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateMilestoneParam {
    pub repo: Option<String>,
    pub title: String,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RawRequestParam {
    pub repo: Option<String>,
    /// HTTP method (GET, POST, PUT, PATCH, DELETE).
    pub method: String,
    /// Relative REST API path (e.g. "/repos/owner/repo/topics").
    pub path: String,
    /// Optional JSON body.
    pub body: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WorkspaceParam {
    /// Local checkout path (defaults to ".").
    pub path: Option<String>,
    /// Optional remote name (defaults to "origin").
    pub remote: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WorkspaceDiffParam {
    pub path: Option<String>,
    /// Optional base ref (e.g. "main"); omit to diff HEAD vs working tree.
    pub base_ref: Option<String>,
    pub include_untracked: Option<bool>,
    pub remote: Option<String>,
    /// Maximum UTF-8 bytes to return before truncating (defaults to 262144).
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PrFromLocalDiffParam {
    pub title: String,
    pub body: Option<String>,
    pub path: Option<String>,
    pub base_branch: Option<String>,
    pub head_branch: Option<String>,
    pub draft: Option<bool>,
    pub include_untracked: Option<bool>,
    pub remote: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddReactionParam {
    pub repo: Option<String>,
    /// Issue or pull/merge request number.
    pub number: u64,
    /// Reaction shortcode (`+1`, `-1`, `laugh`, `confused`, `heart`, `hooray`, `rocket`, `eyes`, ...).
    pub content: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RemoveReactionParam {
    pub repo: Option<String>,
    /// Issue or pull/merge request number.
    pub number: u64,
    /// Reaction shortcode (e.g. `+1`) or numeric reaction/award ID.
    pub reaction: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateCommentParam {
    pub repo: Option<String>,
    /// Issue or pull/merge request number.
    pub number: u64,
    /// Comment / note identifier.
    pub comment_id: String,
    /// Replacement comment body.
    pub body: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteCommentParam {
    pub repo: Option<String>,
    /// Issue or pull/merge request number.
    pub number: u64,
    /// Comment / note identifier.
    pub comment_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListCommentReactionsParam {
    pub repo: Option<String>,
    /// Issue or pull/merge request number.
    pub number: u64,
    /// Comment / note identifier.
    pub comment_id: String,
    /// Set true when targeting a pull/merge request comment (required on GitLab).
    pub is_pr: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddCommentReactionParam {
    pub repo: Option<String>,
    /// Issue or pull/merge request number.
    pub number: u64,
    /// Comment / note identifier.
    pub comment_id: String,
    /// Reaction shortcode (`+1`, `-1`, `laugh`, `confused`, `heart`, `hooray`, `rocket`, `eyes`, ...).
    pub content: String,
    /// Set true when targeting a pull/merge request comment (required on GitLab).
    pub is_pr: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RemoveCommentReactionParam {
    pub repo: Option<String>,
    /// Issue or pull/merge request number.
    pub number: u64,
    /// Comment / note identifier.
    pub comment_id: String,
    /// Reaction shortcode or numeric reaction/award ID.
    pub reaction: String,
    /// Set true when targeting a pull/merge request comment (required on GitLab).
    pub is_pr: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReplyReviewThreadParam {
    pub repo: Option<String>,
    /// Pull / merge request number.
    pub number: u64,
    /// Review thread / discussion ID (from `list_pr_review_threads`).
    pub thread_id: String,
    /// Reply body text.
    pub body: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResolveReviewThreadParam {
    pub repo: Option<String>,
    /// Pull / merge request number.
    pub number: u64,
    /// Review thread / discussion ID (from `list_pr_review_threads`).
    pub thread_id: String,
    /// `true` to resolve (default), `false` to unresolve / reopen.
    pub resolved: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DownloadArtifactParam {
    pub repo: Option<String>,
    /// Artifact identifier (GitHub artifact ID or GitLab job ID).
    pub artifact_id: String,
    /// Local file path where the downloaded archive will be saved.
    pub destination: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetPrContextParam {
    pub repo: Option<String>,
    /// Pull / merge request number.
    pub number: u64,
    /// Include unified diff (default: true).
    pub include_diff: Option<bool>,
    /// Maximum UTF-8 bytes of unified diff to return (default: 65536).
    pub max_diff_bytes: Option<usize>,
    /// Return only unresolved review threads (default: true).
    pub unresolved_threads_only: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TriageCiParam {
    pub repo: Option<String>,
    /// Workflow / pipeline run ID; omit to triage the latest run.
    pub run_id: Option<String>,
    /// Optional branch filter when `run_id` is omitted.
    pub branch: Option<String>,
    /// Log mode: `error` (default: 50 lines / 8 KiB around the failure) or `tail` (200 lines / 16 KiB).
    pub log_mode: Option<githarbor::CiLogMode>,
    /// Maximum failing jobs whose logs are fetched (default: 5).
    pub max_failed_jobs: Option<usize>,
    /// Override byte limit per failing job log (default: 8192 in error mode, 16384 in tail mode).
    pub max_log_bytes_per_job: Option<usize>,
    /// Override line limit per failing job log (default: 50 in error mode, 200 in tail mode).
    pub max_log_lines_per_job: Option<usize>,
    /// Strip ANSI escape codes from log excerpts (default: true).
    pub strip_ansi: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WorkspaceBriefParam {
    /// Local checkout path (defaults to ".").
    pub path: Option<String>,
    /// Optional Git remote name (defaults to "origin").
    pub remote: Option<String>,
    /// Automatically include failing CI job triage when CI is red (default: true).
    pub include_ci_triage: Option<bool>,
    /// Maximum failing jobs to fetch logs for (default: 3).
    pub max_failed_jobs: Option<usize>,
    /// Maximum trailing bytes kept per failing job log (default: 8192).
    pub max_log_bytes_per_job: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdatePrParam {
    pub repo: Option<String>,
    /// Pull / merge request number.
    pub number: u64,
    pub title: Option<String>,
    pub body: Option<String>,
    /// New state: `open` or `closed`.
    pub state: Option<String>,
    /// Retarget base branch.
    pub base_branch: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddPrReviewCommentParam {
    pub repo: Option<String>,
    /// Pull / merge request number.
    pub number: u64,
    /// Review comment body.
    pub body: String,
    /// Commit SHA on the PR head to anchor the review comment.
    pub commit_id: String,
    /// Relative file path in the diff.
    pub path: String,
    /// Line, or last line of a range.
    pub line: u64,
    /// First line of a range.
    pub start_line: Option<u64>,
    /// "new" (default), or "old" for removed lines, with line numbers of the old file.
    pub side: Option<DiffSide>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreatePrFromDiffParam {
    pub repo: Option<String>,
    pub title: String,
    pub body: Option<String>,
    pub base_branch: String,
    /// Unified diff text to apply on a newly created remote branch.
    pub diff: String,
    pub head_branch: Option<String>,
    pub draft: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateBranchParam {
    pub repo: Option<String>,
    /// Name of the new branch.
    pub name: String,
    /// Base commit SHA or branch name to branch from.
    pub base_commit: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetCommitParam {
    pub repo: Option<String>,
    /// Commit SHA or ref.
    pub sha: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchCommitsParam {
    pub repo: Option<String>,
    /// Search query matched against commit messages.
    pub query: String,
    pub branch: Option<String>,
    pub path: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PrFromCurrentBranchParam {
    /// Local checkout path (defaults to ".").
    pub path: Option<String>,
    /// Optional Git remote name (defaults to "origin").
    pub remote: Option<String>,
    pub title: String,
    pub body: Option<String>,
    pub base_branch: Option<String>,
    pub draft: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct OwnerParam {
    /// Owner/user/organization URL (e.g. `https://github.com/phil65`).
    pub owner_url: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListOwnerReposParam {
    /// Owner/user/organization URL (e.g. `https://github.com/phil65`).
    pub owner_url: String,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateRepoParam {
    /// Owner/user/organization URL (e.g. `https://github.com/phil65`).
    pub owner_url: String,
    pub name: String,
    pub description: Option<String>,
    pub private: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WatchWorkflowRunParam {
    pub repo: Option<String>,
    /// Workflow / pipeline run ID (omit to watch the latest run).
    pub run_id: Option<String>,
    /// Optional branch filter when `run_id` is omitted.
    pub branch: Option<String>,
    /// Poll interval in seconds (default: 5).
    pub interval_secs: Option<u64>,
    /// Maximum seconds to wait before timing out (default: 600).
    pub timeout_secs: Option<u64>,
    /// Automatically attach compact `CiTriage` if the run finishes in a failed state (default: true).
    pub include_triage: Option<bool>,
}
