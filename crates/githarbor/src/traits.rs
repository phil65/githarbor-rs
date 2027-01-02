use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::error::{Error, Result};
use crate::events::{Changes, EventLog, EventSources, LogPage};
use crate::model::{
    Asset, Branch, Capabilities, CodeSearchResult, Comment, Commit, CommitFiles, CommitStatus,
    CompareResult, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DiffFile, DispatchWorkflow,
    DispatchedRun, FileContent, FileEntry, ForgeKind, GetLatestReleaseOpts, Issue,
    IssueStateFilter, JobAnnotation, Label, LanguageStats, ListCommitsOpts, ListContributorsOpts,
    ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts,
    ListRepoSummariesOpts, ListWorkflowRunsOpts, MergePullRequest, Milestone, PullRequest,
    RateLimit, Reaction, Release, RepoInfo, RepoSummary, Review, ReviewThread, SearchCodeOpts,
    SearchCommitsOpts, SearchIssuesOpts, SubmitReview, Tag, UpdateIssue, UpdatePullRequest,
    UploadReleaseAsset, User, Workflow, WorkflowArtifact, WorkflowJob, WorkflowRun,
};
use crate::repository::Repository;

/// Internal provider trait implemented by each Git hosting forge for a repository.
#[async_trait]
pub trait ForgeRepository: Send + Sync {
    fn forge(&self) -> ForgeKind;
    fn owner(&self) -> &str;
    fn name(&self) -> &str;
    /// Scheme, host and port of the forge's web pages.
    fn web_base_url(&self) -> &str;
    fn capabilities(&self) -> Capabilities;

