#[macro_use]
mod output;
mod commands;
pub mod mcp;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::time::Duration;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;
use githarbor::{
    CiLogMode, ClientOptions, ForgeKind, IssueStateFilter, MergeMethod, PullRequestStateFilter,
    Repository, ReviewEvent, open_auto,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliLogMode {
    Error,
    Tail,
}

impl From<CliLogMode> for CiLogMode {
    fn from(mode: CliLogMode) -> Self {
        match mode {
            CliLogMode::Error => CiLogMode::Error,
            CliLogMode::Tail => CiLogMode::Tail,
        }
    }
}

pub use output::report;

#[derive(Parser)]
#[command(
    name = "githarbor",
    version,
    about = "Unified CLI and MCP server for GitHub, GitLab, and Gitea/Forgejo repositories"
)]
pub struct Cli {
    /// API access token (overrides environment variable).
    #[arg(long, global = true)]
    pub token: Option<String>,

    /// Explicit forge override for self-hosted hosts (github, gitlab, gitea, gitly, gitcafe,
    /// azure-devops, cursor-origin, tanstack-source, bitbucket).
    #[arg(long, global = true)]
    pub forge: Option<ForgeKind>,

    /// Custom API base URL (for self-hosted instances or testing).
    #[arg(long, global = true)]
    pub base_url: Option<String>,

    /// Disable automatic token discovery from gh / glab / tea / src CLI config files.
    #[arg(long, global = true)]
    pub no_cli_credentials: bool,

    /// HTTP request timeout in seconds (default: 30).
    #[arg(long, global = true)]
    pub http_timeout: Option<u64>,

    /// Maximum retries for transient HTTP errors on GET/HEAD requests (default: 3).
    #[arg(long, global = true)]
    pub max_retries: Option<u32>,

