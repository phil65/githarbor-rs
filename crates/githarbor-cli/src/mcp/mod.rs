mod params;
#[cfg(test)]
mod tests;

pub use params::*;

use std::collections::HashMap;
use std::sync::Arc;

use githarbor::{
    CiTriageOpts, ClientOptions, CreateIssue, CreateLabel, CreateMilestone, CreatePrFromLocalDiff,
    CreatePullRequest, CreateRelease, DispatchWorkflow, ForgeKind, GetLatestReleaseOpts,
    IssueState, IssueStateFilter, ListCommitsOpts, ListContributorsOpts, ListIssuesOpts,
    ListPullRequestsOpts, ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod, MergePullRequest,
    PrContextOpts, PullRequestStateFilter, Repository, ReviewEvent, SearchCodeOpts,
    SearchIssuesOpts, SubmitReview, UpdateIssue, Workspace, WorkspaceBriefOpts, open_auto,
    open_workspace_auto,
};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData as McpError, ServiceExt, tool, tool_router};
use serde::Serialize;
use tokio::sync::RwLock;

const MAX_CACHED_HANDLES: usize = 64;
const DEFAULT_MAX_DIFF_BYTES: usize = 256 * 1024;
const DEFAULT_MAX_TREE_ENTRIES: usize = 500;

type RepoCache = Arc<RwLock<HashMap<String, Repository>>>;
type WorkspaceCache = Arc<RwLock<HashMap<(String, Option<String>), Workspace>>>;

/// MCP server exposing GitHarbor repository operations over stdio.
///
/// Caches opened [`Repository`] and [`Workspace`] handles so repeated tool calls reuse the
/// underlying `reqwest` connection pool, in-memory ETag (`304 Not Modified`) cache, and
/// self-hosted forge detection results.
#[derive(Clone)]
pub struct GitHarborMcp {
    default_repo: Option<String>,
    base_opts: ClientOptions,
    repos: RepoCache,
    workspaces: WorkspaceCache,
}

