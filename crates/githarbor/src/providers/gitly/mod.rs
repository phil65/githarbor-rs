#[cfg(test)]
mod tests;
mod types;

use async_trait::async_trait;
use chrono::Utc;
use reqwest::header::HeaderMap;

use crate::error::{Error, Result};
use crate::http::{AuthScheme, HttpClient, encode_segment, resolve_token};
use crate::model::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitStatus,
    CompareResult, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DiffFile, DispatchWorkflow,
    DispatchedRun, FileContent, FileEntry, ForgeKind, GetLatestReleaseOpts, Issue, IssueState,
    IssueStateFilter, Label, LanguageStats, ListCommitsOpts, ListContributorsOpts, ListIssuesOpts,
    ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts, ListWorkflowRunsOpts,
    MergePullRequest, Milestone, PullRequest, PullRequestState, PullRequestStateFilter, RateLimit,
    Reaction, Release, RepoInfo, ReviewEvent, ReviewThread, SearchCodeOpts, SearchCommitsOpts,
    SearchIssuesOpts, SubmitReview, Tag, UpdateIssue, UpdatePullRequest, UploadReleaseAsset, User,
    Workflow, WorkflowArtifact, WorkflowJob, WorkflowRun,
};
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};
use types::*;

fn not_supported(feature: &'static str) -> Error {
    Error::NotSupported {
        feature,
        forge: ForgeKind::Gitly,
    }
}

/// Gitly REST v1 repository provider.
///
/// Targets `gitlylabs/gitly` `/api/v1/` (Bearer auth, `application/x-www-form-urlencoded` writes).
/// Endpoints not yet exposed by Gitly return [`Error::NotSupported`].
pub struct GitlyRepository {
    http: HttpClient,
    repo_ref: RepoRef,
}

impl GitlyRepository {
    pub fn new(repo_ref: RepoRef, opts: &ClientOptions) -> Result<Self> {
        let token = resolve_token(
            ForgeKind::Gitly,
            &repo_ref.host,
            repo_ref.is_default_host,
            opts,
        );
        let http = HttpClient::new(
            &repo_ref.api_base_url,
            AuthScheme::Bearer,
            token,
            HeaderMap::new(),
            opts,
        )?;
        Ok(Self { http, repo_ref })
    }

    pub(crate) fn from_http(http: HttpClient, repo_ref: RepoRef) -> Self {
        Self { http, repo_ref }
    }

    fn repo_path(&self, suffix: &str) -> String {
        format!(
            "/repos/{}/{}{suffix}",
            encode_segment(&self.repo_ref.owner),
            encode_segment(&self.repo_ref.name)
        )
    }

    async fn list_raw_labels(&self) -> Result<Vec<GitlyLabel>> {
        self.http.get_json(&self.repo_path("/labels"), &[]).await
    }
}

#[async_trait]
impl ForgeRepository for GitlyRepository {
    fn forge(&self) -> ForgeKind {
        ForgeKind::Gitly
    }

    fn owner(&self) -> &str {
        &self.repo_ref.owner
    }

    fn name(&self) -> &str {
        &self.repo_ref.name
    }