    /// Emit JSON output.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

impl std::fmt::Debug for Cli {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cli")
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .field("forge", &self.forge)
            .field("base_url", &self.base_url)
            .field("no_cli_credentials", &self.no_cli_credentials)
            .field("http_timeout", &self.http_timeout)
            .field("max_retries", &self.max_retries)
            .field("json", &self.json)
            .field("command", &self.command)
            .finish()
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Show repository metadata.
    Info {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// List branches.
    Branches {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// List tags.
    Tags {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// List commits.
    Commits {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        author: Option<String>,
        #[arg(long)]
        path: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Compare two branches or commits.
    Compare {
        base: String,
        head: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List issues.
    Issues {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long, default_value = "open")]
        state: IssueStateFilter,
        #[arg(long = "label")]
        labels: Vec<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Search issues within a repository.
    SearchIssues {
        query: String,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long)]
        state: Option<IssueStateFilter>,
        #[arg(long = "label")]
        labels: Vec<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Search code within a repository.
    SearchCode {
        query: String,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
        #[arg(long)]
        path: Option<String>,
        #[arg(long = "ext")]
        extension: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Upload a local file as an asset on an existing release.
    UploadAsset {
        tag: String,
        file: PathBuf,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        content_type: Option<String>,
    },
    /// List pull / merge requests.
    Prs {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long, default_value = "open")]
        state: PullRequestStateFilter,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// List releases (or show the latest release).
    Releases {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long)]
        latest: bool,
        #[arg(long)]
        drafts: bool,
        #[arg(long)]
        prereleases: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show repository language statistics.
    Languages {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// Fetch and print a file from the repository.
    File {
        path: String,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
    },
    /// List files in a repository tree.
    Tree {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long, default_value = "")]
        path: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
        #[arg(long)]
        recursive: bool,
    },
    /// Download a file or directory to disk.
    Download {
        path: String,
        dest: PathBuf,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
        #[arg(long)]
        recursive: bool,
    },
    /// Show current API rate limit.
    RateLimit {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// Show combined CI / commit status for a git ref or SHA.
    Status {
        git_ref: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Print the raw unified diff of a pull / merge request.
    PrDiff {
        number: u64,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List changed files in a pull / merge request.
    PrFiles {
        number: u64,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List comments on an issue or pull / merge request.
    Comments {
        number: u64,
        /// Target a pull / merge request instead of an issue (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Add a comment to an issue or pull / merge request.
    Comment {
        number: u64,
        body: String,
        /// Target a pull / merge request instead of an issue (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Edit an existing comment on an issue or pull / merge request.
    EditComment {
        number: u64,
        comment_id: String,
        body: String,
        /// Target a pull / merge request comment (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Delete an existing comment on an issue or pull / merge request.
    DeleteComment {
        number: u64,
        comment_id: String,
        /// Target a pull / merge request comment (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List emoji reactions on a specific comment.
    CommentReactions {
        number: u64,
        comment_id: String,
        /// Target a pull / merge request comment (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Add an emoji reaction to a specific comment.
    ReactComment {
        number: u64,
        comment_id: String,
        content: String,
        /// Target a pull / merge request comment (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Remove an emoji reaction from a specific comment.
    UnreactComment {
        number: u64,
        comment_id: String,
        reaction: String,
        /// Target a pull / merge request comment (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List line-level code review threads on a pull / merge request.
    PrThreads {
        number: u64,
        /// Only show unresolved review threads.
        #[arg(long)]
        unresolved_only: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Reply to a pull / merge request review thread.
    ReplyThread {
        number: u64,
        thread_id: String,
        body: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Resolve (or reopen with --unresolve) a pull / merge request review thread.
    ResolveThread {
        number: u64,
        thread_id: String,
        /// Reopen / unresolve the thread instead of resolving it.
        #[arg(long)]
        unresolve: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Create a new issue.
    CreateIssue {
        title: String,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(long = "label")]
        labels: Vec<String>,
        #[arg(long = "assignee")]
        assignees: Vec<String>,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Update an existing issue (title, body, state, labels, or assignees).
    UpdateIssue {
        number: u64,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        body: Option<String>,
        /// New state: `open` or `closed`.
        #[arg(long)]
        state: Option<String>,
        #[arg(long = "label")]
        labels: Option<Vec<String>>,
        #[arg(long = "assignee")]
        assignees: Option<Vec<String>>,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Create a new pull / merge request.
    CreatePr {
        title: String,
        #[arg(long)]
        head: String,
        #[arg(long)]
        base: String,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(long)]
        draft: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Update an existing pull / merge request.
    UpdatePr {
        number: u64,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        body: Option<String>,
        /// New state: `open` or `closed`.
        #[arg(long)]
        state: Option<String>,
        #[arg(long)]
        base: Option<String>,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Submit a review on a pull / merge request (`approve`, `request_changes`, `comment`).
    ReviewPr {
        number: u64,
        event: ReviewEvent,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(long, default_value = ".")]
        repo: String,
        /// Refuse when the PR's head is not this commit (full SHA or at least 7 characters).
        #[arg(long)]
        expected_head_sha: Option<String>,
        /// JSON file with line comments, `-` for stdin:
        /// `[{"path", "line", "body", "start_line"?, "side"?: "new"|"old"}]`.
        #[arg(long, value_name = "FILE")]
        comments: Option<String>,
    },
    /// Create a new release for a tag.
    CreateRelease {
        tag: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        draft: bool,
        #[arg(long)]
        prerelease: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    #[command(flatten)]
    WorkspaceCi(WorkspaceCiCommand),
    #[command(flatten)]
    Composite(CompositeCommand),
    #[command(flatten)]
    Meta(MetaCommand),
}

#[derive(Debug, Subcommand)]
pub enum WorkspaceCiCommand {
    /// Poll a CI/CD workflow run until it reaches a terminal state (defaults to the latest run).
    WatchRun {
        /// Workflow/pipeline run ID (omit to watch the latest run).
        run_id: Option<String>,
        /// Poll interval in seconds.
        #[arg(long, default_value_t = 5)]
        interval: u64,
        /// Maximum seconds to wait before timing out.
        #[arg(long, default_value_t = 1800)]
        timeout: u64,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Generate shell completion scripts (`bash`, `zsh`, `fish`, `elvish`, `powershell`).
    Completions { shell: Shell },
    /// Merge a pull / merge request.
    MergePr {
        number: u64,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long, default_value = "merge")]
        method: MergeMethod,
        #[arg(long)]
        delete_branch: bool,
        /// Refuse when the PR's head is not this commit (full SHA or at least 7 characters).
        #[arg(long)]
        expected_head_sha: Option<String>,
    },
    /// Raw authenticated REST escape hatch against the forge API base URL.
    Api {
        path: String,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long, default_value = "GET")]
        method: String,
        #[arg(long)]
        body: Option<String>,
    },
    /// Show local Git workspace status paired with its remote forge.
    WsStatus {
        #[arg(default_value = ".")]
        path: String,
        #[arg(long)]
        remote: Option<String>,
    },
    /// Print a pure-Rust unified diff of local workspace changes (or against a base ref).
    WsDiff {
        #[arg(default_value = ".")]
        path: String,
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        untracked: bool,
        #[arg(long)]
        remote: Option<String>,
    },
    /// Find the open remote pull / merge request for the current local branch.
    CurrentPr {
        #[arg(default_value = ".")]
        path: String,
        #[arg(long)]
        remote: Option<String>,
    },
    /// Turn uncommitted local workspace edits directly into a remote pull / merge request.
    PrFromLocal {
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(default_value = ".")]
        path: String,
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        head: Option<String>,
        #[arg(long)]
        draft: bool,
        #[arg(long)]
        untracked: bool,
        #[arg(long)]
        remote: Option<String>,
    },
    /// List CI/CD workflow or pipeline runs.
    WorkflowRuns {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long)]
        workflow: Option<String>,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// List jobs for a CI/CD workflow or pipeline run.
    WorkflowJobs {
        run_id: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Print raw plain-text logs for a CI/CD job.
    JobLogs {
        job_id: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List diagnostic annotations for a CI/CD job (GitHub).
    JobAnnotations {
        job_id: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Trigger a manual CI/CD workflow dispatch / pipeline run.
    DispatchWorkflow {
        workflow_id: String,
        #[arg(long = "ref", default_value = "main")]
        git_ref: String,
        #[arg(long, default_value = ".")]
        repo: String,
        /// Key=value workflow inputs (repeatable).
        #[arg(long = "input")]
        inputs: Vec<String>,
    },
    /// Rerun a CI/CD workflow or pipeline run.
    RerunWorkflow {
        run_id: String,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long)]
        failed_only: bool,
    },
    /// Cancel an active CI/CD workflow or pipeline run.
    CancelWorkflow {
        run_id: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List downloadable build / CI artifacts for a workflow or pipeline run.
    WorkflowArtifacts {
        run_id: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Download a workflow / pipeline artifact archive to disk.
    DownloadArtifact {
        artifact_id: String,
        dest: PathBuf,
        #[arg(long, default_value = ".")]
        repo: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum CompositeCommand {
    /// Gather full PR context (metadata, CI status, changed files, review threads, trimmed diff) in one call.
    PrContext {
        /// Pull / merge request number.
        number: u64,
        /// Omit the unified diff payload.
        #[arg(long)]
        no_diff: bool,
        /// Maximum diff size in bytes (default: 65536).
        #[arg(long)]
        max_diff_bytes: Option<usize>,
        /// Include resolved review threads as well as unresolved ones.
        #[arg(long)]
        all_threads: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Triage a workflow / pipeline run: failed jobs, annotations, failed tests, and error excerpts.
    CiTriage {
        /// Workflow / pipeline run ID (omit to inspect the latest run).
        run_id: Option<String>,
        /// Branch filter when `run_id` is omitted.
        #[arg(long)]
        branch: Option<String>,
        /// Log slicing mode: `error` (default: 50 lines / 8 KiB around the failure) or `tail` (200 lines / 16 KiB).
        #[arg(long, value_enum, default_value_t = CliLogMode::Error)]
        log_mode: CliLogMode,
        /// Maximum failing jobs whose logs are fetched (default: 5).
        #[arg(long)]
        max_jobs: Option<usize>,
        /// Override byte limit per failing job log (default: 8192 in error mode, 16384 in tail mode).
        #[arg(long)]
        max_log_bytes: Option<usize>,
        /// Override line limit per failing job log (default: 50 in error mode, 200 in tail mode).
        #[arg(long)]
        max_log_lines: Option<usize>,
        /// Preserve raw ANSI escape sequences in job logs.
        #[arg(long)]
        keep_ansi: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Single-call workspace briefing: local git status, open PR, CI status, unresolved threads, and failing CI triage.
    Brief {
        /// Local checkout path (defaults to ".").
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Optional remote name (defaults to "origin").
        #[arg(long)]
        remote: Option<String>,
        /// Skip fetching failing job logs even if CI is red.
        #[arg(long)]
        no_ci_triage: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum MetaCommand {
    /// List repository labels.
    Labels {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// Create a repository label.
    CreateLabel {
        name: String,
        color: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Delete a repository label by name.
    DeleteLabel {
        name: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List repository milestones.
    Milestones {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long, default_value = "open")]
        state: IssueStateFilter,
    },
    /// Create a repository milestone.
    CreateMilestone {
        title: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List emoji reactions on an issue or pull / merge request.
    Reactions {
        /// Issue or pull/merge request number.
        number: u64,
        /// Target a pull / merge request instead of an issue (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Add an emoji reaction (e.g. +1, -1, heart, hooray, rocket, eyes) to an issue or PR.
    React {
        /// Issue or pull/merge request number.
        number: u64,
        /// Reaction content (`+1`, `-1`, `laugh`, `confused`, `heart`, `hooray`, `rocket`, `eyes`, ...).
        content: String,
        /// Target a pull / merge request instead of an issue (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Remove an emoji reaction (by emoji name or reaction ID) from an issue or PR.
    Unreact {
        /// Issue or pull/merge request number.
        number: u64,
        /// Reaction content (e.g. `+1`) or numeric reaction ID.
        reaction: String,
        /// Target a pull / merge request instead of an issue (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Run the stdio MCP server.
    Mcp {
        /// Optional default repository URL or local checkout path.
        #[arg(long)]
        repo: Option<String>,
        /// Expose only read-only tools (blocks all write and destructive operations).
        #[arg(long)]
        read_only: bool,
        /// Restrict exposed tools to a focused preset (`full`, `core`, `ci`, `review`, `workspace`).
        #[arg(long, value_enum, default_value_t = mcp::McpToolset::Full)]
        toolset: mcp::McpToolset,
    },
}

pub(crate) fn build_opts(cli: &Cli) -> ClientOptions {
    let mut opts = ClientOptions::default().with_cli_credentials(!cli.no_cli_credentials);
    if let Some(ref t) = cli.token {
        opts = opts.with_token(t.clone());
    }
    if let Some(f) = cli.forge {
        opts = opts.with_forge(f);
    }
    if let Some(ref b) = cli.base_url {
        opts = opts.with_base_url(b.clone());
    }
    if let Some(secs) = cli.http_timeout {
        opts = opts.with_timeout(Duration::from_secs(secs.max(1)));
    }
    if let Some(retries) = cli.max_retries {
        opts = opts.with_max_retries(retries);
    }
    opts
}

pub(crate) async fn open_repo(target: &str, cli: &Cli) -> githarbor::Result<Repository> {
    open_auto(target, build_opts(cli)).await
}

pub(crate) fn is_failed_run(status: &str, conclusion: Option<&str>) -> bool {
    let failed_word = |s: &str| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "failure"
                | "failed"
                | "timed_out"
                | "cancelled"
                | "canceled"
                | "action_required"
                | "startup_failure"
        )
    };
    failed_word(status) || conclusion.is_some_and(failed_word)
}

pub(crate) fn print_json<T: serde::Serialize>(val: &T) -> Result<(), Box<dyn std::error::Error>> {
    println!("{}", serde_json::to_string_pretty(val)?);
    Ok(())
}

#[inline(never)]
fn print_completions(shell: Shell) {
    let mut cmd = Cli::command();
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut cmd, "githarbor", &mut script);
    print!("{}", String::from_utf8_lossy(&script));
}

/// `3` when a pull request's head was not the expected one, so that a script can tell that it only
/// has to read again; `1` for any other error.
pub fn exit_code(error: &(dyn std::error::Error + 'static)) -> i32 {
    match error.downcast_ref() {
        Some(githarbor::Error::HeadMoved { .. }) => 3,
        _ => 1,
    }
}

pub async fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    if let Command::WorkspaceCi(WorkspaceCiCommand::Completions { shell }) = cli.command {
        print_completions(shell);
        return Ok(());
    }
    if Box::pin(commands::repo::run_repo_commands(&cli)).await? {
        return Ok(());
    }
    if Box::pin(commands::mutations::run_comment_and_mutation_commands(&cli)).await? {
        return Ok(());
    }
    if Box::pin(commands::workspace_ci::run_workspace_and_ci_commands(&cli)).await? {
        return Ok(());
    }
    if Box::pin(commands::composite::run_composite_commands(&cli)).await? {
        return Ok(());
    }
    Box::pin(commands::meta::run_meta_and_server_commands(&cli)).await
}