impl GitHarborMcp {
    pub fn new(default_repo: Option<String>, base_opts: ClientOptions) -> Self {
        Self {
            default_repo,
            base_opts,
            repos: Arc::new(RwLock::new(HashMap::new())),
            workspaces: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    async fn resolve_repo(&self, repo_arg: Option<&str>) -> Result<Repository, McpError> {
        let target = repo_arg.or(self.default_repo.as_deref()).unwrap_or(".");
        if let Some(cached) = self.repos.read().await.get(target).cloned() {
            return Ok(cached);
        }
        let repo = open_auto(target, self.base_opts.clone())
            .await
            .map_err(|e| McpError::invalid_params(e.to_string(), None))?;
        let mut cache = self.repos.write().await;
        if cache.len() >= MAX_CACHED_HANDLES && !cache.contains_key(target) {
            cache.clear();
        }
        cache.insert(target.to_string(), repo.clone());
        Ok(repo)
    }

    async fn resolve_workspace(
        &self,
        path_arg: Option<&str>,
        remote: Option<&str>,
    ) -> Result<Workspace, McpError> {
        let path = path_arg.unwrap_or(".");
        let key = (path.to_string(), remote.map(str::to_string));
        if let Some(cached) = self.workspaces.read().await.get(&key).cloned() {
            return Ok(cached);
        }
        let ws = open_workspace_auto(path, remote, self.base_opts.clone())
            .await
            .map_err(|e| McpError::invalid_params(e.to_string(), None))?;
        let mut cache = self.workspaces.write().await;
        if cache.len() >= MAX_CACHED_HANDLES && !cache.contains_key(&key) {
            cache.clear();
        }
        cache.insert(key, ws.clone());
        Ok(ws)
    }
}

fn truncate_utf8_with_notice(text: String, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let total = text.len();
    let mut out = text[..end].to_string();
    out.push_str(&format!(
        "\n\n[truncated: showed {end} of {total} bytes; pass a larger max_bytes to view more]"
    ));
    out
}

fn to_json_text<T: Serialize>(value: &T) -> Result<String, McpError> {
    serde_json::to_string_pretty(value)
        .map_err(|e| McpError::internal_error(format!("serialization error: {e}"), None))
}

fn map_err(e: githarbor::Error) -> McpError {
    McpError::internal_error(e.to_string(), None)
}

#[tool_router(server_handler)]
impl GitHarborMcp {
    /// Get repository metadata (stars, default branch, description, topics, license, etc.).
    #[tool]
    pub async fn get_repo_info(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let info = repo.get_info().await.map_err(map_err)?;
        to_json_text(&info)
    }

    /// List all branches in a repository.
    #[tool]
    pub async fn list_branches(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let branches = repo.list_branches().await.map_err(map_err)?;
        to_json_text(&branches)
    }

    /// List all tags in a repository.
    #[tool]
    pub async fn list_tags(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let tags = repo.list_tags().await.map_err(map_err)?;
        to_json_text(&tags)
    }

    /// List commits in a repository with optional branch, author, path, and limit filters.
    #[tool]
    pub async fn list_commits(
        &self,
        Parameters(p): Parameters<ListCommitsParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let commits = repo
            .list_commits(&ListCommitsOpts {
                branch: p.branch,
                author: p.author,
                path: p.path,
                limit: p.limit.or(Some(30)),
                ..Default::default()
            })
            .await
            .map_err(map_err)?;
        to_json_text(&commits)
    }

    /// Compare two branches or commits and return commits + changed files.
    #[tool]
    pub async fn compare_branches(
        &self,
        Parameters(p): Parameters<CompareParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let cmp = repo
            .compare_branches(&p.base, &p.head)
            .await
            .map_err(map_err)?;
        to_json_text(&cmp)
    }

    /// List repository issues.
    #[tool]
    pub async fn list_issues(
        &self,
        Parameters(p): Parameters<ListIssuesParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let state = match p.state.as_deref() {
            Some(s) => s
                .parse::<IssueStateFilter>()
                .map_err(|e| McpError::invalid_params(e.to_string(), None))?,
            None => IssueStateFilter::Open,
        };
        let issues = repo
            .list_issues(&ListIssuesOpts {
                state,
                labels: p.labels.unwrap_or_default(),
                limit: p.limit.or(Some(50)),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&issues)
    }

    /// Get a single issue by number.
    #[tool]
    pub async fn get_issue(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let issue = repo.get_issue(p.number).await.map_err(map_err)?;
        to_json_text(&issue)
    }

    /// Create a new issue.
    #[tool]
    pub async fn create_issue(
        &self,
        Parameters(p): Parameters<CreateIssueParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let issue = repo
            .create_issue(&CreateIssue {
                title: p.title,
                body: p.body,
                labels: p.labels.unwrap_or_default(),
                assignees: p.assignees.unwrap_or_default(),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&issue)
    }

    /// List pull / merge requests.
    #[tool]
    pub async fn list_pull_requests(
        &self,
        Parameters(p): Parameters<ListPrsParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let state = match p.state.as_deref() {
            Some(s) => s
                .parse::<PullRequestStateFilter>()
                .map_err(|e| McpError::invalid_params(e.to_string(), None))?,
            None => PullRequestStateFilter::Open,
        };
        let prs = repo
            .list_pull_requests(&ListPullRequestsOpts {
                state,
                head_branch: p.head_branch,
                limit: p.limit.or(Some(50)),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&prs)
    }

    /// Get a single pull / merge request by number.
    #[tool]
    pub async fn get_pull_request(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let pr = repo.get_pull_request(p.number).await.map_err(map_err)?;
        to_json_text(&pr)
    }

    /// Create a new pull / merge request.
    #[tool]
    pub async fn create_pull_request(
        &self,
        Parameters(p): Parameters<CreatePrParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let pr = repo
            .create_pull_request(&CreatePullRequest {
                title: p.title,
                body: p.body,
                head_branch: p.head_branch,
                base_branch: p.base_branch,
                draft: p.draft.unwrap_or(false),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&pr)
    }

    /// Add a comment to a pull / merge request.
    #[tool]
    pub async fn add_pr_comment(
        &self,
        Parameters(p): Parameters<CommentParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comment = repo
            .add_pr_comment(p.number, &p.body)
            .await
            .map_err(map_err)?;
        to_json_text(&comment)
    }

    /// List repository releases.
    #[tool]
    pub async fn list_releases(
        &self,
        Parameters(p): Parameters<ListReleasesParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let releases = repo
            .list_releases(&ListReleasesOpts {
                include_drafts: p.include_drafts.unwrap_or(false),
                include_prereleases: p.include_prereleases.unwrap_or(false),
                limit: p.limit.or(Some(20)),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&releases)
    }

    /// Get the latest release of a repository.
    #[tool]
    pub async fn get_latest_release(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let release = repo
            .get_latest_release(&GetLatestReleaseOpts::default())
            .await
            .map_err(map_err)?;
        to_json_text(&release)
    }

    /// Fetch the UTF-8 contents of a file from a repository.
    #[tool]
    pub async fn get_file(
        &self,
        Parameters(p): Parameters<GetFileParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let file = repo
            .get_file(&p.path, p.git_ref.as_deref())
            .await
            .map_err(map_err)?;
        let text = file
            .text()
            .map_err(|e| McpError::internal_error(format!("binary / non-UTF-8 file: {e}"), None))?;
        Ok(text.to_string())
    }

    /// List files and directories in a repository tree.
    #[tool]
    pub async fn list_tree(
        &self,
        Parameters(p): Parameters<ListTreeParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let mut entries = repo
            .list_tree(
                p.path.as_deref().unwrap_or(""),
                p.git_ref.as_deref(),
                p.recursive.unwrap_or(false),
            )
            .await
            .map_err(map_err)?;
        let limit = p.limit.unwrap_or(DEFAULT_MAX_TREE_ENTRIES);
        if entries.len() > limit {
            entries.truncate(limit);
        }
        to_json_text(&entries)
    }

    /// Get repository language statistics.
    #[tool]
    pub async fn get_languages(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let langs = repo.get_languages().await.map_err(map_err)?;
        to_json_text(&langs)
    }

    /// Get repository contributors sorted by commit count.
    #[tool]
    pub async fn get_contributors(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let users = repo
            .get_contributors(&ListContributorsOpts {
                limit: Some(30),
                ..Default::default()
            })
            .await
            .map_err(map_err)?;
        to_json_text(&users)
    }

    /// Get combined CI / commit status checks for a git ref or SHA.
    #[tool]
    pub async fn get_commit_status(
        &self,
        Parameters(p): Parameters<StatusParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let status = repo.get_commit_status(&p.git_ref).await.map_err(map_err)?;
        to_json_text(&status)
    }

    /// Fetch the raw unified diff of a pull / merge request (truncated to `max_bytes`, default 256 KiB).
    #[tool]
    pub async fn get_pr_diff(
        &self,
        Parameters(p): Parameters<PrDiffParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let diff = repo.get_pr_diff(p.number).await.map_err(map_err)?;
        Ok(truncate_utf8_with_notice(
            diff,
            p.max_bytes.unwrap_or(DEFAULT_MAX_DIFF_BYTES),
        ))
    }

    /// List files changed by a pull / merge request.
    #[tool]
    pub async fn list_pr_files(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let files = repo.list_pr_files(p.number).await.map_err(map_err)?;
        to_json_text(&files)
    }

    /// List comments on an issue.
    #[tool]
    pub async fn list_issue_comments(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comments = repo.list_issue_comments(p.number).await.map_err(map_err)?;
        to_json_text(&comments)
    }

    /// List comments on a pull / merge request.
    #[tool]
    pub async fn list_pr_comments(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comments = repo.list_pr_comments(p.number).await.map_err(map_err)?;
        to_json_text(&comments)
    }

    /// Update an issue's title, body, state, labels, or assignees.
    #[tool]
    pub async fn update_issue(
        &self,
        Parameters(p): Parameters<UpdateIssueParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let state = match p.state.as_deref() {
            Some("open") => Some(IssueState::Open),
            Some("closed") => Some(IssueState::Closed),
            Some(other) => {
                return Err(McpError::invalid_params(
                    format!("invalid state '{other}' (expected 'open' or 'closed')"),
                    None,
                ));
            }
            None => None,
        };
        let issue = repo
            .update_issue(
                p.number,
                &UpdateIssue {
                    title: p.title,
                    body: p.body,
                    state,
                    labels: p.labels,
                    assignees: p.assignees,
                },
            )
            .await
            .map_err(map_err)?;
        to_json_text(&issue)
    }

    /// Submit a review (approve, request_changes, or comment) on a pull / merge request.
    #[tool]
    pub async fn submit_pr_review(
        &self,
        Parameters(p): Parameters<SubmitReviewParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let event: ReviewEvent = p
            .event
            .parse()
            .map_err(|e: githarbor::Error| McpError::invalid_params(e.to_string(), None))?;
        let comment = repo
            .submit_pr_review(
                p.number,
                &SubmitReview {
                    event,
                    body: p.body,
                },
            )
            .await
            .map_err(map_err)?;
        to_json_text(&comment)
    }

    /// Merge a pull / merge request.
    #[tool]
    pub async fn merge_pull_request(
        &self,
        Parameters(p): Parameters<MergePrParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let method = match p.method.as_deref() {
            Some(m) => m
                .parse::<MergeMethod>()
                .map_err(|e| McpError::invalid_params(e.to_string(), None))?,
            None => MergeMethod::Merge,
        };
        repo.merge_pull_request(
            p.number,
            &MergePullRequest {
                method,
                commit_title: p.commit_title,
                commit_message: p.commit_message,
                delete_branch: p.delete_branch.unwrap_or(false),
            },
        )
        .await
        .map_err(map_err)?;
        to_json_text(&serde_json::json!({"merged": true, "number": p.number}))
    }

    /// Create a new repository release.
    #[tool]
    pub async fn create_release(
        &self,
        Parameters(p): Parameters<CreateReleaseParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let rel = repo
            .create_release(&CreateRelease {
                tag_name: p.tag_name,
                name: p.name,
                body: p.body.unwrap_or_default(),
                target_commitish: p.target_commitish,
                draft: p.draft.unwrap_or(false),
                prerelease: p.prerelease.unwrap_or(false),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&rel)
    }

    /// Upload a local file as an asset attached to an existing release.
    #[tool]
    pub async fn upload_release_asset(
        &self,
        Parameters(p): Parameters<UploadReleaseAssetParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let asset = repo
            .upload_release_asset_file(
                &p.tag_name,
                &p.file_path,
                p.name.as_deref(),
                p.label.as_deref(),
                p.content_type.as_deref(),
            )
            .await
            .map_err(map_err)?;
        to_json_text(&asset)
    }

    /// Search issues within a repository by query, optional state, and labels.
    #[tool]
    pub async fn search_issues(
        &self,
        Parameters(p): Parameters<SearchIssuesParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let state = match p.state.as_deref() {
            Some(s) => Some(
                s.parse::<IssueStateFilter>()
                    .map_err(|e| McpError::invalid_params(e.to_string(), None))?,
            ),
            None => None,
        };
        let issues = repo
            .search_issues(
                &p.query,
                &SearchIssuesOpts {
                    state,
                    labels: p.labels.unwrap_or_default(),
                    limit: p.limit.or(Some(30)),
                },
            )
            .await
            .map_err(map_err)?;
        to_json_text(&issues)
    }

    /// Search code within a repository by query with optional ref, path, and extension filters.
    #[tool]
    pub async fn search_code(
        &self,
        Parameters(p): Parameters<SearchCodeParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let hits = repo
            .search_code(
                &p.query,
                &SearchCodeOpts {
                    git_ref: p.git_ref,
                    path: p.path,
                    extension: p.extension,
                    limit: p.limit.or(Some(30)),
                },
            )
            .await
            .map_err(map_err)?;
        to_json_text(&hits)
    }

    /// Raw authenticated REST API escape hatch against the forge base URL.
    #[tool]
    pub async fn request_json(
        &self,
        Parameters(p): Parameters<RawRequestParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let val = repo
            .request_json(&p.method, &p.path, p.body.as_ref())
            .await
            .map_err(map_err)?;
        to_json_text(&val)
    }

    /// Inspect local Git checkout status (branch, HEAD SHA, changed files) paired with remote forge metadata.
    #[tool]
    pub async fn workspace_status(
        &self,
        Parameters(p): Parameters<WorkspaceParam>,
    ) -> Result<String, McpError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let status = ws.status().map_err(map_err)?;
        to_json_text(&status)
    }

    /// Compute a pure-Rust unified diff of local workspace changes (or between a base ref and HEAD).
    #[tool]
    pub async fn workspace_diff(
        &self,
        Parameters(p): Parameters<WorkspaceDiffParam>,
    ) -> Result<String, McpError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let diff = ws
            .local_diff(p.base_ref.as_deref(), p.include_untracked.unwrap_or(false))
            .map_err(map_err)?;
        Ok(truncate_utf8_with_notice(
            diff,
            p.max_bytes.unwrap_or(DEFAULT_MAX_DIFF_BYTES),
        ))
    }

    /// Find the open remote pull / merge request matching the local checkout's current branch.
    #[tool]
    pub async fn workspace_current_pr(
        &self,
        Parameters(p): Parameters<WorkspaceParam>,
    ) -> Result<String, McpError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let pr = ws.current_pr().await.map_err(map_err)?;
        to_json_text(&pr)
    }

    /// Fetch remote CI / commit status checks for the local checkout's HEAD commit.
    #[tool]
    pub async fn workspace_current_status(
        &self,
        Parameters(p): Parameters<WorkspaceParam>,
    ) -> Result<String, McpError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let st = ws.current_status().await.map_err(map_err)?;
        to_json_text(&st)
    }

    /// List CI/CD workflow or pipeline runs with optional workflow, branch, and status filters.
    #[tool]
    pub async fn list_workflow_runs(
        &self,
        Parameters(p): Parameters<ListWorkflowRunsParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let runs = repo
            .list_workflow_runs(&ListWorkflowRunsOpts {
                workflow_id: p.workflow_id,
                branch: p.branch,
                status: p.status,
                limit: p.limit.or(Some(20)),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&runs)
    }

    /// List jobs and steps inside a CI/CD workflow or pipeline run.
    #[tool]
    pub async fn list_workflow_jobs(
        &self,
        Parameters(p): Parameters<RunIdParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let jobs = repo.list_workflow_jobs(&p.run_id).await.map_err(map_err)?;
        to_json_text(&jobs)
    }

    /// Fetch raw plain-text log output for a CI/CD job.
    #[tool]
    pub async fn get_job_logs(
        &self,
        Parameters(p): Parameters<JobIdParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let logs = repo.get_job_logs(&p.job_id).await.map_err(map_err)?;
        Ok(truncate_utf8_with_notice(logs, DEFAULT_MAX_DIFF_BYTES))
    }

    /// Trigger a manual CI/CD workflow dispatch / pipeline run on a branch or tag.
    #[tool]
    pub async fn dispatch_workflow(
        &self,
        Parameters(p): Parameters<DispatchWorkflowParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.dispatch_workflow(&DispatchWorkflow {
            workflow_id: p.workflow_id.clone(),
            git_ref: p.git_ref.clone(),
            inputs: p.inputs.unwrap_or_default(),
        })
        .await
        .map_err(map_err)?;
        to_json_text(&serde_json::json!({
            "dispatched": true,
            "workflow_id": p.workflow_id,
            "ref": p.git_ref
        }))
    }

    /// Rerun a CI/CD workflow or pipeline run (optionally only failed jobs on GitHub).
    #[tool]
    pub async fn rerun_workflow_run(
        &self,
        Parameters(p): Parameters<RerunWorkflowParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.rerun_workflow_run(&p.run_id, p.failed_only.unwrap_or(false))
            .await
            .map_err(map_err)?;
        to_json_text(&serde_json::json!({ "rerun": true, "run_id": p.run_id }))
    }

    /// Cancel a running CI/CD workflow or pipeline run.
    #[tool]
    pub async fn cancel_workflow_run(
        &self,
        Parameters(p): Parameters<RunIdParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.cancel_workflow_run(&p.run_id).await.map_err(map_err)?;
        to_json_text(&serde_json::json!({ "canceled": true, "run_id": p.run_id }))
    }

    /// List downloadable build / CI artifacts produced by a workflow or pipeline run.
    #[tool]
    pub async fn list_workflow_artifacts(
        &self,
        Parameters(p): Parameters<RunIdParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let artifacts = repo
            .list_workflow_artifacts(&p.run_id)
            .await
            .map_err(map_err)?;
        to_json_text(&artifacts)
    }

    /// Download a workflow or pipeline artifact archive to a local file path.
    #[tool]
    pub async fn download_workflow_artifact(
        &self,
        Parameters(p): Parameters<DownloadArtifactParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let bytes = repo
            .download_workflow_artifact_to(&p.artifact_id, &p.destination)
            .await
            .map_err(map_err)?;
        to_json_text(&serde_json::json!({
            "artifact_id": p.artifact_id,
            "destination": p.destination,
            "bytes": bytes
        }))
    }

    /// List repository labels.
    #[tool]
    pub async fn list_labels(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let labels = repo.list_labels().await.map_err(map_err)?;
        to_json_text(&labels)
    }

    /// Create a repository label.
    #[tool]
    pub async fn create_label(
        &self,
        Parameters(p): Parameters<CreateLabelParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let lbl = repo
            .create_label(&CreateLabel {
                name: p.name,
                color: p.color,
                description: p.description,
            })
            .await
            .map_err(map_err)?;
        to_json_text(&lbl)
    }

    /// Delete a repository label by name.
    #[tool]
    pub async fn delete_label(
        &self,
        Parameters(p): Parameters<DeleteLabelParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.delete_label(&p.name).await.map_err(map_err)?;
        to_json_text(&serde_json::json!({ "deleted": true, "name": p.name }))
    }

    /// List repository milestones.
    #[tool]
    pub async fn list_milestones(
        &self,
        Parameters(p): Parameters<ListMilestonesParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let state = match p.state.as_deref() {
            Some(s) => s
                .parse::<IssueStateFilter>()
                .map_err(|e| McpError::invalid_params(e.to_string(), None))?,
            None => IssueStateFilter::Open,
        };
        let milestones = repo.list_milestones(state).await.map_err(map_err)?;
        to_json_text(&milestones)
    }

    /// Create a repository milestone.
    #[tool]
    pub async fn create_milestone(
        &self,
        Parameters(p): Parameters<CreateMilestoneParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let ms = repo
            .create_milestone(&CreateMilestone {
                title: p.title,
                description: p.description,
                due_on: None,
            })
            .await
            .map_err(map_err)?;
        to_json_text(&ms)
    }

    /// List emoji reactions on an issue.
    #[tool]
    pub async fn list_issue_reactions(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let reactions = repo.list_issue_reactions(p.number).await.map_err(map_err)?;
        to_json_text(&reactions)
    }

    /// Add an emoji reaction (`+1`, `-1`, `laugh`, `confused`, `heart`, `hooray`, `rocket`, `eyes`, ...) to an issue.
    #[tool]
    pub async fn add_issue_reaction(
        &self,
        Parameters(p): Parameters<AddReactionParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let rx = repo
            .add_issue_reaction(p.number, &p.content)
            .await
            .map_err(map_err)?;
        to_json_text(&rx)
    }

    /// Remove an emoji reaction (by emoji shortcode or reaction ID) from an issue.
    #[tool]
    pub async fn remove_issue_reaction(
        &self,
        Parameters(p): Parameters<RemoveReactionParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.remove_issue_reaction(p.number, &p.reaction)
            .await
            .map_err(map_err)?;
        to_json_text(&serde_json::json!({
            "removed": true,
            "number": p.number,
            "reaction": p.reaction
        }))
    }

    /// List emoji reactions on a pull / merge request.
    #[tool]
    pub async fn list_pr_reactions(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let reactions = repo.list_pr_reactions(p.number).await.map_err(map_err)?;
        to_json_text(&reactions)
    }

    /// Add an emoji reaction (`+1`, `-1`, `laugh`, `confused`, `heart`, `hooray`, `rocket`, `eyes`, ...) to a pull / merge request.
    #[tool]
    pub async fn add_pr_reaction(
        &self,
        Parameters(p): Parameters<AddReactionParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let rx = repo
            .add_pr_reaction(p.number, &p.content)
            .await
            .map_err(map_err)?;
        to_json_text(&rx)
    }

    /// Remove an emoji reaction (by emoji shortcode or reaction ID) from a pull / merge request.
    #[tool]
    pub async fn remove_pr_reaction(
        &self,
        Parameters(p): Parameters<RemoveReactionParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.remove_pr_reaction(p.number, &p.reaction)
            .await
            .map_err(map_err)?;
        to_json_text(&serde_json::json!({
            "removed": true,
            "number": p.number,
            "reaction": p.reaction
        }))
    }

    /// Edit an existing issue comment.
    #[tool]
    pub async fn update_issue_comment(
        &self,
        Parameters(p): Parameters<UpdateCommentParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comment = repo
            .update_issue_comment(p.number, &p.comment_id, &p.body)
            .await
            .map_err(map_err)?;
        to_json_text(&comment)
    }

    /// Delete an existing issue comment.
    #[tool]
    pub async fn delete_issue_comment(
        &self,
        Parameters(p): Parameters<DeleteCommentParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.delete_issue_comment(p.number, &p.comment_id)
            .await
            .map_err(map_err)?;
        to_json_text(&serde_json::json!({
            "deleted": true,
            "number": p.number,
            "comment_id": p.comment_id
        }))
    }

    /// Edit an existing pull / merge request comment.
    #[tool]
    pub async fn update_pr_comment(
        &self,
        Parameters(p): Parameters<UpdateCommentParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comment = repo
            .update_pr_comment(p.number, &p.comment_id, &p.body)
            .await
            .map_err(map_err)?;
        to_json_text(&comment)
    }

    /// Delete an existing pull / merge request comment.
    #[tool]
    pub async fn delete_pr_comment(
        &self,
        Parameters(p): Parameters<DeleteCommentParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.delete_pr_comment(p.number, &p.comment_id)
            .await
            .map_err(map_err)?;
        to_json_text(&serde_json::json!({
            "deleted": true,
            "number": p.number,
            "comment_id": p.comment_id
        }))
    }

    /// List emoji reactions on an issue or pull/merge request comment.
    #[tool]
    pub async fn list_comment_reactions(
        &self,
        Parameters(p): Parameters<ListCommentReactionsParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let reactions = repo
            .list_comment_reactions(p.number, &p.comment_id, p.is_pr.unwrap_or(false))
            .await
            .map_err(map_err)?;
        to_json_text(&reactions)
    }

    /// Add an emoji reaction to an issue or pull/merge request comment.
    #[tool]
    pub async fn add_comment_reaction(
        &self,
        Parameters(p): Parameters<AddCommentReactionParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let rx = repo
            .add_comment_reaction(
                p.number,
                &p.comment_id,
                &p.content,
                p.is_pr.unwrap_or(false),
            )
            .await
            .map_err(map_err)?;
        to_json_text(&rx)
    }

    /// Remove an emoji reaction from an issue or pull/merge request comment.
    #[tool]
    pub async fn remove_comment_reaction(
        &self,
        Parameters(p): Parameters<RemoveCommentReactionParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.remove_comment_reaction(
            p.number,
            &p.comment_id,
            &p.reaction,
            p.is_pr.unwrap_or(false),
        )
        .await
        .map_err(map_err)?;
        to_json_text(&serde_json::json!({
            "removed": true,
            "number": p.number,
            "comment_id": p.comment_id,
            "reaction": p.reaction
        }))
    }

    /// List line-level code review discussion threads (including resolved status) on a pull / merge request.
    #[tool]
    pub async fn list_pr_review_threads(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let threads = repo
            .list_pr_review_threads(p.number)
            .await
            .map_err(map_err)?;
        to_json_text(&threads)
    }

    /// Reply to a pull / merge request review discussion thread.
    #[tool]
    pub async fn reply_pr_review_thread(
        &self,
        Parameters(p): Parameters<ReplyReviewThreadParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comment = repo
            .reply_pr_review_thread(p.number, &p.thread_id, &p.body)
            .await
            .map_err(map_err)?;
        to_json_text(&comment)
    }

    /// Resolve or unresolve a pull / merge request review discussion thread.
    #[tool]
    pub async fn resolve_pr_review_thread(
        &self,
        Parameters(p): Parameters<ResolveReviewThreadParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let resolved = p.resolved.unwrap_or(true);
        repo.resolve_pr_review_thread(p.number, &p.thread_id, resolved)
            .await
            .map_err(map_err)?;
        to_json_text(&serde_json::json!({
            "thread_id": p.thread_id,
            "resolved": resolved
        }))
    }

    /// Turn uncommitted local workspace edits directly into a remote pull / merge request.
    #[tool]
    pub async fn create_pr_from_local_diff(
        &self,
        Parameters(p): Parameters<PrFromLocalDiffParam>,
    ) -> Result<String, McpError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let pr = ws
            .create_pr_from_local_diff(&CreatePrFromLocalDiff {
                title: p.title,
                body: p.body.unwrap_or_default(),
                base_branch: p.base_branch,
                head_branch: p.head_branch,
                draft: p.draft.unwrap_or(false),
                include_untracked: p.include_untracked.unwrap_or(false),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&pr)
    }

    /// Gather complete, token-budgeted PR context in one call: metadata, combined CI/Check Runs
    /// status, changed files, unresolved review threads, and size-capped unified diff.
    #[tool]
    pub async fn get_pr_context(
        &self,
        Parameters(p): Parameters<GetPrContextParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let mut opts = PrContextOpts {
            include_diff: p.include_diff.unwrap_or(true),
            unresolved_threads_only: p.unresolved_threads_only.unwrap_or(true),
            ..Default::default()
        };
        if let Some(max) = p.max_diff_bytes {
            opts.max_diff_bytes = max;
        }
        let ctx = repo.pr_context(p.number, &opts).await.map_err(map_err)?;
        to_json_text(&ctx)
    }

    /// Triage a CI workflow / pipeline run in one call: finds failing jobs, extracts failed step
    /// names, and fetches ANSI-stripped, tail-truncated failure logs concurrently.
    #[tool]
    pub async fn triage_ci(
        &self,
        Parameters(p): Parameters<TriageCiParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let mut opts = CiTriageOpts {
            run_id: p.run_id,
            branch: p.branch,
            strip_ansi: p.strip_ansi.unwrap_or(true),
            ..Default::default()
        };
        if let Some(n) = p.max_failed_jobs {
            opts.max_failed_jobs = n;
        }
        if let Some(b) = p.max_log_bytes_per_job {
            opts.max_log_bytes_per_job = b;
        }
        if let Some(l) = p.max_log_lines_per_job {
            opts.max_log_lines_per_job = l;
        }
        let triage = repo.ci_triage(&opts).await.map_err(map_err)?;
        to_json_text(&triage)
    }

    /// Single-call workspace orientation: local git status, open PR for the current branch,
    /// combined CI status, unresolved review threads, and failing CI triage when CI is red.
    #[tool]
    pub async fn get_workspace_brief(
        &self,
        Parameters(p): Parameters<WorkspaceBriefParam>,
    ) -> Result<String, McpError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let mut opts = WorkspaceBriefOpts {
            include_ci_triage: p.include_ci_triage.unwrap_or(true),
            ..Default::default()
        };
        if let Some(n) = p.max_failed_jobs {
            opts.max_failed_jobs = n;
        }
        if let Some(b) = p.max_log_bytes_per_job {
            opts.max_log_bytes_per_job = b;
        }
        let brief = ws.brief(&opts).await.map_err(map_err)?;
        to_json_text(&brief)
    }
}

/// Start the stdio MCP server and run until EOF.
pub async fn serve_stdio(
    default_repo: Option<String>,
    token: Option<String>,
    forge: Option<ForgeKind>,
    base_url: Option<String>,
    cli_credentials: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut opts = ClientOptions::default().with_cli_credentials(cli_credentials);
    if let Some(t) = token {
        opts = opts.with_token(t);
    }
    if let Some(f) = forge {
        opts = opts.with_forge(f);
    }
    if let Some(b) = base_url {
        opts = opts.with_base_url(b);
    }

    serve_stdio_with_opts(default_repo, opts).await
}

/// Run the GitHarbor MCP server over stdio with pre-built [`ClientOptions`].
pub async fn serve_stdio_with_opts(
    default_repo: Option<String>,
    opts: ClientOptions,
) -> Result<(), Box<dyn std::error::Error>> {
    let handler = GitHarborMcp::new(default_repo, opts);
    let service = handler.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}
