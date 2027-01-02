#[cfg(test)]
mod head_tests;
mod heads;
mod params;
mod prompts;
mod resources;
#[cfg(test)]
mod tests;

pub use params::*;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::ValueEnum;
use githarbor::{
    CiTriageOpts, ClientOptions, CreateIssue, CreateLabel, CreateMilestone,
    CreatePrFromCurrentBranch, CreatePrFromLocalDiff, CreatePullRequest, CreatePullRequestFromDiff,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DispatchWorkflow, ForgeKind,
    GetLatestReleaseOpts, IssueState, IssueStateFilter, ListCommitsOpts, ListContributorsOpts,
    ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts,
    ListWorkflowRunsOpts, MergeMethod, MergePullRequest, PrContextOpts, PullRequestStateFilter,
    Repository, ReviewEvent, SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts, SubmitReview,
    UpdateIssue, UpdatePullRequest, Workspace, WorkspaceBriefOpts, open_auto, open_owner,
    open_workspace_auto,
};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    GetPromptRequestParams, GetPromptResponse, Implementation, ListPromptsResult,
    ListResourceTemplatesResult, ListResourcesResult, PaginatedRequestParams,
    ProgressNotificationParam, ReadResourceRequestParams, ReadResourceResponse, ServerCapabilities,
    ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData as McpError, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use serde::Serialize;
use tokio::sync::RwLock;

use crate::is_failed_run;
use heads::{HeadCheck, SeenHeads};

const MAX_CACHED_HANDLES: usize = 64;
const MAX_REVIEW_COMMENTS: usize = 50;
const DEFAULT_MAX_DIFF_BYTES: usize = 256 * 1024;
const DEFAULT_MAX_TREE_ENTRIES: usize = 500;

type RepoCache = Arc<RwLock<HashMap<String, Repository>>>;
type WorkspaceCache = Arc<RwLock<HashMap<(String, Option<String>), Workspace>>>;

/// Toolset preset controlling which MCP tools are exposed to reduce LLM schema context footprint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum McpToolset {
    /// Expose every tool (default).
    #[default]
    Full,
    /// Repo metadata, files/search, issues, PRs, composite views, and raw API escape hatch.
    Core,
    /// CI/CD workflows, runs, jobs, logs, artifacts, watch/triage, commit statuses, and workspace brief.
    Ci,
    /// PR context, diff, files, comments, review threads, reviews, reactions, and workspace brief.
    Review,
    /// Local gix workspace tools plus composite views (`get_workspace_brief`, `get_pr_context`, `triage_ci`).
    Workspace,
}

impl McpToolset {
    fn allows(&self, tool_name: &str) -> bool {
        match self {
            Self::Full => true,
            Self::Core => matches!(
                tool_name,
                "get_repo_info"
                    | "list_branches"
                    | "create_branch"
                    | "list_tags"
                    | "get_commit"
                    | "list_commits"
                    | "search_commits"
                    | "compare_branches"
                    | "get_file"
                    | "list_tree"
                    | "search_issues"
                    | "search_code"
                    | "list_issues"
                    | "get_issue"
                    | "create_issue"
                    | "update_issue"
                    | "add_issue_comment"
                    | "list_pull_requests"
                    | "get_pull_request"
                    | "create_pull_request"
                    | "update_pull_request"
                    | "create_pull_request_from_diff"
                    | "get_commit_status"
                    | "get_pr_context"
                    | "triage_ci"
                    | "get_workspace_brief"
                    | "request_json"
            ),
            Self::Ci => matches!(
                tool_name,
                "get_repo_info"
                    | "get_commit_status"
                    | "list_workflow_runs"
                    | "list_workflow_jobs"
                    | "get_job_logs"
                    | "list_job_annotations"
                    | "dispatch_workflow"
                    | "rerun_workflow_run"
                    | "cancel_workflow_run"
                    | "list_workflow_artifacts"
                    | "download_workflow_artifact"
                    | "watch_workflow_run"
                    | "triage_ci"
                    | "get_workspace_brief"
            ),
            Self::Review => matches!(
                tool_name,
                "get_repo_info"
                    | "list_pull_requests"
                    | "get_pull_request"
                    | "update_pull_request"
                    | "get_pr_diff"
                    | "list_pr_files"
                    | "list_pr_comments"
                    | "add_pr_comment"
                    | "add_pr_review_comment"
                    | "update_pr_comment"
                    | "delete_pr_comment"
                    | "submit_pr_review"
                    | "merge_pull_request"
                    | "list_pr_review_threads"
                    | "reply_pr_review_thread"
                    | "resolve_pr_review_thread"
                    | "list_pr_reactions"
                    | "add_pr_reaction"
                    | "remove_pr_reaction"
                    | "list_comment_reactions"
                    | "add_comment_reaction"
                    | "remove_comment_reaction"
                    | "get_commit_status"
                    | "get_pr_context"
                    | "get_workspace_brief"
            ),
            Self::Workspace => matches!(
                tool_name,
                "workspace_status"
                    | "workspace_diff"
                    | "workspace_current_pr"
                    | "workspace_current_status"
                    | "create_pr_from_current_branch"
                    | "create_pr_from_local_diff"
                    | "get_workspace_brief"
                    | "get_pr_context"
                    | "triage_ci"
            ),
        }
    }
}

/// Configuration for [`GitHarborMcp`].
#[derive(Debug, Clone, Copy, Default)]
pub struct McpConfig {
    /// Expose only tools annotated with `readOnlyHint = true` (blocks all mutations & destructive ops).
    pub read_only: bool,
    /// Toolset preset controlling which tool categories are registered.
    pub toolset: McpToolset,
}

