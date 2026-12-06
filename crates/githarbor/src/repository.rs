use std::path::Path;
use std::sync::Arc;

use crate::error::Result;
use crate::model::{
    Branch, Capabilities, Comment, Commit, CommitStatus, CompareResult, CreateIssue,
    CreatePullRequest, CreatePullRequestFromDiff, CreatePullRequestReviewComment, CreateRelease,
    DiffFile, DownloadOpts, FileContent, FileEntry, FileKind, ForgeKind, GetLatestReleaseOpts,
    Issue, LanguageStats, ListCommitsOpts, ListContributorsOpts, ListIssuesOpts,
    ListPullRequestsOpts, ListReleasesOpts, MergePullRequest, PullRequest, RateLimit, Release,
    RepoInfo, SearchCommitsOpts, SubmitReview, Tag, UpdateIssue, UpdatePullRequest, User, Workflow,
    WorkflowRun,
};
use crate::traits::ForgeRepository;

/// Unified handle to a remote Git repository across GitHub, GitLab, and Gitea/Forgejo.
///
/// Cheap to clone (`Arc`-backed) and `Send + Sync`.
#[derive(Clone)]
pub struct Repository {
    inner: Arc<dyn ForgeRepository>,
}

impl std::fmt::Debug for Repository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Repository")
            .field("forge", &self.forge())
            .field("owner", &self.owner())
            .field("name", &self.name())
            .finish()
    }
}

impl Repository {
    pub fn new(inner: Arc<dyn ForgeRepository>) -> Self {
        Self { inner }
    }

    pub fn forge(&self) -> ForgeKind {
        self.inner.forge()
    }

    pub fn owner(&self) -> &str {
        self.inner.owner()
    }

    pub fn name(&self) -> &str {
        self.inner.name()
    }

    pub fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    pub async fn get_info(&self) -> Result<RepoInfo> {
        self.inner.get_info().await
    }

    pub async fn get_owner_user(&self) -> Result<User> {
        self.inner.get_owner_user().await
    }

    pub async fn get_languages(&self) -> Result<LanguageStats> {
        self.inner.get_languages().await
    }

    pub async fn get_contributors(&self, opts: &ListContributorsOpts) -> Result<Vec<User>> {
        self.inner.get_contributors(opts).await
    }

    pub async fn get_rate_limit(&self) -> Result<Option<RateLimit>> {
        self.inner.get_rate_limit().await
    }

    pub async fn get_commit_status(&self, git_ref: &str) -> Result<CommitStatus> {
        self.inner.get_commit_status(git_ref).await
    }

    pub async fn get_branch(&self, name: &str) -> Result<Branch> {
        self.inner.get_branch(name).await
    }

    pub async fn list_branches(&self) -> Result<Vec<Branch>> {
        self.inner.list_branches().await
    }

    pub async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch> {
        self.inner.create_branch(name, base_commit).await
    }

    pub async fn compare_branches(&self, base: &str, head: &str) -> Result<CompareResult> {
        self.inner.compare_branches(base, head).await
    }

    pub async fn get_tag(&self, name: &str) -> Result<Tag> {
        self.inner.get_tag(name).await
    }

    pub async fn list_tags(&self) -> Result<Vec<Tag>> {
        self.inner.list_tags().await
    }

    pub async fn get_commit(&self, sha: &str) -> Result<Commit> {
        self.inner.get_commit(sha).await
    }

    pub async fn list_commits(&self, opts: &ListCommitsOpts) -> Result<Vec<Commit>> {
        self.inner.list_commits(opts).await
    }

    pub async fn search_commits(
        &self,
        query: &str,
        opts: &SearchCommitsOpts,
    ) -> Result<Vec<Commit>> {
        self.inner.search_commits(query, opts).await
    }