    async fn get_info(&self) -> Result<RepoInfo>;
    async fn get_owner_user(&self) -> Result<User>;
    async fn get_languages(&self) -> Result<LanguageStats>;
    async fn get_contributors(&self, opts: &ListContributorsOpts) -> Result<Vec<User>>;
    async fn get_rate_limit(&self) -> Result<Option<RateLimit>>;
    async fn get_commit_status(&self, git_ref: &str) -> Result<CommitStatus>;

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
    async fn search_code(
        &self,
        query: &str,
        opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>>;

    async fn get_issue(&self, number: u64) -> Result<Issue>;
    async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>>;
    async fn search_issues(&self, query: &str, opts: &SearchIssuesOpts) -> Result<Vec<Issue>>;
    async fn create_issue(&self, req: &CreateIssue) -> Result<Issue>;
    async fn update_issue(&self, number: u64, req: &UpdateIssue) -> Result<Issue>;
    async fn list_issue_comments(&self, number: u64) -> Result<Vec<Comment>>;
    async fn add_issue_comment(&self, number: u64, body: &str) -> Result<Comment>;
    async fn update_issue_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment>;
    async fn delete_issue_comment(&self, number: u64, comment_id: &str) -> Result<()>;
    async fn list_issue_reactions(&self, number: u64) -> Result<Vec<Reaction>>;
    async fn add_issue_reaction(&self, number: u64, content: &str) -> Result<Reaction>;
    async fn remove_issue_reaction(&self, number: u64, reaction: &str) -> Result<()>;

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest>;
    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>>;
    async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest>;
    async fn update_pull_request(
        &self,
        number: u64,
        req: &UpdatePullRequest,
    ) -> Result<PullRequest>;
    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>>;
    async fn get_pr_diff(&self, number: u64) -> Result<String>;
    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>>;
    async fn add_pr_comment(&self, number: u64, body: &str) -> Result<Comment>;
    async fn update_pr_comment(&self, number: u64, comment_id: &str, body: &str)
    -> Result<Comment>;
    async fn delete_pr_comment(&self, number: u64, comment_id: &str) -> Result<()>;
    async fn list_comment_reactions(
        &self,
        number: u64,
        comment_id: &str,
        is_pr: bool,
    ) -> Result<Vec<Reaction>>;
    async fn add_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        content: &str,
        is_pr: bool,
    ) -> Result<Reaction>;
    async fn remove_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        reaction: &str,
        is_pr: bool,
    ) -> Result<()>;
    async fn list_pr_reactions(&self, number: u64) -> Result<Vec<Reaction>>;
    async fn add_pr_reaction(&self, number: u64, content: &str) -> Result<Reaction>;
    async fn remove_pr_reaction(&self, number: u64, reaction: &str) -> Result<()>;
    async fn list_pr_review_threads(&self, number: u64) -> Result<Vec<ReviewThread>>;
    async fn reply_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        body: &str,
    ) -> Result<Comment>;
    async fn resolve_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        resolved: bool,
    ) -> Result<()>;
    async fn add_pr_review_comment(&self, req: &CreatePullRequestReviewComment) -> Result<Comment>;
    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment>;
    /// Commit that a merge or review would be about now: the tip of the source branch. `None` when
    /// the forge reports none.
    async fn get_pr_head_sha(&self, number: u64) -> Result<Option<String>> {
        Ok(self.get_pull_request(number).await?.head_sha)
    }
    /// Commit that `list_pr_files` and `get_pr_diff` are of, `None` when that is not known. Right
    /// after a push, a forge that computes them in the background may still have the previous head
    /// here.
    async fn get_pr_diff_head_sha(&self, number: u64) -> Result<Option<String>> {
        Ok(self.get_pr_with_diff_head(number).await?.1)
    }
    /// `get_pull_request` and `get_pr_diff_head_sha` together.
    async fn get_pr_with_diff_head(&self, number: u64) -> Result<(PullRequest, Option<String>)> {
        let pull = self.get_pull_request(number).await?;
        let head = pull.head_sha.clone();
        Ok((pull, head))
    }
    async fn merge_pull_request(&self, number: u64, req: &MergePullRequest) -> Result<()>;

    async fn get_release(&self, tag: &str) -> Result<Release>;
    async fn get_latest_release(&self, opts: &GetLatestReleaseOpts) -> Result<Release>;
    async fn list_releases(&self, opts: &ListReleasesOpts) -> Result<Vec<Release>>;
    async fn create_release(&self, req: &CreateRelease) -> Result<Release>;
    async fn upload_release_asset(&self, req: &UploadReleaseAsset) -> Result<Asset>;

    async fn list_workflows(&self) -> Result<Vec<Workflow>>;
    async fn get_workflow(&self, workflow_id: &str) -> Result<Workflow>;
    async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun>;
    async fn list_workflow_runs(&self, opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>>;
    async fn list_workflow_jobs(&self, run_id: &str) -> Result<Vec<WorkflowJob>>;
    async fn get_job_logs(&self, job_id: &str) -> Result<String>;
    async fn list_job_annotations(&self, _job_id: &str) -> Result<Vec<JobAnnotation>> {
        Err(Error::NotSupported {
            feature: "job_annotations",
            forge: self.forge(),
        })
    }
    async fn dispatch_workflow(&self, req: &DispatchWorkflow) -> Result<DispatchedRun>;
    async fn rerun_workflow_run(&self, run_id: &str, failed_only: bool) -> Result<()>;
    async fn cancel_workflow_run(&self, run_id: &str) -> Result<()>;
    async fn list_workflow_artifacts(&self, run_id: &str) -> Result<Vec<WorkflowArtifact>>;
    async fn download_workflow_artifact(&self, artifact_id: &str) -> Result<Vec<u8>>;

    /// Lists the forge can give the changes of, for `Repository::poll_events`.
    fn event_sources(&self) -> EventSources {
        EventSources::default()
    }
    /// Pull requests in any state changed at or after `since`, newest change first. May have older
    /// ones too. Stops reading pages once there are `max`.
    async fn changed_pull_requests(
        &self,
        _since: Option<DateTime<Utc>>,
        _max: usize,
    ) -> Result<Changes<PullRequest>> {
        Err(Error::NotSupported {
            feature: "events",
            forge: self.forge(),
        })
    }
    /// CI runs changed at or after `since`, like `changed_pull_requests`. Where the forge sorts
    /// them by age only, those created since then (`complete: false`), and of the `older` ones those
    /// that it can tell are running or were started again.
    async fn changed_workflow_runs(
        &self,
        _since: Option<DateTime<Utc>>,
        _max: usize,
    ) -> Result<Changes<WorkflowRun>> {
        Err(Error::NotSupported {
            feature: "events",
            forge: self.forge(),
        })
    }
    /// Entries of a log at or after `since`. May have older ones too. At the `start` all is of the
    /// past: it only has to have the newest entry, and all others of the same time.
    async fn event_log(
        &self,
        _log: EventLog,
        _since: Option<DateTime<Utc>>,
        _start: bool,
    ) -> Result<LogPage> {
        Err(Error::NotSupported {
            feature: "events",
            forge: self.forge(),
        })
    }
    /// Submitted reviews of a pull request. `submitted_at` says when others could see it.
    async fn list_pr_reviews(&self, _number: u64) -> Result<Vec<Review>> {
        Err(Error::NotSupported {
            feature: "events",
            forge: self.forge(),
        })
    }

    async fn list_labels(&self) -> Result<Vec<Label>>;
    async fn create_label(&self, req: &CreateLabel) -> Result<Label>;
    async fn delete_label(&self, name: &str) -> Result<()>;
    async fn list_milestones(&self, state: IssueStateFilter) -> Result<Vec<Milestone>>;
    async fn create_milestone(&self, req: &CreateMilestone) -> Result<Milestone>;

    /// Raw escape hatch for forge-specific endpoints reusing auth, retries, and base URL.
    async fn request_json(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value>;

    /// Change several files in one commit. [`Repository::commit_files`] has checked the request.
    async fn commit_files(&self, _req: &CommitFiles) -> Result<Commit> {
        Err(Error::NotSupported {
            feature: "commit_files",
            forge: self.forge(),
        })
    }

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

    /// Open a repository handle sharing this owner's HTTP client, auth, and ETag cache.
    fn open_repository(&self, owner: &str, name: &str) -> Result<Repository>;

    async fn get_user(&self) -> Result<User>;
    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>>;
    async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo>;
    async fn delete_repository(&self, name: &str) -> Result<()>;

    /// Fetch batched dashboard summaries across this owner's repositories.
    ///
    /// GraphQL-capable forges (GitHub, GitLab) override this with batched queries; REST-only
    /// forges inherit the bounded-concurrency, dirty-gated default implementation.
    async fn list_repository_summaries(
        &self,
        opts: &ListRepoSummariesOpts,
    ) -> Result<Vec<RepoSummary>> {
        crate::owner::default_list_repository_summaries(self, opts).await
    }
}