/// MCP server exposing GitHarbor repository operations, resources, and workflow prompts over stdio.
///
/// Caches opened [`Repository`] and [`Workspace`] handles so repeated tool calls reuse the
/// underlying `reqwest` connection pool, in-memory ETag (`304 Not Modified`) cache, and
/// self-hosted forge detection results.
#[derive(Clone)]
pub struct GitHarborMcp {
    default_repo: Option<String>,
    /// An explicit token in here is bound to its host, see [`bind_token`].
    base_opts: ClientOptions,
    repos: RepoCache,
    workspaces: WorkspaceCache,
    seen_heads: SeenHeads,
    tool_router: ToolRouter<Self>,
}

impl GitHarborMcp {
    pub fn new(default_repo: Option<String>, base_opts: ClientOptions) -> Self {
        Self::new_with_config(default_repo, base_opts, McpConfig::default())
    }

    pub fn new_with_config(
        default_repo: Option<String>,
        base_opts: ClientOptions,
        config: McpConfig,
    ) -> Self {
        let mut router = Self::tool_router();
        let to_remove: Vec<String> = router
            .list_all()
            .into_iter()
            .filter(|t| {
                let allowed_by_set = config.toolset.allows(t.name.as_ref());
                let is_ro = t
                    .annotations
                    .as_ref()
                    .and_then(|a| a.read_only_hint)
                    .unwrap_or(false);
                !allowed_by_set || (config.read_only && !is_ro)
            })
            .map(|t| t.name.into_owned())
            .collect();
        for name in to_remove {
            router.remove_route(&name);
        }

        Self {
            base_opts: bind_token(default_repo.as_deref(), base_opts),
            default_repo,
            repos: Arc::new(RwLock::new(HashMap::new())),
            workspaces: Arc::new(RwLock::new(HashMap::new())),
            seen_heads: SeenHeads::default(),
            tool_router: router,
        }
    }

    /// Return the filtered list of registered MCP tools (useful for inspection and testing).
    pub fn registered_tools(&self) -> Vec<Tool> {
        self.tool_router.list_all()
    }

    pub(crate) async fn resolve_repo(
        &self,
        repo_arg: Option<&str>,
    ) -> Result<Repository, McpError> {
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

    pub(crate) async fn resolve_workspace(
        &self,
        path_arg: Option<&str>,
        remote: Option<&str>,
    ) -> Result<Workspace, McpError> {
        let path = path_arg
            .or_else(|| {
                self.default_repo
                    .as_deref()
                    .filter(|t| githarbor::local::looks_like_local_path(t))
            })
            .unwrap_or(".");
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

    pub(crate) async fn watch_workflow_run_inner(
        &self,
        p: WatchWorkflowRunParam,
        ctx: Option<&RequestContext<RoleServer>>,
    ) -> Result<String, ToolError> {
        const MAX_WATCH_SECS: u64 = 86_400 * 7;
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let interval = Duration::from_secs(p.interval_secs.unwrap_or(5).clamp(1, MAX_WATCH_SECS));
        let max_wait = Duration::from_secs(p.timeout_secs.unwrap_or(600).clamp(1, MAX_WATCH_SECS));
        let include_triage = p.include_triage.unwrap_or(true);
        let progress_token = ctx.and_then(|c| c.meta.get_progress_token());

        let target_id = match p.run_id {
            Some(id) => id,
            None => repo
                .list_workflow_runs(&ListWorkflowRunsOpts {
                    branch: p.branch.clone(),
                    limit: Some(1),
                    ..Default::default()
                })
                .await
                .map_err(map_err)?
                .into_iter()
                .next()
                .map(|r| r.id)
                .ok_or_else(|| ToolError::new("no workflow runs found to watch"))?,
        };

        let start = Instant::now();
        let mut poll_count = 0u64;
        let final_run = loop {
            let run = repo.get_workflow_run(&target_id).await.map_err(map_err)?;
            poll_count += 1;

            if let (Some(c), Some(tok)) = (ctx, progress_token.clone()) {
                let elapsed = start.elapsed().as_secs();
                let msg = format!(
                    "Run #{} '{}' [{} / {}] ({elapsed}s elapsed)",
                    run.id,
                    run.name,
                    run.status,
                    run.conclusion.as_deref().unwrap_or("pending")
                );
                let _ = c
                    .peer
                    .notify_progress(
                        ProgressNotificationParam::new(tok, poll_count as f64).with_message(msg),
                    )
                    .await;
            }

            if run.is_finished() {
                break run;
            }
            let remaining = max_wait.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err(ToolError::new(format!(
                    "timed out after {}s waiting for workflow run {}",
                    max_wait.as_secs(),
                    run.id
                )));
            }
            let sleep_for = interval.min(remaining);

            if let Some(c) = ctx {
                tokio::select! {
                    () = c.ct.cancelled() => {
                        return Err(ToolError::new(format!("cancelled watching workflow run {}", run.id)));
                    }
                    () = tokio::time::sleep(sleep_for) => {}
                }
            } else {
                tokio::time::sleep(sleep_for).await;
            }
        };

        let failed = is_failed_run(&final_run.status, final_run.conclusion.as_deref());
        let mut warnings = Vec::new();
        let triage = if failed && include_triage {
            match repo
                .triage_run(final_run.clone(), &CiTriageOpts::default())
                .await
            {
                Ok(t) => Some(t),
                Err(e) => {
                    warnings.push(format!("CI triage unavailable: {e}"));
                    None
                }
            }
        } else {
            None
        };

        let mut payload = serde_json::json!({
            "run": final_run,
            "failed": failed,
            "polls": poll_count,
            "triage": triage,
        });
        if !warnings.is_empty() {
            payload["warnings"] = serde_json::json!(warnings);
        }
        to_tool_json(&payload)
    }
}

/// Bind an explicit `--token` to the API of `default_repo` (when `base_url` is unset), so that a
/// tool call that names another repository, owner, checkout or remote cannot send it elsewhere.
///
/// Read once: a checkout that changes later does not move the token. Without a known repository
/// there is no host to trust, and the token is not used.
fn bind_token(default_repo: Option<&str>, opts: ClientOptions) -> ClientOptions {
    if opts.token.is_none() || opts.base_url.is_some() || opts.token_origin.is_some() {
        return opts;
    }
    let target = default_repo.unwrap_or(".");
    let api = if githarbor::local::looks_like_local_path(target) {
        githarbor::resolve_local_remote(target, None)
    } else {
        Ok(target.to_string())
    }
    .and_then(|url| githarbor::url::api_base_url(&url, &opts));
    match api {
        Ok(api) => opts.with_token_origin(api),
        Err(err) => {
            eprintln!("warning: --token is not used, as no host is known for it: {err}");
            ClientOptions {
                token: None,
                ..opts
            }
        }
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

/// Tool execution error returned to MCP clients as `CallToolResult { isError: true }`
/// (rather than a JSON-RPC protocol error), per the MCP Tools specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError(pub String);

impl ToolError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ToolError {}

impl From<githarbor::Error> for ToolError {
    fn from(err: githarbor::Error) -> Self {
        Self(err.to_string())
    }
}

impl From<McpError> for ToolError {
    fn from(err: McpError) -> Self {
        Self(err.message.into_owned())
    }
}

impl rmcp::model::IntoContents for ToolError {
    fn into_contents(self) -> Vec<rmcp::model::ContentBlock> {
        vec![rmcp::model::ContentBlock::text(self.0)]
    }
}

/// A list as JSON, and in a second text block what is missing from it.
#[derive(Debug)]
pub struct ListResult {
    pub json: String,
    pub notice: Option<String>,
}

impl rmcp::model::IntoContents for ListResult {
    fn into_contents(self) -> Vec<rmcp::model::ContentBlock> {
        std::iter::once(self.json)
            .chain(self.notice)
            .map(rmcp::model::ContentBlock::text)
            .collect()
    }
}

pub(crate) fn to_tool_json<T: Serialize>(value: &T) -> Result<String, ToolError> {
    serde_json::to_string_pretty(value)
        .map_err(|e| ToolError::new(format!("serialization error: {e}")))
}

pub(crate) fn to_json_text<T: Serialize>(value: &T) -> Result<String, McpError> {
    serde_json::to_string_pretty(value)
        .map_err(|e| McpError::internal_error(format!("serialization error: {e}"), None))
}

pub(crate) fn map_err(e: githarbor::Error) -> McpError {
    McpError::internal_error(e.to_string(), None)
}

#[tool_router]
impl GitHarborMcp {
    /// Get repository metadata (stars, default branch, description, topics, license, etc.).
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_repo_info(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let info = repo.get_info().await.map_err(map_err)?;
        to_tool_json(&info)
    }

    /// List all branches in a repository.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_branches(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let branches = repo.list_branches().await.map_err(map_err)?;
        to_tool_json(&branches)
    }

    /// List all tags in a repository.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_tags(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let tags = repo.list_tags().await.map_err(map_err)?;
        to_tool_json(&tags)
    }

    /// List commits in a repository with optional branch, author, path, and limit filters.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_commits(
        &self,
        Parameters(p): Parameters<ListCommitsParam>,
    ) -> Result<String, ToolError> {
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
        to_tool_json(&commits)
    }