    fn web_base_url(&self) -> &str {
        &self.repo_ref.web_base_url
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            workflows: false,
            commit_search: false,
            code_search: false,
            review_comments: false,
            releases: false,
            languages: false,
            diff_to_pr: false,
        }
    }

    async fn get_info(&self) -> Result<RepoInfo> {
        let raw: GitlyRepo = self.http.get_json(&self.repo_path(""), &[]).await?;
        Ok(raw.into_model(&self.repo_ref.web_base_url, &self.repo_ref.owner))
    }

    async fn get_owner_user(&self) -> Result<User> {
        let path = format!("/users/{}", encode_segment(&self.repo_ref.owner));
        let raw: GitlyUser = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model(&self.repo_ref.web_base_url))
    }

    async fn get_languages(&self) -> Result<LanguageStats> {
        Err(not_supported("languages"))
    }

    async fn get_contributors(&self, _opts: &ListContributorsOpts) -> Result<Vec<User>> {
        Err(not_supported("contributors"))
    }

    async fn get_rate_limit(&self) -> Result<Option<RateLimit>> {
        Ok(self.http.last_rate_limit())
    }

    async fn get_commit_status(&self, _git_ref: &str) -> Result<CommitStatus> {
        Err(not_supported("commit_status"))
    }

    async fn get_branch(&self, name: &str) -> Result<Branch> {
        self.list_branches()
            .await?
            .into_iter()
            .find(|b| b.name == name)
            .ok_or_else(|| Error::NotFound(format!("branch '{name}' not found")))
    }

    async fn list_branches(&self) -> Result<Vec<Branch>> {
        let raw: Vec<GitlyBranch> = self
            .http
            .get_json(&self.repo_path("/branches"), &[])
            .await?;
        Ok(raw
            .into_iter()
            .map(|b| b.into_model(&self.repo_ref.web_base_url))
            .collect())
    }

    async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch> {
        let raw: GitlyBranch = self
            .http
            .post_form(
                &self.repo_path("/branches"),
                &[("name", name), ("source", base_commit)],
            )
            .await?;
        Ok(raw.into_model(&self.repo_ref.web_base_url))
    }

    async fn compare_branches(&self, _base: &str, _head: &str) -> Result<CompareResult> {
        Err(not_supported("compare_branches"))
    }

    async fn get_tag(&self, _name: &str) -> Result<Tag> {
        Err(not_supported("tags"))
    }

    async fn list_tags(&self) -> Result<Vec<Tag>> {
        Err(not_supported("tags"))
    }

    async fn get_commit(&self, _sha: &str) -> Result<Commit> {
        Err(not_supported("commits"))
    }

    async fn list_commits(&self, _opts: &ListCommitsOpts) -> Result<Vec<Commit>> {
        Err(not_supported("commits"))
    }

    async fn search_commits(&self, _query: &str, _opts: &SearchCommitsOpts) -> Result<Vec<Commit>> {
        Err(not_supported("commit_search"))
    }

    async fn get_file(&self, _path: &str, _git_ref: Option<&str>) -> Result<FileContent> {
        Err(not_supported("files"))
    }

    async fn list_tree(
        &self,
        _path: &str,
        _git_ref: Option<&str>,
        _recursive: bool,
    ) -> Result<Vec<FileEntry>> {
        Err(not_supported("list_tree"))
    }

    async fn search_code(
        &self,
        _query: &str,
        _opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>> {
        Err(not_supported("code_search"))
    }

    async fn get_issue(&self, number: u64) -> Result<Issue> {
        let path = self.repo_path(&format!("/issues/{number}"));
        let raw: GitlyIssue = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model(
            &self.repo_ref.web_base_url,
            &self.repo_ref.owner,
            &self.repo_ref.name,
        ))
    }

    async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        let raw: Vec<GitlyIssue> = self.http.get_json(&self.repo_path("/issues"), &[]).await?;
        let mut issues: Vec<Issue> = raw
            .into_iter()
            .map(|i| {
                i.into_model(
                    &self.repo_ref.web_base_url,
                    &self.repo_ref.owner,
                    &self.repo_ref.name,
                )
            })
            .filter(|issue| match opts.state {
                IssueStateFilter::Open => issue.state == IssueState::Open,
                IssueStateFilter::Closed => issue.state == IssueState::Closed,
                IssueStateFilter::All => true,
            })
            .filter(|issue| {
                opts.labels.iter().all(|wanted| {
                    issue
                        .labels
                        .iter()
                        .any(|l| l.name.eq_ignore_ascii_case(wanted))
                })
            })
            .collect();
        if let Some(limit) = opts.limit {
            issues.truncate(limit);
        }
        Ok(issues)
    }

    async fn search_issues(&self, _query: &str, _opts: &SearchIssuesOpts) -> Result<Vec<Issue>> {
        Err(not_supported("search_issues"))
    }

    async fn create_issue(&self, req: &CreateIssue) -> Result<Issue> {
        if !req.assignees.is_empty() {
            return Err(not_supported("issue assignees"));
        }
        let repo_labels = if req.labels.is_empty() {
            Vec::new()
        } else {
            let all = self.list_raw_labels().await?;
            for wanted in &req.labels {
                if !all.iter().any(|l| l.name.eq_ignore_ascii_case(wanted)) {
                    return Err(Error::Validation(format!(
                        "Gitly repository label not found: '{wanted}'"
                    )));
                }
            }
            all
        };

        let mut raw: GitlyIssue = self
            .http
            .post_form(
                &self.repo_path("/issues"),
                &[("title", req.title.as_str()), ("body", req.body.as_str())],
            )
            .await?;

        if !req.labels.is_empty() {
            let label_path = self.repo_path(&format!("/issues/{}/labels", raw.id));
            for wanted in &req.labels {
                if let Some(found) = repo_labels
                    .iter()
                    .find(|l| l.name.eq_ignore_ascii_case(wanted))
                {
                    let id_str = found.id.to_string();
                    raw = self
                        .http
                        .post_form(&label_path, &[("label_id", id_str.as_str())])
                        .await?;
                }
            }
        }

        Ok(raw.into_model(
            &self.repo_ref.web_base_url,
            &self.repo_ref.owner,
            &self.repo_ref.name,
        ))
    }

    async fn update_issue(&self, number: u64, req: &UpdateIssue) -> Result<Issue> {
        if req.assignees.as_ref().is_some_and(|a| !a.is_empty()) {
            return Err(not_supported("issue assignees"));
        }
        // Before the first change: a label that is not there must not leave half of them.
        let mut repo_labels = Vec::new();
        if let Some(ref desired_labels) = req.labels {
            repo_labels = self.list_raw_labels().await?;
            for wanted in desired_labels {
                if !repo_labels
                    .iter()
                    .any(|l| l.name.eq_ignore_ascii_case(wanted))
                {
                    return Err(Error::Validation(format!(
                        "Gitly repository label not found: '{wanted}'"
                    )));
                }
            }
        }
        let mut latest_raw: Option<GitlyIssue> = None;

        if req.title.is_some() || req.body.is_some() {
            let (title, body) = match (&req.title, &req.body) {
                (Some(t), Some(b)) => (t.clone(), b.clone()),
                _ => {
                    let current_path = self.repo_path(&format!("/issues/{number}"));
                    let current: GitlyIssue = self.http.get_json(&current_path, &[]).await?;
                    (
                        req.title.clone().unwrap_or(current.title),
                        req.body.clone().unwrap_or(current.body),
                    )
                }
            };
            let path = self.repo_path(&format!("/issues/{number}"));
            let raw: GitlyIssue = self
                .http
                .post_form(&path, &[("title", title.as_str()), ("body", body.as_str())])
                .await?;
            latest_raw = Some(raw);
        }

        if let Some(state) = req.state {
            let action = match state {
                IssueState::Closed => "close",
                IssueState::Open => "reopen",
            };
            let path = self.repo_path(&format!("/issues/{number}/{action}"));
            let raw: GitlyIssue = self.http.post_form(&path, &[]).await?;
            latest_raw = Some(raw);
        }

        if let Some(ref desired_labels) = req.labels {
            let current = match latest_raw {
                Some(ref raw) => (raw.id, raw.labels.clone()),
                None => {
                    let current_path = self.repo_path(&format!("/issues/{number}"));
                    let raw: GitlyIssue = self.http.get_json(&current_path, &[]).await?;
                    let res = (raw.id, raw.labels.clone());
                    latest_raw = Some(raw);
                    res
                }
            };
            let (issue_id, current_labels) = current;

            for existing in &current_labels {
                let still_wanted = desired_labels
                    .iter()
                    .any(|w| w.eq_ignore_ascii_case(existing));
                if !still_wanted
                    && let Some(found) = repo_labels
                        .iter()
                        .find(|l| l.name.eq_ignore_ascii_case(existing))
                {
                    let del_path =
                        self.repo_path(&format!("/issues/{issue_id}/labels/{}/delete", found.id));
                    let raw: GitlyIssue = self.http.post_form(&del_path, &[]).await?;
                    latest_raw = Some(raw);
                }
            }

            let add_path = self.repo_path(&format!("/issues/{issue_id}/labels"));
            for wanted in desired_labels {
                let already_present = current_labels
                    .iter()
                    .any(|l| l.eq_ignore_ascii_case(wanted));
                if !already_present
                    && let Some(found) = repo_labels
                        .iter()
                        .find(|l| l.name.eq_ignore_ascii_case(wanted))
                {
                    let id_str = found.id.to_string();
                    let raw: GitlyIssue = self
                        .http
                        .post_form(&add_path, &[("label_id", id_str.as_str())])
                        .await?;
                    latest_raw = Some(raw);
                }
            }
        }

        match latest_raw {
            Some(raw) => Ok(raw.into_model(
                &self.repo_ref.web_base_url,
                &self.repo_ref.owner,
                &self.repo_ref.name,
            )),
            None => self.get_issue(number).await,
        }
    }

    async fn list_issue_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let path = self.repo_path(&format!("/issues/{number}/comments"));
        let raw: Vec<GitlyComment> = self.http.get_json(&path, &[]).await?;
        Ok(raw
            .into_iter()
            .map(|c| c.into_model(&self.repo_ref.web_base_url))
            .collect())
    }

    async fn add_issue_comment(&self, number: u64, body: &str) -> Result<Comment> {
        let path = self.repo_path(&format!("/issues/{number}/comments"));
        // Gitly's `api_v1_create_issue_comment` reads `text` and returns `{"success": true}`.
        self.http.post_form_empty(&path, &[("text", body)]).await?;

        if let Ok(comments) = self.list_issue_comments(number).await
            && let Some(found) = comments.into_iter().rev().find(|c| c.body == body)
        {
            return Ok(found);
        }

        Ok(Comment {
            id: String::new(),
            body: body.to_string(),
            author: user_from_username(String::new(), &self.repo_ref.web_base_url),
            created_at: Utc::now(),
            updated_at: None,
            reply_to: None,
            url: None,
        })
    }

    async fn update_issue_comment(
        &self,
        _number: u64,
        _comment_id: &str,
        _body: &str,
    ) -> Result<Comment> {
        Err(not_supported("update_issue_comment"))
    }

    async fn delete_issue_comment(&self, _number: u64, _comment_id: &str) -> Result<()> {
        Err(not_supported("delete_issue_comment"))
    }

    async fn list_issue_reactions(&self, _number: u64) -> Result<Vec<Reaction>> {
        Err(not_supported("reactions"))
    }

    async fn add_issue_reaction(&self, _number: u64, _content: &str) -> Result<Reaction> {
        Err(not_supported("reactions"))
    }

    async fn remove_issue_reaction(&self, _number: u64, _reaction: &str) -> Result<()> {
        Err(not_supported("reactions"))
    }

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        let path = self.repo_path(&format!("/pulls/{number}"));
        let raw: GitlyPull = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model(
            &self.repo_ref.web_base_url,
            &self.repo_ref.owner,
            &self.repo_ref.name,
        ))
    }

    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>> {
        let raw: Vec<GitlyPull> = self.http.get_json(&self.repo_path("/pulls"), &[]).await?;
        let mut prs: Vec<PullRequest> = raw
            .into_iter()
            .map(|p| {
                p.into_model(
                    &self.repo_ref.web_base_url,
                    &self.repo_ref.owner,
                    &self.repo_ref.name,
                )
            })
            .filter(|pr| match opts.state {
                PullRequestStateFilter::Open => pr.state == PullRequestState::Open,
                PullRequestStateFilter::Closed => {
                    matches!(
                        pr.state,
                        PullRequestState::Closed | PullRequestState::Merged
                    )
                }
                PullRequestStateFilter::All => true,
            })
            .filter(|pr| {
                opts.head_branch
                    .as_deref()
                    .is_none_or(|branch| pr.source_branch == branch)
            })
            .collect();
        if let Some(limit) = opts.limit {
            prs.truncate(limit);
        }
        Ok(prs)
    }

    async fn create_pull_request(&self, _req: &CreatePullRequest) -> Result<PullRequest> {
        Err(not_supported("create_pull_request"))
    }

    async fn update_pull_request(
        &self,
        _number: u64,
        _req: &UpdatePullRequest,
    ) -> Result<PullRequest> {
        Err(not_supported("update_pull_request"))
    }

    async fn list_pr_files(&self, _number: u64) -> Result<Vec<DiffFile>> {
        Err(not_supported("list_pr_files"))
    }

    async fn get_pr_diff(&self, _number: u64) -> Result<String> {
        Err(not_supported("get_pr_diff"))
    }

    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let path = self.repo_path(&format!("/pulls/{number}/comments"));
        let raw: Vec<GitlyComment> = self.http.get_json(&path, &[]).await?;
        Ok(raw
            .into_iter()
            .map(|c| c.into_model(&self.repo_ref.web_base_url))
            .collect())
    }

    async fn add_pr_comment(&self, _number: u64, _body: &str) -> Result<Comment> {
        Err(not_supported("add_pr_comment"))
    }

    async fn update_pr_comment(
        &self,
        _number: u64,
        _comment_id: &str,
        _body: &str,
    ) -> Result<Comment> {
        Err(not_supported("update_pr_comment"))
    }

    async fn delete_pr_comment(&self, _number: u64, _comment_id: &str) -> Result<()> {
        Err(not_supported("delete_pr_comment"))
    }

    async fn list_comment_reactions(
        &self,
        _number: u64,
        _comment_id: &str,
        _is_pr: bool,
    ) -> Result<Vec<Reaction>> {
        Err(not_supported("reactions"))
    }

    async fn add_comment_reaction(
        &self,
        _number: u64,
        _comment_id: &str,
        _content: &str,
        _is_pr: bool,
    ) -> Result<Reaction> {
        Err(not_supported("reactions"))
    }

    async fn remove_comment_reaction(
        &self,
        _number: u64,
        _comment_id: &str,
        _reaction: &str,
        _is_pr: bool,
    ) -> Result<()> {
        Err(not_supported("reactions"))
    }

    async fn list_pr_reactions(&self, _number: u64) -> Result<Vec<Reaction>> {
        Err(not_supported("reactions"))
    }

    async fn add_pr_reaction(&self, _number: u64, _content: &str) -> Result<Reaction> {
        Err(not_supported("reactions"))
    }

    async fn remove_pr_reaction(&self, _number: u64, _reaction: &str) -> Result<()> {
        Err(not_supported("reactions"))
    }

    async fn list_pr_review_threads(&self, _number: u64) -> Result<Vec<ReviewThread>> {
        Err(not_supported("review_threads"))
    }

    async fn reply_pr_review_thread(
        &self,
        _number: u64,
        _thread_id: &str,
        _body: &str,
    ) -> Result<Comment> {
        Err(not_supported("review_threads"))
    }

    async fn resolve_pr_review_thread(
        &self,
        _number: u64,
        _thread_id: &str,
        _resolved: bool,
    ) -> Result<()> {
        Err(not_supported("review_threads"))
    }

    async fn add_pr_review_comment(
        &self,
        _req: &CreatePullRequestReviewComment,
    ) -> Result<Comment> {
        Err(not_supported("review_comments"))
    }

    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        if req.event != ReviewEvent::Approve {
            return Err(not_supported(
                "submit_pr_review (only approve is supported)",
            ));
        }
        if !req.comments.is_empty() {
            return Err(not_supported("review_comments"));
        }
        if req.expected_head_sha.is_some() {
            return Err(not_supported(
                "expected_head_sha (pull requests report no head commit)",
            ));
        }
        let path = self.repo_path(&format!("/pulls/{number}/approve"));
        let status: GitlyApprovalStatus = self.http.post_form(&path, &[]).await?;
        let last = status.approved_by.into_iter().last();
        let (id, author, created_at) = match last {
            Some(a) => (
                a.user_id.to_string(),
                user_from_username(a.username, &self.repo_ref.web_base_url),
                unix_to_datetime(a.created_at).unwrap_or_else(Utc::now),
            ),
            None => (
                String::new(),
                user_from_username(String::new(), &self.repo_ref.web_base_url),
                Utc::now(),
            ),
        };
        Ok(Comment {
            id,
            body: req.body.clone(),
            author,
            created_at,
            updated_at: None,
            reply_to: None,
            url: None,
        })
    }

    async fn merge_pull_request(&self, _number: u64, _req: &MergePullRequest) -> Result<()> {
        Err(not_supported("merge_pull_request"))
    }

    async fn get_release(&self, _tag: &str) -> Result<Release> {
        Err(not_supported("releases"))
    }

    async fn get_latest_release(&self, _opts: &GetLatestReleaseOpts) -> Result<Release> {
        Err(not_supported("releases"))
    }

    async fn list_releases(&self, _opts: &ListReleasesOpts) -> Result<Vec<Release>> {
        Err(not_supported("releases"))
    }

    async fn create_release(&self, _req: &CreateRelease) -> Result<Release> {
        Err(not_supported("releases"))
    }

    async fn upload_release_asset(&self, _req: &UploadReleaseAsset) -> Result<Asset> {
        Err(not_supported("releases"))
    }

    async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        Err(not_supported("workflows"))
    }

    async fn get_workflow(&self, _workflow_id: &str) -> Result<Workflow> {
        Err(not_supported("workflows"))
    }

    async fn get_workflow_run(&self, _run_id: &str) -> Result<WorkflowRun> {
        Err(not_supported("workflows"))
    }

    async fn list_workflow_runs(&self, _opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        Err(not_supported("workflows"))
    }

    async fn list_workflow_jobs(&self, _run_id: &str) -> Result<Vec<WorkflowJob>> {
        Err(not_supported("workflows"))
    }

    async fn get_job_logs(&self, _job_id: &str) -> Result<String> {
        Err(not_supported("workflows"))
    }

    async fn dispatch_workflow(&self, _req: &DispatchWorkflow) -> Result<DispatchedRun> {
        Err(not_supported("workflows"))
    }

    async fn rerun_workflow_run(&self, _run_id: &str, _failed_only: bool) -> Result<()> {
        Err(not_supported("workflows"))
    }

    async fn cancel_workflow_run(&self, _run_id: &str) -> Result<()> {
        Err(not_supported("workflows"))
    }

    async fn list_workflow_artifacts(&self, _run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        Err(not_supported("workflows"))
    }

    async fn download_workflow_artifact(&self, _artifact_id: &str) -> Result<Vec<u8>> {
        Err(not_supported("workflows"))
    }

    async fn list_labels(&self) -> Result<Vec<Label>> {
        let raw = self.list_raw_labels().await?;
        Ok(raw.into_iter().map(GitlyLabel::into_model).collect())
    }

    async fn create_label(&self, req: &CreateLabel) -> Result<Label> {
        let color = req.color.trim_start_matches('#');
        let raw: GitlyLabel = self
            .http
            .post_form(
                &self.repo_path("/labels"),
                &[("name", req.name.as_str()), ("color", color)],
            )
            .await?;
        Ok(raw.into_model())
    }

    async fn delete_label(&self, name: &str) -> Result<()> {
        let labels = self.list_raw_labels().await?;
        let found = labels
            .into_iter()
            .find(|l| l.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| Error::NotFound(format!("label '{name}' not found")))?;
        let path = self.repo_path(&format!("/labels/{}/delete", found.id));
        self.http.post_form_empty(&path, &[]).await
    }

    async fn list_milestones(&self, state: IssueStateFilter) -> Result<Vec<Milestone>> {
        let raw: Vec<GitlyMilestone> = self
            .http
            .get_json(&self.repo_path("/milestones"), &[])
            .await?;
        Ok(raw
            .into_iter()
            .filter(|m| match state {
                IssueStateFilter::Open => !m.is_closed,
                IssueStateFilter::Closed => m.is_closed,
                IssueStateFilter::All => true,
            })
            .map(|m| {
                m.into_model(
                    &self.repo_ref.web_base_url,
                    &self.repo_ref.owner,
                    &self.repo_ref.name,
                )
            })
            .collect())
    }

    async fn create_milestone(&self, req: &CreateMilestone) -> Result<Milestone> {
        let description = req.description.as_deref().unwrap_or("");
        let due_str = req
            .due_on
            .map(|dt| dt.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        let mut form: Vec<(&str, &str)> =
            vec![("title", req.title.as_str()), ("description", description)];
        if !due_str.is_empty() {
            form.push(("due_date", due_str.as_str()));
        }
        let raw: GitlyMilestone = self
            .http
            .post_form(&self.repo_path("/milestones"), &form)
            .await?;
        Ok(raw.into_model(
            &self.repo_ref.web_base_url,
            &self.repo_ref.owner,
            &self.repo_ref.name,
        ))
    }

    async fn request_json(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value> {
        self.http.request_json(method, path, body).await
    }

    async fn upsert_file(
        &self,
        _path: &str,
        _branch: &str,
        _content: &[u8],
        _message: &str,
        _existing_sha: Option<&str>,
    ) -> Result<()> {
        Err(not_supported("upsert_file"))
    }

    async fn delete_file(
        &self,
        _path: &str,
        _branch: &str,
        _message: &str,
        _existing_sha: Option<&str>,
    ) -> Result<()> {
        Err(not_supported("delete_file"))
    }
}

/// Gitly user owner provider.
pub struct GitlyOwner {
    http: HttpClient,
    owner_ref: OwnerRef,
}

impl GitlyOwner {
    pub fn new(owner_ref: OwnerRef, opts: &ClientOptions) -> Result<Self> {
        let token = resolve_token(
            ForgeKind::Gitly,
            &owner_ref.host,
            owner_ref.is_default_host,
            opts,
        );
        let http = HttpClient::new(
            &owner_ref.api_base_url,
            AuthScheme::Bearer,
            token,
            HeaderMap::new(),
            opts,
        )?;
        Ok(Self { http, owner_ref })
    }
}

#[async_trait]
impl ForgeOwner for GitlyOwner {
    fn forge(&self) -> ForgeKind {
        ForgeKind::Gitly
    }

    fn name(&self) -> &str {
        &self.owner_ref.name
    }

    fn open_repository(&self, owner: &str, name: &str) -> Result<crate::repository::Repository> {
        let repo_ref = self.owner_ref.repo_ref_with_owner(owner, name);
        let provider = GitlyRepository::from_http(self.http.clone(), repo_ref);
        Ok(crate::repository::Repository::new(std::sync::Arc::new(
            provider,
        )))
    }

    async fn get_user(&self) -> Result<User> {
        let path = format!("/users/{}", encode_segment(&self.owner_ref.name));
        let raw: GitlyUser = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model(&self.owner_ref.web_base_url))
    }

    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        let path = format!("/users/{}/repos", encode_segment(&self.owner_ref.name));
        let raw: Vec<GitlyRepo> = self.http.get_json(&path, &[]).await?;
        let mut repos: Vec<RepoInfo> = raw
            .into_iter()
            .map(|r| r.into_model(&self.owner_ref.web_base_url, &self.owner_ref.name))
            .collect();
        if let Some(limit) = opts.limit {
            repos.truncate(limit);
        }
        Ok(repos)
    }

    async fn create_repository(&self, _req: &CreateRepoRequest) -> Result<RepoInfo> {
        Err(not_supported("create_repository"))
    }

    async fn delete_repository(&self, _name: &str) -> Result<()> {
        Err(not_supported("delete_repository"))
    }
}
