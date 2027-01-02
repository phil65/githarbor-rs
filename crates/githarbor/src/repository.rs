use std::path::Path;
use std::sync::Arc;

use crate::error::{Error, Result};
use crate::model::{
    Asset, Branch, Capabilities, CodeSearchResult, Comment, Commit, CommitFiles, CommitStatus,
    CompareResult, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestFromDiff, CreatePullRequestReviewComment, CreateRelease, DiffFile,
    DispatchWorkflow, DispatchedRun, DownloadOpts, FileContent, FileEntry, FileKind, ForgeKind,
    GetLatestReleaseOpts, Issue, IssueStateFilter, JobAnnotation, Label, LanguageStats,
    ListCommitsOpts, ListContributorsOpts, ListIssuesOpts, ListPullRequestsOpts, ListReleasesOpts,
    ListWorkflowRunsOpts, MergePullRequest, Milestone, PullRequest, RateLimit, Reaction, Release,
    RepoInfo, ReviewThread, SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts, SubmitReview, Tag,
    UpdateIssue, UpdatePullRequest, UploadReleaseAsset, User, Workflow, WorkflowArtifact,
    WorkflowJob, WorkflowRun,
};
use crate::paths::inside;
use crate::review::check_comments;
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

    pub(crate) fn provider(&self) -> &dyn ForgeRepository {
        self.inner.as_ref()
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

    /// Address of the forge's web pages (`https://github.com`), which tells two self-hosted forges
    /// of the same kind apart.
    pub fn web_base_url(&self) -> &str {
        self.inner.web_base_url()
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
        self.inner.get_file(&inside(path)?, git_ref).await
    }

    pub async fn list_tree(
        &self,
        path: &str,
        git_ref: Option<&str>,
        recursive: bool,
    ) -> Result<Vec<FileEntry>> {
        self.inner
            .list_tree(&inside(path)?, git_ref, recursive)
            .await
    }

    pub async fn search_code(
        &self,
        query: &str,
        opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>> {
        self.inner.search_code(query, opts).await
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
        let trimmed = inside(repo_path)?;
        let trimmed = trimmed.as_str();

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
        let prefix_with_slash = if trimmed.is_empty() {
            String::new()
        } else {
            format!("{trimmed}/")
        };
        for entry in entries {
            if entry.kind != FileKind::File {
                continue;
            }
            let rel = if trimmed.is_empty() {
                entry.path.as_str()
            } else if entry.path == trimmed {
                Path::new(trimmed)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(entry.path.as_str())
            } else if let Some(rest) = entry.path.strip_prefix(&prefix_with_slash) {
                rest
            } else {
                continue;
            };
            let rel_path = Path::new(rel);
            let is_safe = !rel.is_empty()
                && rel_path
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)));
            if !is_safe {
                return Err(Error::Validation(format!(
                    "refusing unsafe remote path during download: '{}'",
                    entry.path
                )));
            }
            let out_path = dest.join(rel_path);
            if let Some(parent) = out_path.parent()
                && !parent.as_os_str().is_empty()
            {
                tokio::fs::create_dir_all(parent).await?;
            }
            let content = self.get_file(&entry.path, git_ref).await?;
            tokio::fs::write(&out_path, &content.bytes).await?;
            written.push(out_path);
        }
        Ok(written)
    }

    /// Write and delete several files of a branch in one commit (GitHub, GitLab, Gitea / Forgejo),
    /// which is returned.
    ///
    /// All changes are made or none, and never over a change someone else made to one of the files
    /// after `expected_head_sha`: that is [`Error::HeadMoved`]. GitHub refuses every commit that came
    /// in between. GitLab, Gitea and Forgejo can only compare the files, so a commit to *other*
    /// files that lands during the call goes in before this one: then `parents` of the result is not
    /// `expected_head_sha`.
    ///
    /// Without an answer ([`Error::Http`], or [`Error::Decode`] with a 5xx status) the commit may be
    /// there. Read the branch before you try again.
    pub async fn commit_files(&self, req: &CommitFiles) -> Result<Commit> {
        crate::commit_files::check(req)?;
        self.inner.commit_files(req).await
    }

    pub async fn get_issue(&self, number: u64) -> Result<Issue> {
        self.inner.get_issue(number).await
    }

    pub async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        self.inner.list_issues(opts).await
    }

    pub async fn search_issues(&self, query: &str, opts: &SearchIssuesOpts) -> Result<Vec<Issue>> {
        self.inner.search_issues(query, opts).await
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
        check_comments(&[req.line_comment()])?;
        self.inner.add_pr_review_comment(req).await
    }

    pub async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        check_comments(&req.comments)?;
        self.inner.submit_pr_review(number, req).await
    }

    /// Commit that a merge or review would be about now: the tip of the source branch. `None` when
    /// the forge reports none (Gitly).
    pub async fn get_pr_head_sha(&self, number: u64) -> Result<Option<String>> {
        self.inner.get_pr_head_sha(number).await
    }

    /// Commit that [`list_pr_files`](Self::list_pr_files) and [`get_pr_diff`](Self::get_pr_diff) are
    /// of, `None` when that is not known. Right after a push, GitLab, Gitea and Forgejo may still
    /// show the previous head there. Read it before the diff: then a push in between makes it too
    /// old, never too new.
    pub async fn get_pr_diff_head_sha(&self, number: u64) -> Result<Option<String>> {
        self.inner.get_pr_diff_head_sha(number).await
    }

    pub(crate) async fn get_pr_with_diff_head(
        &self,
        number: u64,
    ) -> Result<(PullRequest, Option<String>)> {
        self.inner.get_pr_with_diff_head(number).await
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

    pub async fn upload_release_asset(&self, req: &UploadReleaseAsset) -> Result<Asset> {
        self.inner.upload_release_asset(req).await
    }

    /// Read a local file from disk and upload it as an asset to an existing release.
    pub async fn upload_release_asset_file(
        &self,
        tag_name: &str,
        file_path: impl AsRef<Path>,
        name: Option<&str>,
        label: Option<&str>,
        content_type: Option<&str>,
    ) -> Result<Asset> {
        let path = file_path.as_ref();
        let asset_name = match name {
            Some(n) if !n.trim().is_empty() => n.to_string(),
            _ => path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    Error::Validation(format!(
                        "cannot determine asset filename from path '{}'",
                        path.display()
                    ))
                })?,
        };
        let bytes = tokio::fs::read(path).await?;
        let guessed_ct = content_type
            .map(str::to_string)
            .or_else(|| Some(guess_content_type(&asset_name).to_string()));
        self.upload_release_asset(&UploadReleaseAsset {
            tag_name: tag_name.to_string(),
            name: asset_name,
            label: label.map(str::to_string),
            content_type: guessed_ct,
            bytes,
        })
        .await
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

    pub async fn list_workflow_runs(
        &self,
        opts: &ListWorkflowRunsOpts,
    ) -> Result<Vec<WorkflowRun>> {
        self.inner.list_workflow_runs(opts).await
    }

    pub async fn list_workflow_jobs(&self, run_id: &str) -> Result<Vec<WorkflowJob>> {
        self.inner.list_workflow_jobs(run_id).await
    }

    pub async fn get_job_logs(&self, job_id: &str) -> Result<String> {
        self.inner.get_job_logs(job_id).await
    }

    pub async fn list_job_annotations(&self, job_id: &str) -> Result<Vec<JobAnnotation>> {
        self.inner.list_job_annotations(job_id).await
    }

    pub async fn dispatch_workflow(&self, req: &DispatchWorkflow) -> Result<DispatchedRun> {
        self.inner.dispatch_workflow(req).await
    }

    /// Run the jobs of a finished run again, or with `failed_only` those that failed. GitLab repeats
    /// only failed and cancelled jobs in both cases, and without any the answer is an
    /// [`Error::Validation`].
    pub async fn rerun_workflow_run(&self, run_id: &str, failed_only: bool) -> Result<()> {
        self.inner.rerun_workflow_run(run_id, failed_only).await
    }

    pub async fn cancel_workflow_run(&self, run_id: &str) -> Result<()> {
        self.inner.cancel_workflow_run(run_id).await
    }

    pub async fn list_workflow_artifacts(&self, run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        self.inner.list_workflow_artifacts(run_id).await
    }

    pub async fn download_workflow_artifact(&self, artifact_id: &str) -> Result<Vec<u8>> {
        self.inner.download_workflow_artifact(artifact_id).await
    }

    /// Download a workflow/pipeline artifact archive and write it to `destination`, returning the
    /// number of bytes written.
    pub async fn download_workflow_artifact_to(
        &self,
        artifact_id: &str,
        destination: impl AsRef<Path>,
    ) -> Result<u64> {
        let bytes = self.download_workflow_artifact(artifact_id).await?;
        let dest = destination.as_ref();
        if let Some(parent) = dest.parent()
            && !parent.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(dest, &bytes).await?;
        Ok(bytes.len() as u64)
    }

    pub async fn list_labels(&self) -> Result<Vec<Label>> {
        self.inner.list_labels().await
    }

    pub async fn create_label(&self, req: &CreateLabel) -> Result<Label> {
        self.inner.create_label(req).await
    }

    pub async fn delete_label(&self, name: &str) -> Result<()> {
        self.inner.delete_label(name).await
    }

    pub async fn list_milestones(&self, state: IssueStateFilter) -> Result<Vec<Milestone>> {
        self.inner.list_milestones(state).await
    }

    pub async fn create_milestone(&self, req: &CreateMilestone) -> Result<Milestone> {
        self.inner.create_milestone(req).await
    }

    pub async fn list_issue_reactions(&self, number: u64) -> Result<Vec<Reaction>> {
        self.inner.list_issue_reactions(number).await
    }

    pub async fn add_issue_reaction(&self, number: u64, content: &str) -> Result<Reaction> {
        self.inner.add_issue_reaction(number, content).await
    }

    pub async fn remove_issue_reaction(&self, number: u64, reaction: &str) -> Result<()> {
        self.inner.remove_issue_reaction(number, reaction).await
    }

    pub async fn list_pr_reactions(&self, number: u64) -> Result<Vec<Reaction>> {
        self.inner.list_pr_reactions(number).await
    }

    pub async fn add_pr_reaction(&self, number: u64, content: &str) -> Result<Reaction> {
        self.inner.add_pr_reaction(number, content).await
    }

    pub async fn remove_pr_reaction(&self, number: u64, reaction: &str) -> Result<()> {
        self.inner.remove_pr_reaction(number, reaction).await
    }

    pub async fn update_issue_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        self.inner
            .update_issue_comment(number, comment_id, body)
            .await
    }

    pub async fn delete_issue_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        self.inner.delete_issue_comment(number, comment_id).await
    }

    pub async fn update_pr_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        self.inner.update_pr_comment(number, comment_id, body).await
    }

    pub async fn delete_pr_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        self.inner.delete_pr_comment(number, comment_id).await
    }

    pub async fn list_comment_reactions(
        &self,
        number: u64,
        comment_id: &str,
        is_pr: bool,
    ) -> Result<Vec<Reaction>> {
        self.inner
            .list_comment_reactions(number, comment_id, is_pr)
            .await
    }

    pub async fn add_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        content: &str,
        is_pr: bool,
    ) -> Result<Reaction> {
        self.inner
            .add_comment_reaction(number, comment_id, content, is_pr)
            .await
    }

    pub async fn remove_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        reaction: &str,
        is_pr: bool,
    ) -> Result<()> {
        self.inner
            .remove_comment_reaction(number, comment_id, reaction, is_pr)
            .await
    }

    pub async fn list_pr_review_threads(&self, number: u64) -> Result<Vec<ReviewThread>> {
        self.inner.list_pr_review_threads(number).await
    }

    pub async fn reply_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        body: &str,
    ) -> Result<Comment> {
        self.inner
            .reply_pr_review_thread(number, thread_id, body)
            .await
    }

    pub async fn resolve_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        resolved: bool,
    ) -> Result<()> {
        self.inner
            .resolve_pr_review_thread(number, thread_id, resolved)
            .await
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

fn guess_content_type(file_name: &str) -> &'static str {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") || lower.ends_with(".gz") {
        "application/gzip"
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".xz") {
        "application/x-xz"
    } else if lower.ends_with(".tar.zst") || lower.ends_with(".zst") {
        "application/zstd"
    } else if lower.ends_with(".zip") || lower.ends_with(".whl") {
        "application/zip"
    } else if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".txt")
        || lower.ends_with(".md")
        || lower.ends_with(".sha256")
        || lower.ends_with(".sha512")
        || lower.ends_with(".asc")
        || lower.ends_with(".sig")
    {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}