    /// Compare two branches or commits and return commits + changed files.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn compare_branches(
        &self,
        Parameters(p): Parameters<CompareParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let cmp = repo
            .compare_branches(&p.base, &p.head)
            .await
            .map_err(map_err)?;
        to_tool_json(&cmp)
    }

    /// List repository issues.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_issues(
        &self,
        Parameters(p): Parameters<ListIssuesParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let state = match p.state.as_deref() {
            Some(s) => s
                .parse::<IssueStateFilter>()
                .map_err(|e| ToolError::new(e.to_string()))?,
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
        to_tool_json(&issues)
    }

    /// Get a single issue by number.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_issue(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let issue = repo.get_issue(p.number).await.map_err(map_err)?;
        to_tool_json(&issue)
    }

    /// Create a new issue.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn create_issue(
        &self,
        Parameters(p): Parameters<CreateIssueParam>,
    ) -> Result<String, ToolError> {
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
        to_tool_json(&issue)
    }

    /// List pull / merge requests.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_pull_requests(
        &self,
        Parameters(p): Parameters<ListPrsParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let state = match p.state.as_deref() {
            Some(s) => s
                .parse::<PullRequestStateFilter>()
                .map_err(|e| ToolError::new(e.to_string()))?,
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
        to_tool_json(&prs)
    }

    /// Get a single pull / merge request by number.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_pull_request(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let pr = repo.get_pull_request(p.number).await.map_err(map_err)?;
        self.seen_heads.saw_pull(&repo, &pr);
        to_tool_json(&pr)
    }

    /// Create a new pull / merge request.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn create_pull_request(
        &self,
        Parameters(p): Parameters<CreatePrParam>,
    ) -> Result<String, ToolError> {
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
        to_tool_json(&pr)
    }

    /// Add a comment to a pull / merge request.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn add_pr_comment(
        &self,
        Parameters(p): Parameters<CommentParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comment = repo
            .add_pr_comment(p.number, &p.body)
            .await
            .map_err(map_err)?;
        to_tool_json(&comment)
    }

    /// List repository releases.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_releases(
        &self,
        Parameters(p): Parameters<ListReleasesParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let releases = repo
            .list_releases(&ListReleasesOpts {
                include_drafts: p.include_drafts.unwrap_or(false),
                include_prereleases: p.include_prereleases.unwrap_or(false),
                limit: p.limit.or(Some(20)),
            })
            .await
            .map_err(map_err)?;
        to_tool_json(&releases)
    }

    /// Get the latest release of a repository.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_latest_release(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let release = repo
            .get_latest_release(&GetLatestReleaseOpts::default())
            .await
            .map_err(map_err)?;
        to_tool_json(&release)
    }

    /// Fetch the UTF-8 contents of a file from a repository.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_file(
        &self,
        Parameters(p): Parameters<GetFileParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let file = repo
            .get_file(&p.path, p.git_ref.as_deref())
            .await
            .map_err(map_err)?;
        let text = file
            .text()
            .map_err(|e| ToolError::new(format!("binary / non-UTF-8 file: {e}")))?;
        Ok(text.to_string())
    }

    /// List files and directories in a repository tree (at most `limit`, default 500; a second text
    /// says when there are more).
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_tree(
        &self,
        Parameters(p): Parameters<ListTreeParam>,
    ) -> Result<ListResult, ToolError> {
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
        let total = entries.len();
        entries.truncate(limit);
        let notice = (total > limit).then(|| {
            format!(
                "[truncated: showed {limit} of {total} entries; pass a larger limit or a path to view more]"
            )
        });
        Ok(ListResult {
            json: to_tool_json(&entries)?,
            notice,
        })
    }

    /// Get repository language statistics.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_languages(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let langs = repo.get_languages().await.map_err(map_err)?;
        to_tool_json(&langs)
    }

    /// Get repository contributors sorted by commit count.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_contributors(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let users = repo
            .get_contributors(&ListContributorsOpts {
                limit: Some(30),
                ..Default::default()
            })
            .await
            .map_err(map_err)?;
        to_tool_json(&users)
    }

    /// Get combined CI / commit status checks for a git ref or SHA.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_commit_status(
        &self,
        Parameters(p): Parameters<StatusParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let status = repo.get_commit_status(&p.git_ref).await.map_err(map_err)?;
        to_tool_json(&status)
    }

    /// Fetch the raw unified diff of a pull / merge request (truncated to `max_bytes`, default 256 KiB).
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_pr_diff(
        &self,
        Parameters(p): Parameters<PrDiffParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        // Before the diff: a push in between must not count as seen.
        let head = repo.get_pr_diff_head_sha(p.number).await.ok().flatten();
        let diff = repo.get_pr_diff(p.number).await.map_err(map_err)?;
        self.seen_heads.saw(&repo, p.number, head);
        Ok(truncate_utf8_with_notice(
            diff,
            p.max_bytes.unwrap_or(DEFAULT_MAX_DIFF_BYTES),
        ))
    }

    /// List files changed by a pull / merge request.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_pr_files(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        // Before the files: a push in between must not count as seen.
        let head = repo.get_pr_diff_head_sha(p.number).await.ok().flatten();
        let files = repo.list_pr_files(p.number).await.map_err(map_err)?;
        self.seen_heads.saw(&repo, p.number, head);
        to_tool_json(&files)
    }

    /// List comments on an issue.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_issue_comments(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comments = repo.list_issue_comments(p.number).await.map_err(map_err)?;
        to_tool_json(&comments)
    }

    /// List comments on a pull / merge request.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_pr_comments(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comments = repo.list_pr_comments(p.number).await.map_err(map_err)?;
        to_tool_json(&comments)
    }

    /// Update an issue's title, body, state, labels, or assignees.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn update_issue(
        &self,
        Parameters(p): Parameters<UpdateIssueParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let state = match p.state.as_deref() {
            Some("open") => Some(IssueState::Open),
            Some("closed") => Some(IssueState::Closed),
            Some(other) => {
                return Err(ToolError::new(format!(
                    "invalid state '{other}' (expected 'open' or 'closed')"
                )));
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
        to_tool_json(&issue)
    }

    /// Submit a review (approve, request_changes, or comment) on a pull / merge request, with
    /// optional line comments.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn submit_pr_review(
        &self,
        Parameters(p): Parameters<SubmitReviewParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let event: ReviewEvent = p
            .event
            .parse()
            .map_err(|e: githarbor::Error| ToolError::new(e.to_string()))?;
        let comments = p.comments.unwrap_or_default();
        if comments.len() > MAX_REVIEW_COMMENTS {
            return Err(ToolError::new(format!(
                "at most {MAX_REVIEW_COMMENTS} line comments per review, not {}",
                comments.len()
            )));
        }
        let expected_head_sha = self.seen_heads.expected(
            &repo,
            p.number,
            HeadCheck {
                expected: p.expected_head_sha,
                check: p.check_head,
                // A plain comment approves nothing and has no lines that could be others by now.
                required: event == ReviewEvent::Approve || !comments.is_empty(),
            },
        )?;
        let comment = repo
            .submit_pr_review(
                p.number,
                &SubmitReview {
                    event,
                    body: p.body,
                    expected_head_sha,
                    comments,
                },
            )
            .await
            .map_err(map_err)?;
        to_tool_json(&comment)
    }

    /// Merge a pull / merge request.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn merge_pull_request(
        &self,
        Parameters(p): Parameters<MergePrParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let method = match p.method.as_deref() {
            Some(m) => m
                .parse::<MergeMethod>()
                .map_err(|e| ToolError::new(e.to_string()))?,
            None => MergeMethod::Merge,
        };
        let expected_head_sha = self.seen_heads.expected(
            &repo,
            p.number,
            HeadCheck {
                expected: p.expected_head_sha,
                check: p.check_head,
                required: true,
            },
        )?;
        repo.merge_pull_request(
            p.number,
            &MergePullRequest {
                method,
                commit_title: p.commit_title,
                commit_message: p.commit_message,
                delete_branch: p.delete_branch.unwrap_or(false),
                expected_head_sha,
            },
        )
        .await
        .map_err(map_err)?;
        to_tool_json(&serde_json::json!({"merged": true, "number": p.number}))
    }

    /// Create a new repository release.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn create_release(
        &self,
        Parameters(p): Parameters<CreateReleaseParam>,
    ) -> Result<String, ToolError> {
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
        to_tool_json(&rel)
    }

    /// Upload a local file as an asset attached to an existing release.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn upload_release_asset(
        &self,
        Parameters(p): Parameters<UploadReleaseAssetParam>,
    ) -> Result<String, ToolError> {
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
        to_tool_json(&asset)
    }

    /// Search issues within a repository by query, optional state, and labels.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn search_issues(
        &self,
        Parameters(p): Parameters<SearchIssuesParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let state = match p.state.as_deref() {
            Some(s) => Some(
                s.parse::<IssueStateFilter>()
                    .map_err(|e| ToolError::new(e.to_string()))?,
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
        to_tool_json(&issues)
    }

    /// Search code within a repository by query with optional ref, path, and extension filters.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn search_code(
        &self,
        Parameters(p): Parameters<SearchCodeParam>,
    ) -> Result<String, ToolError> {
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
        to_tool_json(&hits)
    }

    /// Raw authenticated REST API escape hatch against the forge base URL.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn request_json(
        &self,
        Parameters(p): Parameters<RawRequestParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let val = repo
            .request_json(&p.method, &p.path, p.body.as_ref())
            .await
            .map_err(map_err)?;
        to_tool_json(&val)
    }

    /// Inspect local Git checkout status (branch, HEAD SHA, changed files) paired with remote forge metadata.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn workspace_status(
        &self,
        Parameters(p): Parameters<WorkspaceParam>,
    ) -> Result<String, ToolError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let status = ws.status().map_err(map_err)?;
        to_tool_json(&status)
    }

    /// Compute a pure-Rust unified diff of local workspace changes (or between a base ref and HEAD).
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn workspace_diff(
        &self,
        Parameters(p): Parameters<WorkspaceDiffParam>,
    ) -> Result<String, ToolError> {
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
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn workspace_current_pr(
        &self,
        Parameters(p): Parameters<WorkspaceParam>,
    ) -> Result<String, ToolError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let pr = ws.current_pr().await.map_err(map_err)?;
        if let Some(ref pr) = pr {
            self.seen_heads.saw_pull(ws.remote(), pr);
        }
        to_tool_json(&pr)
    }

    /// Fetch remote CI / commit status checks for the local checkout's HEAD commit.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn workspace_current_status(
        &self,
        Parameters(p): Parameters<WorkspaceParam>,
    ) -> Result<String, ToolError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let st = ws.current_status().await.map_err(map_err)?;
        to_tool_json(&st)
    }

    /// List CI/CD workflow or pipeline runs with optional workflow, branch, and status filters.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_workflow_runs(
        &self,
        Parameters(p): Parameters<ListWorkflowRunsParam>,
    ) -> Result<String, ToolError> {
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
        to_tool_json(&runs)
    }

    /// List jobs and steps inside a CI/CD workflow or pipeline run.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_workflow_jobs(
        &self,
        Parameters(p): Parameters<RunIdParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let jobs = repo.list_workflow_jobs(&p.run_id).await.map_err(map_err)?;
        to_tool_json(&jobs)
    }

    /// Fetch raw plain-text log output for a CI/CD job.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_job_logs(
        &self,
        Parameters(p): Parameters<JobIdParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let logs = repo.get_job_logs(&p.job_id).await.map_err(map_err)?;
        let max_bytes = p.max_bytes.unwrap_or(DEFAULT_MAX_DIFF_BYTES);
        Ok(truncate_utf8_with_notice(logs, max_bytes))
    }

    /// List diagnostic annotations for a CI/CD job (GitHub).
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_job_annotations(
        &self,
        Parameters(p): Parameters<JobAnnotationsParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let anns = repo
            .list_job_annotations(&p.job_id)
            .await
            .map_err(map_err)?;
        to_tool_json(&anns)
    }

    /// Trigger a manual CI/CD workflow or pipeline run; returns `run_id` and `url` when available.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn dispatch_workflow(
        &self,
        Parameters(p): Parameters<DispatchWorkflowParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let dispatched = repo
            .dispatch_workflow(&DispatchWorkflow {
                workflow_id: p.workflow_id.clone(),
                git_ref: p.git_ref.clone(),
                inputs: p.inputs.unwrap_or_default(),
            })
            .await
            .map_err(map_err)?;
        let mut payload = serde_json::json!({
            "dispatched": true,
            "workflow_id": p.workflow_id,
            "ref": p.git_ref
        });
        if let Some(ref run_id) = dispatched.run_id {
            payload["run_id"] = serde_json::json!(run_id);
        }
        if let Some(ref url) = dispatched.url {
            payload["url"] = serde_json::json!(url);
        }
        to_tool_json(&payload)
    }

    /// Rerun a CI/CD workflow or pipeline run (optionally only failed jobs on GitHub).
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn rerun_workflow_run(
        &self,
        Parameters(p): Parameters<RerunWorkflowParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.rerun_workflow_run(&p.run_id, p.failed_only.unwrap_or(false))
            .await
            .map_err(map_err)?;
        to_tool_json(&serde_json::json!({ "rerun": true, "run_id": p.run_id }))
    }

    /// Cancel a running CI/CD workflow or pipeline run.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn cancel_workflow_run(
        &self,
        Parameters(p): Parameters<RunIdParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.cancel_workflow_run(&p.run_id).await.map_err(map_err)?;
        to_tool_json(&serde_json::json!({ "canceled": true, "run_id": p.run_id }))
    }

    /// List downloadable build / CI artifacts produced by a workflow or pipeline run.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_workflow_artifacts(
        &self,
        Parameters(p): Parameters<RunIdParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let artifacts = repo
            .list_workflow_artifacts(&p.run_id)
            .await
            .map_err(map_err)?;
        to_tool_json(&artifacts)
    }

    /// Download a workflow or pipeline artifact archive to a local file path.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn download_workflow_artifact(
        &self,
        Parameters(p): Parameters<DownloadArtifactParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let bytes = repo
            .download_workflow_artifact_to(&p.artifact_id, &p.destination)
            .await
            .map_err(map_err)?;
        to_tool_json(&serde_json::json!({
            "artifact_id": p.artifact_id,
            "destination": p.destination,
            "bytes": bytes
        }))
    }

    /// List repository labels.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_labels(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let labels = repo.list_labels().await.map_err(map_err)?;
        to_tool_json(&labels)
    }

    /// Create a repository label.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn create_label(
        &self,
        Parameters(p): Parameters<CreateLabelParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let lbl = repo
            .create_label(&CreateLabel {
                name: p.name,
                color: p.color,
                description: p.description,
            })
            .await
            .map_err(map_err)?;
        to_tool_json(&lbl)
    }

    /// Delete a repository label by name.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn delete_label(
        &self,
        Parameters(p): Parameters<DeleteLabelParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.delete_label(&p.name).await.map_err(map_err)?;
        to_tool_json(&serde_json::json!({ "deleted": true, "name": p.name }))
    }

    /// List repository milestones.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_milestones(
        &self,
        Parameters(p): Parameters<ListMilestonesParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let state = match p.state.as_deref() {
            Some(s) => s
                .parse::<IssueStateFilter>()
                .map_err(|e| ToolError::new(e.to_string()))?,
            None => IssueStateFilter::Open,
        };
        let milestones = repo.list_milestones(state).await.map_err(map_err)?;
        to_tool_json(&milestones)
    }

    /// Create a repository milestone.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn create_milestone(
        &self,
        Parameters(p): Parameters<CreateMilestoneParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let ms = repo
            .create_milestone(&CreateMilestone {
                title: p.title,
                description: p.description,
                due_on: None,
            })
            .await
            .map_err(map_err)?;
        to_tool_json(&ms)
    }

    /// List emoji reactions on an issue.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_issue_reactions(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let reactions = repo.list_issue_reactions(p.number).await.map_err(map_err)?;
        to_tool_json(&reactions)
    }

    /// Add an emoji reaction (`+1`, `-1`, `laugh`, `confused`, `heart`, `hooray`, `rocket`, `eyes`, ...) to an issue.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn add_issue_reaction(
        &self,
        Parameters(p): Parameters<AddReactionParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let rx = repo
            .add_issue_reaction(p.number, &p.content)
            .await
            .map_err(map_err)?;
        to_tool_json(&rx)
    }

    /// Remove an emoji reaction (by emoji shortcode or reaction ID) from an issue.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn remove_issue_reaction(
        &self,
        Parameters(p): Parameters<RemoveReactionParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.remove_issue_reaction(p.number, &p.reaction)
            .await
            .map_err(map_err)?;
        to_tool_json(&serde_json::json!({
            "removed": true,
            "number": p.number,
            "reaction": p.reaction
        }))
    }

    /// List emoji reactions on a pull / merge request.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_pr_reactions(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let reactions = repo.list_pr_reactions(p.number).await.map_err(map_err)?;
        to_tool_json(&reactions)
    }

    /// Add an emoji reaction (`+1`, `-1`, `laugh`, `confused`, `heart`, `hooray`, `rocket`, `eyes`, ...) to a pull / merge request.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn add_pr_reaction(
        &self,
        Parameters(p): Parameters<AddReactionParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let rx = repo
            .add_pr_reaction(p.number, &p.content)
            .await
            .map_err(map_err)?;
        to_tool_json(&rx)
    }

    /// Remove an emoji reaction (by emoji shortcode or reaction ID) from a pull / merge request.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn remove_pr_reaction(
        &self,
        Parameters(p): Parameters<RemoveReactionParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.remove_pr_reaction(p.number, &p.reaction)
            .await
            .map_err(map_err)?;
        to_tool_json(&serde_json::json!({
            "removed": true,
            "number": p.number,
            "reaction": p.reaction
        }))
    }

    /// Edit an existing issue comment.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn update_issue_comment(
        &self,
        Parameters(p): Parameters<UpdateCommentParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comment = repo
            .update_issue_comment(p.number, &p.comment_id, &p.body)
            .await
            .map_err(map_err)?;
        to_tool_json(&comment)
    }

    /// Delete an existing issue comment.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn delete_issue_comment(
        &self,
        Parameters(p): Parameters<DeleteCommentParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.delete_issue_comment(p.number, &p.comment_id)
            .await
            .map_err(map_err)?;
        to_tool_json(&serde_json::json!({
            "deleted": true,
            "number": p.number,
            "comment_id": p.comment_id
        }))
    }

    /// Edit an existing pull / merge request comment.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn update_pr_comment(
        &self,
        Parameters(p): Parameters<UpdateCommentParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comment = repo
            .update_pr_comment(p.number, &p.comment_id, &p.body)
            .await
            .map_err(map_err)?;
        to_tool_json(&comment)
    }

    /// Delete an existing pull / merge request comment.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn delete_pr_comment(
        &self,
        Parameters(p): Parameters<DeleteCommentParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.delete_pr_comment(p.number, &p.comment_id)
            .await
            .map_err(map_err)?;
        to_tool_json(&serde_json::json!({
            "deleted": true,
            "number": p.number,
            "comment_id": p.comment_id
        }))
    }

    /// List emoji reactions on an issue or pull/merge request comment.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_comment_reactions(
        &self,
        Parameters(p): Parameters<ListCommentReactionsParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let reactions = repo
            .list_comment_reactions(p.number, &p.comment_id, p.is_pr.unwrap_or(false))
            .await
            .map_err(map_err)?;
        to_tool_json(&reactions)
    }

    /// Add an emoji reaction to an issue or pull/merge request comment.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn add_comment_reaction(
        &self,
        Parameters(p): Parameters<AddCommentReactionParam>,
    ) -> Result<String, ToolError> {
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
        to_tool_json(&rx)
    }

    /// Remove an emoji reaction from an issue or pull/merge request comment.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn remove_comment_reaction(
        &self,
        Parameters(p): Parameters<RemoveCommentReactionParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        repo.remove_comment_reaction(
            p.number,
            &p.comment_id,
            &p.reaction,
            p.is_pr.unwrap_or(false),
        )
        .await
        .map_err(map_err)?;
        to_tool_json(&serde_json::json!({
            "removed": true,
            "number": p.number,
            "comment_id": p.comment_id,
            "reaction": p.reaction
        }))
    }

    /// List line-level code review discussion threads (including resolved status) on a pull / merge request.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_pr_review_threads(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let threads = repo
            .list_pr_review_threads(p.number)
            .await
            .map_err(map_err)?;
        to_tool_json(&threads)
    }

    /// Reply to a pull / merge request review discussion thread.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn reply_pr_review_thread(
        &self,
        Parameters(p): Parameters<ReplyReviewThreadParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comment = repo
            .reply_pr_review_thread(p.number, &p.thread_id, &p.body)
            .await
            .map_err(map_err)?;
        to_tool_json(&comment)
    }

    /// Resolve or unresolve a pull / merge request review discussion thread.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn resolve_pr_review_thread(
        &self,
        Parameters(p): Parameters<ResolveReviewThreadParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let resolved = p.resolved.unwrap_or(true);
        repo.resolve_pr_review_thread(p.number, &p.thread_id, resolved)
            .await
            .map_err(map_err)?;
        to_tool_json(&serde_json::json!({
            "thread_id": p.thread_id,
            "resolved": resolved
        }))
    }

    /// Turn uncommitted local workspace edits directly into a remote pull / merge request.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn create_pr_from_local_diff(
        &self,
        Parameters(p): Parameters<PrFromLocalDiffParam>,
    ) -> Result<String, ToolError> {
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
        to_tool_json(&pr)
    }

    /// Gather complete, token-budgeted PR context in one call: metadata, combined CI/Check Runs
    /// status, changed files, unresolved review threads, and size-capped unified diff.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_pr_context(
        &self,
        Parameters(p): Parameters<GetPrContextParam>,
    ) -> Result<String, ToolError> {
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
        self.seen_heads
            .saw(&repo, p.number, ctx.diff_head_sha.clone());
        to_tool_json(&ctx)
    }

    /// Triage a CI run: failed jobs, steps, annotations, failed tests, runner failures, and error-centered log excerpts.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn triage_ci(
        &self,
        Parameters(p): Parameters<TriageCiParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let mut opts = CiTriageOpts {
            run_id: p.run_id,
            branch: p.branch,
            log_mode: p.log_mode.unwrap_or_default(),
            max_log_bytes_per_job: p.max_log_bytes_per_job,
            max_log_lines_per_job: p.max_log_lines_per_job,
            strip_ansi: p.strip_ansi.unwrap_or(true),
            ..Default::default()
        };
        if let Some(n) = p.max_failed_jobs {
            opts.max_failed_jobs = n;
        }
        let triage = repo.ci_triage(&opts).await.map_err(map_err)?;
        to_tool_json(&triage)
    }

    /// Single-call workspace orientation: local git status, open PR for the current branch,
    /// combined CI status, unresolved review threads, and failing CI triage when CI is red.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_workspace_brief(
        &self,
        Parameters(p): Parameters<WorkspaceBriefParam>,
    ) -> Result<String, ToolError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let mut opts = WorkspaceBriefOpts {
            include_ci_triage: p.include_ci_triage.unwrap_or(true),
            max_log_bytes_per_job: p.max_log_bytes_per_job,
            ..Default::default()
        };
        if let Some(n) = p.max_failed_jobs {
            opts.max_failed_jobs = n;
        }
        let brief = ws.brief(&opts).await.map_err(map_err)?;
        if let Some(ref pr) = brief.pr {
            self.seen_heads.saw_pull(ws.remote(), pr);
        }
        to_tool_json(&brief)
    }

    /// Add a comment to an issue.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn add_issue_comment(
        &self,
        Parameters(p): Parameters<CommentParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comment = repo
            .add_issue_comment(p.number, &p.body)
            .await
            .map_err(map_err)?;
        to_tool_json(&comment)
    }

    /// Update an existing pull / merge request (title, body, state, or base branch).
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn update_pull_request(
        &self,
        Parameters(p): Parameters<UpdatePrParam>,
    ) -> Result<String, ToolError> {
        let state = match p.state.as_deref() {
            Some("open") => Some(IssueState::Open),
            Some("closed") => Some(IssueState::Closed),
            Some(other) => {
                return Err(ToolError::new(format!(
                    "invalid state '{other}' (expected 'open' or 'closed')"
                )));
            }
            None => None,
        };
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let pr = repo
            .update_pull_request(
                p.number,
                &UpdatePullRequest {
                    title: p.title,
                    body: p.body,
                    state,
                    base_branch: p.base_branch,
                },
            )
            .await
            .map_err(map_err)?;
        to_tool_json(&pr)
    }

    /// Post an inline line-level review comment on a pull / merge request diff.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn add_pr_review_comment(
        &self,
        Parameters(p): Parameters<AddPrReviewCommentParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let comment = repo
            .add_pr_review_comment(&CreatePullRequestReviewComment {
                number: p.number,
                body: p.body,
                commit_id: p.commit_id,
                path: p.path,
                line: p.line,
                start_line: p.start_line,
                side: p.side.unwrap_or_default(),
            })
            .await
            .map_err(map_err)?;
        to_tool_json(&comment)
    }

    /// Create a remote pull / merge request directly from a unified diff (no local clone needed).
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn create_pull_request_from_diff(
        &self,
        Parameters(p): Parameters<CreatePrFromDiffParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let pr = repo
            .create_pull_request_from_diff(&CreatePullRequestFromDiff {
                title: p.title,
                body: p.body.unwrap_or_default(),
                base_branch: p.base_branch,
                diff: p.diff,
                head_branch: p.head_branch,
                draft: p.draft.unwrap_or(false),
            })
            .await
            .map_err(map_err)?;
        to_tool_json(&pr)
    }

    /// Create a new remote branch pointing at a base commit SHA or branch.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn create_branch(
        &self,
        Parameters(p): Parameters<CreateBranchParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let branch = repo
            .create_branch(&p.name, &p.base_commit)
            .await
            .map_err(map_err)?;
        to_tool_json(&branch)
    }

    /// Get detailed metadata and stats for a single commit by SHA or ref.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_commit(
        &self,
        Parameters(p): Parameters<GetCommitParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let commit = repo.get_commit(&p.sha).await.map_err(map_err)?;
        to_tool_json(&commit)
    }

    /// Search commit messages within a repository.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn search_commits(
        &self,
        Parameters(p): Parameters<SearchCommitsParam>,
    ) -> Result<String, ToolError> {
        let repo = self.resolve_repo(p.repo.as_deref()).await?;
        let commits = repo
            .search_commits(
                &p.query,
                &SearchCommitsOpts {
                    branch: p.branch,
                    path: p.path,
                    limit: p.limit.or(Some(20)),
                },
            )
            .await
            .map_err(map_err)?;
        to_tool_json(&commits)
    }

    /// Open a remote pull / merge request from the local workspace's current pushed branch.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn create_pr_from_current_branch(
        &self,
        Parameters(p): Parameters<PrFromCurrentBranchParam>,
    ) -> Result<String, ToolError> {
        let ws = self
            .resolve_workspace(p.path.as_deref(), p.remote.as_deref())
            .await?;
        let pr = ws
            .create_pr_from_current_branch(&CreatePrFromCurrentBranch {
                title: p.title,
                body: p.body.unwrap_or_default(),
                base_branch: p.base_branch,
                draft: p.draft.unwrap_or(false),
            })
            .await
            .map_err(map_err)?;
        to_tool_json(&pr)
    }

    /// Fetch profile information for a forge user, organization, or group URL.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn get_owner_user(
        &self,
        Parameters(p): Parameters<OwnerParam>,
    ) -> Result<String, ToolError> {
        let owner = open_owner(&p.owner_url, self.base_opts.clone())
            .map_err(|e| ToolError::new(e.to_string()))?;
        let user = owner.get_user().await.map_err(map_err)?;
        to_tool_json(&user)
    }

    /// List repositories owned by a user, organization, or group URL.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn list_owner_repositories(
        &self,
        Parameters(p): Parameters<ListOwnerReposParam>,
    ) -> Result<String, ToolError> {
        let owner = open_owner(&p.owner_url, self.base_opts.clone())
            .map_err(|e| ToolError::new(e.to_string()))?;
        let repos = owner
            .list_repositories(&ListOwnerReposOpts {
                limit: p.limit.or(Some(30)),
            })
            .await
            .map_err(map_err)?;
        to_tool_json(&repos)
    }

    /// Create a new repository under a user, organization, or group URL.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    pub async fn create_repository(
        &self,
        Parameters(p): Parameters<CreateRepoParam>,
    ) -> Result<String, ToolError> {
        let owner = open_owner(&p.owner_url, self.base_opts.clone())
            .map_err(|e| ToolError::new(e.to_string()))?;
        let repo = owner
            .create_repository(&CreateRepoRequest {
                name: p.name,
                description: p.description.unwrap_or_default(),
                private: p.private.unwrap_or(false),
            })
            .await
            .map_err(map_err)?;
        to_tool_json(&repo)
    }

    /// Poll a CI workflow / pipeline run until it reaches a terminal state, streaming MCP progress
    /// notifications and automatically attaching compact failure triage if the run fails.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    pub async fn watch_workflow_run(
        &self,
        Parameters(p): Parameters<WatchWorkflowRunParam>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, ToolError> {
        self.watch_workflow_run_inner(p, Some(&ctx)).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for GitHarborMcp {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_prompts()
                .build(),
        )
        .with_server_info(Implementation::new("githarbor", env!("CARGO_PKG_VERSION")));
        info.instructions = Some(
            "Unified GitHub, GitLab, and Gitea/Forgejo forge + local git (gix) MCP server. \
             Prefer the composite tools (`get_workspace_brief`, `get_pr_context`, `triage_ci`) \
             and `githarbor://` resources to orient in a single round-trip before calling fine-grained tools."
                .to_string(),
        );
        info
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        Ok(resources::list_static_resources())
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        Ok(resources::list_templates())
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let res = resources::read_uri(self, &request.uri).await?;
        Ok(res.into())
    }

    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, McpError> {
        Ok(prompts::list_all_prompts())
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, McpError> {
        let res = prompts::render_prompt(self, request).await?;
        Ok(res.into())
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

    serve_stdio_with_config(default_repo, opts, McpConfig::default()).await
}

/// Run the GitHarbor MCP server over stdio with pre-built [`ClientOptions`].
pub async fn serve_stdio_with_opts(
    default_repo: Option<String>,
    opts: ClientOptions,
) -> Result<(), Box<dyn std::error::Error>> {
    serve_stdio_with_config(default_repo, opts, McpConfig::default()).await
}

/// Run the GitHarbor MCP server over stdio with explicit [`ClientOptions`] and [`McpConfig`].
pub async fn serve_stdio_with_config(
    default_repo: Option<String>,
    opts: ClientOptions,
    config: McpConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let handler = GitHarborMcp::new_with_config(default_repo, opts, config);
    let service = handler.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}
