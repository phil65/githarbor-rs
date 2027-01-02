use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use githarbor::*;
use napi::bindgen_prelude::{Buffer, Error as NapiError, Status};
use napi_derive::napi;

use crate::models::*;
use crate::to_napi_err;

#[napi(js_name = "Repository")]
pub struct JsRepository {
    inner: Repository,
}

#[napi]
impl JsRepository {
    #[napi(getter)]
    pub fn forge(&self) -> String {
        self.inner.forge().to_string()
    }

    #[napi(getter)]
    pub fn owner(&self) -> String {
        self.inner.owner().to_string()
    }

    #[napi(getter)]
    pub fn name(&self) -> String {
        self.inner.name().to_string()
    }

    #[napi(getter)]
    pub fn capabilities(&self) -> JsCapabilities {
        self.inner.capabilities().into()
    }

    #[napi]
    pub async fn get_info(&self) -> napi::Result<JsRepoInfo> {
        self.inner
            .get_info()
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_owner_user(&self) -> napi::Result<JsUser> {
        self.inner
            .get_owner_user()
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_languages(&self) -> napi::Result<JsLanguageStats> {
        self.inner
            .get_languages()
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_contributors(
        &self,
        options: Option<JsListContributorsOptions>,
    ) -> napi::Result<Vec<JsUser>> {
        let o = options.unwrap_or_default();
        let sort_by = match o.sort_by.as_deref() {
            None => ContributorSort::Commits,
            Some(s) => match s.trim().to_ascii_lowercase().as_str() {
                "commits" => ContributorSort::Commits,
                "name" => ContributorSort::Name,
                other => {
                    return Err(NapiError::new(
                        Status::InvalidArg,
                        format!("invalid sortBy '{other}' (expected 'commits' or 'name')"),
                    ));
                }
            },
        };
        let users = self
            .inner
            .get_contributors(&ListContributorsOpts {
                sort_by,
                limit: o.limit.map(|v| v as usize),
            })
            .await
            .map_err(to_napi_err)?;
        Ok(users.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn get_rate_limit(&self) -> napi::Result<Option<JsRateLimit>> {
        let rl = self.inner.get_rate_limit().await.map_err(to_napi_err)?;
        Ok(rl.map(Into::into))
    }

    #[napi]
    pub async fn get_branch(&self, name: String) -> napi::Result<JsBranch> {
        self.inner
            .get_branch(&name)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_branches(&self) -> napi::Result<Vec<JsBranch>> {
        let items = self.inner.list_branches().await.map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn create_branch(&self, name: String, base_commit: String) -> napi::Result<JsBranch> {
        self.inner
            .create_branch(&name, &base_commit)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn compare_branches(
        &self,
        base: String,
        head: String,
    ) -> napi::Result<JsCompareResult> {
        self.inner
            .compare_branches(&base, &head)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_tag(&self, name: String) -> napi::Result<JsTag> {
        self.inner
            .get_tag(&name)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_tags(&self) -> napi::Result<Vec<JsTag>> {
        let items = self.inner.list_tags().await.map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn get_commit(&self, sha: String) -> napi::Result<JsCommit> {
        self.inner
            .get_commit(&sha)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_commits(
        &self,
        options: Option<JsListCommitsOptions>,
    ) -> napi::Result<Vec<JsCommit>> {
        let o = options.unwrap_or_default();
        let items = self
            .inner
            .list_commits(&ListCommitsOpts {
                branch: o.branch,
                author: o.author,
                path: o.path,
                limit: o.limit.map(|v| v as usize),
                ..Default::default()
            })
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi(ts_args_type = "query: string, options?: JsSearchCommitsOptions | undefined | null")]
    pub async fn search_commits(
        &self,
        query: String,
        options: Option<JsListCommitsOptions>,
    ) -> napi::Result<Vec<JsCommit>> {
        let o = options.unwrap_or_default();
        // The type has no `author`, but JavaScript would not hear that it is ignored.
        if o.author.is_some() {
            return Err(NapiError::new(
                Status::InvalidArg,
                "searchCommits has no filter for the author; listCommits has one",
            ));
        }
        let items = self
            .inner
            .search_commits(
                &query,
                &SearchCommitsOpts {
                    branch: o.branch,
                    path: o.path,
                    limit: o.limit.map(|v| v as usize),
                },
            )
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn get_file(
        &self,
        path: String,
        git_ref: Option<String>,
    ) -> napi::Result<JsFileContent> {
        self.inner
            .get_file(&path, git_ref.as_deref())
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_tree(
        &self,
        path: Option<String>,
        git_ref: Option<String>,
        recursive: Option<bool>,
    ) -> napi::Result<Vec<JsFileEntry>> {
        let items = self
            .inner
            .list_tree(
                path.as_deref().unwrap_or(""),
                git_ref.as_deref(),
                recursive.unwrap_or(false),
            )
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn download(
        &self,
        path: String,
        destination: String,
        options: Option<JsDownloadOptions>,
    ) -> napi::Result<Vec<String>> {
        let o = options.unwrap_or_default();
        let paths = self
            .inner
            .download(
                &path,
                destination,
                &DownloadOpts {
                    git_ref: o.git_ref,
                    recursive: o.recursive.unwrap_or(false),
                },
            )
            .await
            .map_err(to_napi_err)?;
        Ok(paths
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect())
    }

    #[napi]
    pub async fn get_issue(&self, number: u32) -> napi::Result<JsIssue> {
        self.inner
            .get_issue(u64::from(number))
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_issues(
        &self,
        options: Option<JsListIssuesOptions>,
    ) -> napi::Result<Vec<JsIssue>> {
        let o = options.unwrap_or_default();
        let state = match o.state.as_deref() {
            Some(s) => s.parse::<IssueStateFilter>().map_err(to_napi_err)?,
            None => IssueStateFilter::Open,
        };
        let items = self
            .inner
            .list_issues(&ListIssuesOpts {
                state,
                labels: o.labels.unwrap_or_default(),
                limit: o.limit.map(|v| v as usize),
            })
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn create_issue(&self, input: JsCreateIssueInput) -> napi::Result<JsIssue> {
        self.inner
            .create_issue(&CreateIssue {
                title: input.title,
                body: input.body.unwrap_or_default(),
                labels: input.labels.unwrap_or_default(),
                assignees: input.assignees.unwrap_or_default(),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn add_issue_comment(&self, number: u32, body: String) -> napi::Result<JsComment> {
        self.inner
            .add_issue_comment(u64::from(number), &body)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_pull_request(&self, number: u32) -> napi::Result<JsPullRequest> {
        self.inner
            .get_pull_request(u64::from(number))
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_pull_requests(
        &self,
        options: Option<JsListPullRequestsOptions>,
    ) -> napi::Result<Vec<JsPullRequest>> {
        let o = options.unwrap_or_default();
        let state = match o.state.as_deref() {
            Some(s) => s.parse::<PullRequestStateFilter>().map_err(to_napi_err)?,
            None => PullRequestStateFilter::Open,
        };
        let items = self
            .inner
            .list_pull_requests(&ListPullRequestsOpts {
                state,
                head_branch: o.head_branch,
                limit: o.limit.map(|v| v as usize),
            })
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn create_pull_request(
        &self,
        input: JsCreatePullRequestInput,
    ) -> napi::Result<JsPullRequest> {
        self.inner
            .create_pull_request(&CreatePullRequest {
                title: input.title,
                body: input.body.unwrap_or_default(),
                head_branch: input.head_branch,
                base_branch: input.base_branch,
                draft: input.draft.unwrap_or(false),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    /// Write and delete several files of a branch in one commit (GitHub, GitLab, Gitea / Forgejo).
    /// Fails without a change when the branch is not at `expectedHeadSha` any more.
    #[napi]
    pub async fn commit_files(&self, input: JsCommitFilesInput) -> napi::Result<JsCommit> {
        self.inner
            .commit_files(&input.into())
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn create_pull_request_from_diff(
        &self,
        input: JsCreatePullRequestFromDiffInput,
    ) -> napi::Result<JsPullRequest> {
        self.inner
            .create_pull_request_from_diff(&CreatePullRequestFromDiff {
                title: input.title,
                body: input.body.unwrap_or_default(),
                base_branch: input.base_branch,
                diff: input.diff,
                head_branch: input.head_branch,
                draft: input.draft.unwrap_or(false),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn add_pr_comment(&self, number: u32, body: String) -> napi::Result<JsComment> {
        self.inner
            .add_pr_comment(u64::from(number), &body)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn add_pr_review_comment(
        &self,
        input: JsCreateReviewCommentInput,
    ) -> napi::Result<JsComment> {
        self.inner
            .add_pr_review_comment(&CreatePullRequestReviewComment {
                number: u64::from(input.number),
                body: input.body,
                commit_id: input.commit_id,
                path: input.path,
                line: u64::from(input.line),
                start_line: input.start_line.map(u64::from),
                side: diff_side(input.side.as_deref())?,
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_release(&self, tag: String) -> napi::Result<JsRelease> {
        self.inner
            .get_release(&tag)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_latest_release(
        &self,
        options: Option<JsListReleasesOptions>,
    ) -> napi::Result<JsRelease> {
        let o = options.unwrap_or_default();
        self.inner
            .get_latest_release(&GetLatestReleaseOpts {
                include_drafts: o.include_drafts.unwrap_or(false),
                include_prereleases: o.include_prereleases.unwrap_or(false),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_releases(
        &self,
        options: Option<JsListReleasesOptions>,
    ) -> napi::Result<Vec<JsRelease>> {
        let o = options.unwrap_or_default();
        let items = self
            .inner
            .list_releases(&ListReleasesOpts {
                include_drafts: o.include_drafts.unwrap_or(false),
                include_prereleases: o.include_prereleases.unwrap_or(false),
                limit: o.limit.map(|v| v as usize),
            })
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn list_workflows(&self) -> napi::Result<Vec<JsWorkflow>> {
        let items = self.inner.list_workflows().await.map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn get_workflow(&self, workflow_id: String) -> napi::Result<JsWorkflow> {
        self.inner
            .get_workflow(&workflow_id)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_workflow_run(&self, run_id: String) -> napi::Result<JsWorkflowRun> {
        self.inner
            .get_workflow_run(&run_id)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi(getter)]
    pub fn event_kinds(&self) -> Vec<String> {
        let kinds = self.inner.event_kinds();
        kinds.iter().map(ToString::to_string).collect()
    }

    #[napi]
    pub async fn poll_events(
        &self,
        options: Option<JsPollEventsOptions>,
    ) -> napi::Result<JsEventPage> {
        let o = options.unwrap_or_default();
        let kinds = o
            .kinds
            .unwrap_or_default()
            .iter()
            .map(|kind| kind.parse())
            .collect::<Result<_>>()
            .map_err(to_napi_err)?;
        self.inner
            .poll_events(&PollEventsOpts {
                kinds,
                cursor: o.cursor,
                limit: o.limit.map(|v| v as usize),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_workflow_runs(
        &self,
        options: Option<JsListWorkflowRunsOptions>,
    ) -> napi::Result<Vec<JsWorkflowRun>> {
        let o = options.unwrap_or_default();
        let items = self
            .inner
            .list_workflow_runs(&ListWorkflowRunsOpts {
                workflow_id: o.workflow_id,
                branch: o.branch,
                status: o.status,
                limit: o.limit.map(|v| v as usize),
            })
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn list_workflow_jobs(&self, run_id: String) -> napi::Result<Vec<JsWorkflowJob>> {
        let items = self
            .inner
            .list_workflow_jobs(&run_id)
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn get_job_logs(&self, job_id: String) -> napi::Result<String> {
        self.inner.get_job_logs(&job_id).await.map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_job_annotations(&self, job_id: String) -> napi::Result<Vec<JsJobAnnotation>> {
        let anns = self
            .inner
            .list_job_annotations(&job_id)
            .await
            .map_err(to_napi_err)?;
        Ok(anns.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn dispatch_workflow(
        &self,
        input: JsDispatchWorkflowInput,
    ) -> napi::Result<JsDispatchedRun> {
        let inputs = input
            .inputs
            .map(|m| m.into_iter().collect::<BTreeMap<_, _>>())
            .unwrap_or_default();
        self.inner
            .dispatch_workflow(&DispatchWorkflow {
                workflow_id: input.workflow_id,
                git_ref: input.git_ref.unwrap_or_else(|| "main".to_string()),
                inputs,
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn rerun_workflow_run(
        &self,
        run_id: String,
        failed_only: Option<bool>,
    ) -> napi::Result<()> {
        self.inner
            .rerun_workflow_run(&run_id, failed_only.unwrap_or(false))
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn cancel_workflow_run(&self, run_id: String) -> napi::Result<()> {
        self.inner
            .cancel_workflow_run(&run_id)
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_workflow_artifacts(
        &self,
        run_id: String,
    ) -> napi::Result<Vec<JsWorkflowArtifact>> {
        let items = self
            .inner
            .list_workflow_artifacts(&run_id)
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn download_workflow_artifact(&self, artifact_id: String) -> napi::Result<Buffer> {
        let bytes = self
            .inner
            .download_workflow_artifact(&artifact_id)
            .await
            .map_err(to_napi_err)?;
        Ok(Buffer::from(bytes))
    }

    #[napi]
    pub async fn download_workflow_artifact_to(
        &self,
        artifact_id: String,
        destination: String,
    ) -> napi::Result<f64> {
        let written = self
            .inner
            .download_workflow_artifact_to(&artifact_id, destination)
            .await
            .map_err(to_napi_err)?;
        Ok(written as f64)
    }

    #[napi]
    pub async fn list_labels(&self) -> napi::Result<Vec<JsLabel>> {
        let items = self.inner.list_labels().await.map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn create_label(&self, input: JsCreateLabelInput) -> napi::Result<JsLabel> {
        self.inner
            .create_label(&CreateLabel {
                name: input.name,
                color: input.color,
                description: input.description,
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn delete_label(&self, name: String) -> napi::Result<()> {
        self.inner.delete_label(&name).await.map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_milestones(&self, state: Option<String>) -> napi::Result<Vec<JsMilestone>> {
        let state = match state.as_deref() {
            Some(s) => s.parse::<IssueStateFilter>().map_err(to_napi_err)?,
            None => IssueStateFilter::Open,
        };
        let items = self
            .inner
            .list_milestones(state)
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn create_milestone(
        &self,
        input: JsCreateMilestoneInput,
    ) -> napi::Result<JsMilestone> {
        let due_on = match input.due_on.as_deref() {
            Some(s) => Some(
                DateTime::parse_from_rfc3339(s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .map_err(|e| {
                        NapiError::new(
                            Status::InvalidArg,
                            format!("invalid RFC 3339 due_on timestamp '{s}': {e}"),
                        )
                    })?,
            ),
            None => None,
        };
        self.inner
            .create_milestone(&CreateMilestone {
                title: input.title,
                description: input.description,
                due_on,
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_commit_status(&self, git_ref: String) -> napi::Result<JsCommitStatus> {
        self.inner
            .get_commit_status(&git_ref)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn update_issue(
        &self,
        number: u32,
        input: JsUpdateIssueInput,
    ) -> napi::Result<JsIssue> {
        let state = match input.state.as_deref() {
            Some("open") => Some(IssueState::Open),
            Some("closed") => Some(IssueState::Closed),
            Some(other) => {
                return Err(NapiError::new(
                    Status::InvalidArg,
                    format!("invalid issue state: '{other}'"),
                ));
            }
            None => None,
        };
        self.inner
            .update_issue(
                u64::from(number),
                &UpdateIssue {
                    title: input.title,
                    body: input.body,
                    state,
                    labels: input.labels,
                    assignees: input.assignees,
                },
            )
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_issue_comments(&self, number: u32) -> napi::Result<Vec<JsComment>> {
        let items = self
            .inner
            .list_issue_comments(u64::from(number))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn list_issue_reactions(&self, number: u32) -> napi::Result<Vec<JsReaction>> {
        let items = self
            .inner
            .list_issue_reactions(u64::from(number))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn add_issue_reaction(
        &self,
        number: u32,
        content: String,
    ) -> napi::Result<JsReaction> {
        self.inner
            .add_issue_reaction(u64::from(number), &content)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn remove_issue_reaction(&self, number: u32, reaction: String) -> napi::Result<()> {
        self.inner
            .remove_issue_reaction(u64::from(number), &reaction)
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_pr_reactions(&self, number: u32) -> napi::Result<Vec<JsReaction>> {
        let items = self
            .inner
            .list_pr_reactions(u64::from(number))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn add_pr_reaction(&self, number: u32, content: String) -> napi::Result<JsReaction> {
        self.inner
            .add_pr_reaction(u64::from(number), &content)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn remove_pr_reaction(&self, number: u32, reaction: String) -> napi::Result<()> {
        self.inner
            .remove_pr_reaction(u64::from(number), &reaction)
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn update_issue_comment(
        &self,
        number: u32,
        comment_id: String,
        body: String,
    ) -> napi::Result<JsComment> {
        self.inner
            .update_issue_comment(u64::from(number), &comment_id, &body)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn delete_issue_comment(&self, number: u32, comment_id: String) -> napi::Result<()> {
        self.inner
            .delete_issue_comment(u64::from(number), &comment_id)
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn update_pr_comment(
        &self,
        number: u32,
        comment_id: String,
        body: String,
    ) -> napi::Result<JsComment> {
        self.inner
            .update_pr_comment(u64::from(number), &comment_id, &body)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn delete_pr_comment(&self, number: u32, comment_id: String) -> napi::Result<()> {
        self.inner
            .delete_pr_comment(u64::from(number), &comment_id)
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_comment_reactions(
        &self,
        number: u32,
        comment_id: String,
        is_pr: Option<bool>,
    ) -> napi::Result<Vec<JsReaction>> {
        let items = self
            .inner
            .list_comment_reactions(u64::from(number), &comment_id, is_pr.unwrap_or(false))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn add_comment_reaction(
        &self,
        number: u32,
        comment_id: String,
        content: String,
        is_pr: Option<bool>,
    ) -> napi::Result<JsReaction> {
        self.inner
            .add_comment_reaction(
                u64::from(number),
                &comment_id,
                &content,
                is_pr.unwrap_or(false),
            )
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn remove_comment_reaction(
        &self,
        number: u32,
        comment_id: String,
        reaction: String,
        is_pr: Option<bool>,
    ) -> napi::Result<()> {
        self.inner
            .remove_comment_reaction(
                u64::from(number),
                &comment_id,
                &reaction,
                is_pr.unwrap_or(false),
            )
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_pr_review_threads(&self, number: u32) -> napi::Result<Vec<JsReviewThread>> {
        let items = self
            .inner
            .list_pr_review_threads(u64::from(number))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn reply_pr_review_thread(
        &self,
        number: u32,
        thread_id: String,
        body: String,
    ) -> napi::Result<JsComment> {
        self.inner
            .reply_pr_review_thread(u64::from(number), &thread_id, &body)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn resolve_pr_review_thread(
        &self,
        number: u32,
        thread_id: String,
        resolved: Option<bool>,
    ) -> napi::Result<()> {
        self.inner
            .resolve_pr_review_thread(u64::from(number), &thread_id, resolved.unwrap_or(true))
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn update_pull_request(
        &self,
        number: u32,
        input: JsUpdatePullRequestInput,
    ) -> napi::Result<JsPullRequest> {
        let state = match input.state.as_deref() {
            Some("open") => Some(IssueState::Open),
            Some("closed") => Some(IssueState::Closed),
            Some(other) => {
                return Err(NapiError::new(
                    Status::InvalidArg,
                    format!("invalid PR state: '{other}'"),
                ));
            }
            None => None,
        };
        self.inner
            .update_pull_request(
                u64::from(number),
                &UpdatePullRequest {
                    title: input.title,
                    body: input.body,
                    state,
                    base_branch: input.base_branch,
                },
            )
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_pr_files(&self, number: u32) -> napi::Result<Vec<JsDiffFile>> {
        let items = self
            .inner
            .list_pr_files(u64::from(number))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn get_pr_diff(&self, number: u32) -> napi::Result<String> {
        self.inner
            .get_pr_diff(u64::from(number))
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_pr_comments(&self, number: u32) -> napi::Result<Vec<JsComment>> {
        let items = self
            .inner
            .list_pr_comments(u64::from(number))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn submit_pr_review(
        &self,
        number: u32,
        event: String,
        body: Option<String>,
        options: Option<JsSubmitReviewOptions>,
    ) -> napi::Result<JsComment> {
        let event: ReviewEvent = event.parse().map_err(to_napi_err)?;
        let options = options.unwrap_or_default();
        let comments = options
            .comments
            .unwrap_or_default()
            .into_iter()
            .map(JsReviewLineComment::into_core)
            .collect::<napi::Result<_>>()?;
        self.inner
            .submit_pr_review(
                u64::from(number),
                &SubmitReview {
                    event,
                    body: body.unwrap_or_default(),
                    expected_head_sha: options.expected_head_sha,
                    comments,
                },
            )
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn merge_pull_request(
        &self,
        number: u32,
        options: Option<JsMergePullRequestInput>,
    ) -> napi::Result<()> {
        let o = options.unwrap_or_default();
        let method = match o.method.as_deref() {
            Some(m) => m.parse::<MergeMethod>().map_err(to_napi_err)?,
            None => MergeMethod::Merge,
        };
        self.inner
            .merge_pull_request(
                u64::from(number),
                &MergePullRequest {
                    method,
                    commit_title: o.commit_title,
                    commit_message: o.commit_message,
                    delete_branch: o.delete_branch.unwrap_or(false),
                    expected_head_sha: o.expected_head_sha,
                },
            )
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn create_release(&self, input: JsCreateReleaseInput) -> napi::Result<JsRelease> {
        self.inner
            .create_release(&CreateRelease {
                tag_name: input.tag_name,
                name: input.name,
                body: input.body.unwrap_or_default(),
                target_commitish: input.target_commitish,
                draft: input.draft.unwrap_or(false),
                prerelease: input.prerelease.unwrap_or(false),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn upload_release_asset(
        &self,
        input: JsUploadReleaseAssetInput,
    ) -> napi::Result<JsAsset> {
        self.inner
            .upload_release_asset(&UploadReleaseAsset {
                tag_name: input.tag_name,
                name: input.name,
                label: input.label,
                content_type: input.content_type,
                bytes: input.data.to_vec(),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn upload_release_asset_file(
        &self,
        input: JsUploadReleaseAssetFileInput,
    ) -> napi::Result<JsAsset> {
        self.inner
            .upload_release_asset_file(
                &input.tag_name,
                &input.file_path,
                input.name.as_deref(),
                input.label.as_deref(),
                input.content_type.as_deref(),
            )
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn search_issues(
        &self,
        query: String,
        options: Option<JsSearchIssuesOptions>,
    ) -> napi::Result<Vec<JsIssue>> {
        let o = options.unwrap_or_default();
        let state = match o.state.as_deref() {
            Some(s) => Some(s.parse::<IssueStateFilter>().map_err(to_napi_err)?),
            None => None,
        };
        let items = self
            .inner
            .search_issues(
                &query,
                &SearchIssuesOpts {
                    state,
                    labels: o.labels.unwrap_or_default(),
                    limit: o.limit.map(|v| v as usize),
                },
            )
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn search_code(
        &self,
        query: String,
        options: Option<JsSearchCodeOptions>,
    ) -> napi::Result<Vec<JsCodeSearchResult>> {
        let o = options.unwrap_or_default();
        let items = self
            .inner
            .search_code(
                &query,
                &SearchCodeOpts {
                    git_ref: o.git_ref,
                    path: o.path,
                    extension: o.extension,
                    limit: o.limit.map(|v| v as usize),
                },
            )
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn request_json(
        &self,
        method: String,
        path: String,
        body: Option<serde_json::Value>,
    ) -> napi::Result<serde_json::Value> {
        self.inner
            .request_json(&method, &path, body.as_ref())
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn pr_context(
        &self,
        number: u32,
        options: Option<JsPrContextOptions>,
    ) -> napi::Result<JsPrContext> {
        let o = options.unwrap_or_default();
        let mut opts = PrContextOpts {
            include_diff: o.include_diff.unwrap_or(true),
            unresolved_threads_only: o.unresolved_threads_only.unwrap_or(true),
            ..Default::default()
        };
        if let Some(max) = o.max_diff_bytes {
            opts.max_diff_bytes = max as usize;
        }
        self.inner
            .pr_context(u64::from(number), &opts)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn ci_triage(&self, options: Option<JsCiTriageOptions>) -> napi::Result<JsCiTriage> {
        let o = options.unwrap_or_default();
        let log_mode = parse_log_mode(o.log_mode.as_deref())?;
        let mut opts = CiTriageOpts {
            run_id: o.run_id,
            branch: o.branch,
            log_mode,
            max_log_bytes_per_job: o.max_log_bytes_per_job.map(|b| b as usize),
            max_log_lines_per_job: o.max_log_lines_per_job.map(|l| l as usize),
            strip_ansi: o.strip_ansi.unwrap_or(true),
            ..Default::default()
        };
        if let Some(n) = o.max_failed_jobs {
            opts.max_failed_jobs = n as usize;
        }
        self.inner
            .ci_triage(&opts)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }
}

pub(crate) fn parse_log_mode(raw: Option<&str>) -> napi::Result<CiLogMode> {
    match raw {
        None | Some("error") => Ok(CiLogMode::Error),
        Some("tail") => Ok(CiLogMode::Tail),
        Some(other) => Err(NapiError::new(
            Status::InvalidArg,
            format!("unknown logMode '{other}' (expected 'error' or 'tail')"),
        )),
    }
}

#[napi(js_name = "Owner")]
pub struct JsOwner {
    inner: Owner,
}

#[napi]
impl JsOwner {
    #[napi(getter)]
    pub fn forge(&self) -> String {
        self.inner.forge().to_string()
    }

    #[napi(getter)]
    pub fn name(&self) -> String {
        self.inner.name().to_string()
    }

    #[napi]
    pub async fn get_user(&self) -> napi::Result<JsUser> {
        self.inner
            .get_user()
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub fn open_repository(&self, name: String) -> napi::Result<JsRepository> {
        self.inner
            .open_repository(&name)
            .map(JsRepository::new)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_repositories(&self, limit: Option<u32>) -> napi::Result<Vec<JsRepoInfo>> {
        let items = self
            .inner
            .list_repositories(&ListOwnerReposOpts {
                limit: limit.map(|v| v as usize),
            })
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn list_repository_summaries(
        &self,
        options: Option<JsListRepoSummariesOptions>,
    ) -> napi::Result<Vec<JsRepoSummary>> {
        let mut opts = ListRepoSummariesOpts::default();
        if let Some(o) = options {
            opts.limit = o.limit.map(|v| v as usize);
            if let Some(v) = o.exclude_forks {
                opts.exclude_forks = v;
            }
            if let Some(v) = o.include_archived {
                opts.include_archived = v;
            }
            if let Some(v) = o.max_prs_per_repo {
                opts.max_prs_per_repo = v as usize;
            }
            if let Some(v) = o.max_issues_per_repo {
                opts.max_issues_per_repo = v as usize;
            }
            if let Some(v) = o.max_workflows_per_repo {
                opts.max_workflows_per_repo = v as usize;
            }
            if let Some(v) = o.concurrency {
                opts.concurrency = v as usize;
            }
            if let Some(map) = o.known_updated_at {
                for (k, ts_str) in map {
                    if let Ok(dt) = DateTime::parse_from_rfc3339(&ts_str) {
                        opts.known_updated_at
                            .insert(k.to_ascii_lowercase(), dt.with_timezone(&Utc));
                    }
                }
            }
        }
        let items = self
            .inner
            .list_repository_summaries(&opts)
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn create_repository(
        &self,
        name: String,
        description: Option<String>,
        private: Option<bool>,
    ) -> napi::Result<JsRepoInfo> {
        self.inner
            .create_repository(&CreateRepoRequest {
                name,
                description: description.unwrap_or_default(),
                private: private.unwrap_or(false),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn delete_repository(&self, name: String) -> napi::Result<()> {
        self.inner
            .delete_repository(&name)
            .await
            .map_err(to_napi_err)
    }
}

impl JsRepository {
    pub(crate) fn new(inner: Repository) -> Self {
        Self { inner }
    }
}

impl JsOwner {
    pub(crate) fn new(inner: Owner) -> Self {
        Self { inner }
    }
}
