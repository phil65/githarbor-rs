use async_trait::async_trait;

use crate::error::Result;
use crate::model::{
    Branch, Capabilities, Comment, Commit, CompareResult, CreateIssue, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRepoRequest, FileContent, FileEntry, ForgeKind,
    GetLatestReleaseOpts, Issue, LanguageStats, ListCommitsOpts, ListContributorsOpts,
    ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts, PullRequest,
    RateLimit, Release, RepoInfo, SearchCommitsOpts, Tag, User, Workflow, WorkflowRun,
};

/// Internal provider trait implemented by each Git hosting forge for a repository.
#[async_trait]
pub trait ForgeRepository: Send + Sync {
    fn forge(&self) -> ForgeKind;
    fn owner(&self) -> &str;
    fn name(&self) -> &str;
    fn capabilities(&self) -> Capabilities;

    async fn get_info(&self) -> Result<RepoInfo>;
    async fn get_owner_user(&self) -> Result<User>;
    async fn get_languages(&self) -> Result<LanguageStats>;
    async fn get_contributors(&self, opts: &ListContributorsOpts) -> Result<Vec<User>>;
    async fn get_rate_limit(&self) -> Result<Option<RateLimit>>;

    async fn get_branch(&self, name: &str) -> Result<Branch>;
    async fn list_branches(&self) -> Result<Vec<Branch>>;
    async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch>;
    async fn compare_branches(&self, base: &str, head: &str) -> Result<CompareResult>;

    async fn get_tag(&self, name: &str) -> Result<Tag>;
    async fn list_tags(&self) -> Result<Vec<Tag>>;

    async fn get_commit(&self, sha: &str) -> Result<Commit>;
    async fn list_commits(&self, opts: &ListCommitsOpts) -> Result<Vec<Commit>>;
    async fn search_commits(&self, query: &str, opts: &SearchCommitsOpts) -> Result<Vec<Commit>>;

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent>;
    async fn list_tree(
        &self,
        path: &str,
        git_ref: Option<&str>,
        recursive: bool,
    ) -> Result<Vec<FileEntry>>;

    async fn get_issue(&self, number: u64) -> Result<Issue>;
    async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>>;
    async fn create_issue(&self, req: &CreateIssue) -> Result<Issue>;
    async fn add_issue_comment(&self, number: u64, body: &str) -> Result<Comment>;

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest>;
    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>>;
    async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest>;
    async fn add_pr_comment(&self, number: u64, body: &str) -> Result<Comment>;
    async fn add_pr_review_comment(&self, req: &CreatePullRequestReviewComment) -> Result<Comment>;

    async fn get_release(&self, tag: &str) -> Result<Release>;
    async fn get_latest_release(&self, opts: &GetLatestReleaseOpts) -> Result<Release>;
    async fn list_releases(&self, opts: &ListReleasesOpts) -> Result<Vec<Release>>;

    async fn list_workflows(&self) -> Result<Vec<Workflow>>;
    async fn get_workflow(&self, workflow_id: &str) -> Result<Workflow>;
    async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun>;

    /// Create or update a file on a branch (used by `create_pull_request_from_diff`).
    async fn upsert_file(
        &self,
        path: &str,
        branch: &str,
        content: &[u8],
        message: &str,
        existing_sha: Option<&str>,
    ) -> Result<()>;

    /// Delete a file on a branch (used by `create_pull_request_from_diff`).
    async fn delete_file(
        &self,
        path: &str,
        branch: &str,
        message: &str,
        existing_sha: Option<&str>,
    ) -> Result<()>;
}

/// Internal provider trait implemented by each Git hosting forge for a user / org / group.
#[async_trait]
pub trait ForgeOwner: Send + Sync {
    fn forge(&self) -> ForgeKind;
    fn name(&self) -> &str;

    async fn get_user(&self) -> Result<User>;
    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>>;
    async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo>;
    async fn delete_repository(&self, name: &str) -> Result<()>;
}