    pub async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        self.inner.get_file(path, git_ref).await
    }

    pub async fn list_tree(
        &self,
        path: &str,
        git_ref: Option<&str>,
        recursive: bool,
    ) -> Result<Vec<FileEntry>> {
        self.inner.list_tree(path, git_ref, recursive).await
    }

    /// Download a single file or directory from the repository to a local destination path.
    pub async fn download(
        &self,
        repo_path: &str,
        destination: impl AsRef<Path>,
        opts: &DownloadOpts,
    ) -> Result<Vec<std::path::PathBuf>> {
        let dest = destination.as_ref();
        let git_ref = opts.git_ref.as_deref();
        let trimmed = repo_path.trim_matches('/');

        if !opts.recursive {
            let content = self.get_file(trimmed, git_ref).await?;
            let target_file = if dest.is_dir() {
                let fname = Path::new(trimmed).file_name().unwrap_or_default();
                dest.join(fname)
            } else {
                dest.to_path_buf()
            };
            if let Some(parent) = target_file.parent()
                && !parent.as_os_str().is_empty()
            {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&target_file, &content.bytes).await?;
            return Ok(vec![target_file]);
        }

        let entries = self.list_tree(trimmed, git_ref, true).await?;
        let mut written = Vec::new();
        for entry in entries {
            if entry.kind != FileKind::File {
                continue;
            }
            let rel = if trimmed.is_empty() {
                entry.path.as_str()
            } else {
                entry
                    .path
                    .strip_prefix(trimmed)
                    .map(|s| s.trim_start_matches('/'))
                    .unwrap_or(entry.path.as_str())
            };
            let out_path = dest.join(rel);
            if let Some(parent) = out_path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let content = self.get_file(&entry.path, git_ref).await?;
            tokio::fs::write(&out_path, &content.bytes).await?;
            written.push(out_path);
        }
        Ok(written)
    }

    pub async fn get_issue(&self, number: u64) -> Result<Issue> {
        self.inner.get_issue(number).await
    }

    pub async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        self.inner.list_issues(opts).await
    }

    pub async fn create_issue(&self, req: &CreateIssue) -> Result<Issue> {
        self.inner.create_issue(req).await
    }

    pub async fn update_issue(&self, number: u64, req: &UpdateIssue) -> Result<Issue> {
        self.inner.update_issue(number, req).await
    }

    pub async fn list_issue_comments(&self, number: u64) -> Result<Vec<Comment>> {
        self.inner.list_issue_comments(number).await
    }

    pub async fn add_issue_comment(&self, number: u64, body: &str) -> Result<Comment> {
        self.inner.add_issue_comment(number, body).await
    }

    pub async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        self.inner.get_pull_request(number).await
    }

    pub async fn list_pull_requests(
        &self,
        opts: &ListPullRequestsOpts,
    ) -> Result<Vec<PullRequest>> {
        self.inner.list_pull_requests(opts).await
    }

    pub async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest> {
        self.inner.create_pull_request(req).await
    }

    pub async fn update_pull_request(
        &self,
        number: u64,
        req: &UpdatePullRequest,
    ) -> Result<PullRequest> {
        self.inner.update_pull_request(number, req).await
    }

    pub async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        self.inner.list_pr_files(number).await
    }

    pub async fn get_pr_diff(&self, number: u64) -> Result<String> {
        self.inner.get_pr_diff(number).await
    }

    pub async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        self.inner.list_pr_comments(number).await
    }

    pub async fn add_pr_comment(&self, number: u64, body: &str) -> Result<Comment> {
        self.inner.add_pr_comment(number, body).await
    }

    pub async fn add_pr_review_comment(
        &self,
        req: &CreatePullRequestReviewComment,
    ) -> Result<Comment> {
        self.inner.add_pr_review_comment(req).await
    }

    pub async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        self.inner.submit_pr_review(number, req).await
    }

    pub async fn merge_pull_request(&self, number: u64, req: &MergePullRequest) -> Result<()> {
        self.inner.merge_pull_request(number, req).await
    }

    /// Create a pull / merge request from a unified diff string across any supported forge.
    #[cfg(feature = "diff")]
    pub async fn create_pull_request_from_diff(
        &self,
        req: &CreatePullRequestFromDiff,
    ) -> Result<PullRequest> {
        crate::diff::create_pr_from_diff(self.inner.as_ref(), req).await
    }

    #[cfg(not(feature = "diff"))]
    pub async fn create_pull_request_from_diff(
        &self,
        _req: &CreatePullRequestFromDiff,
    ) -> Result<PullRequest> {
        Err(crate::error::Error::NotSupported {
            feature: "create_pull_request_from_diff (enable `diff` feature)",
            forge: self.forge(),
        })
    }

    pub async fn get_release(&self, tag: &str) -> Result<Release> {
        self.inner.get_release(tag).await
    }

    pub async fn get_latest_release(&self, opts: &GetLatestReleaseOpts) -> Result<Release> {
        self.inner.get_latest_release(opts).await
    }

    pub async fn list_releases(&self, opts: &ListReleasesOpts) -> Result<Vec<Release>> {
        self.inner.list_releases(opts).await
    }

    pub async fn create_release(&self, req: &CreateRelease) -> Result<Release> {
        self.inner.create_release(req).await
    }

    pub async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        self.inner.list_workflows().await
    }

    pub async fn get_workflow(&self, workflow_id: &str) -> Result<Workflow> {
        self.inner.get_workflow(workflow_id).await
    }

    pub async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun> {
        self.inner.get_workflow_run(run_id).await
    }

    /// Raw escape hatch: send an authenticated request against this forge's REST API base URL.
    pub async fn request_json(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value> {
        self.inner.request_json(method, path, body).await
    }
}
