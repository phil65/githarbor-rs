use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use githarbor::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitStats,
    CommitStatus, CommitStatusState, CompareResult, ContributorSort, CreateIssue, CreateLabel,
    CreateMilestone, CreatePrFromCurrentBranch, CreatePrFromLocalDiff, CreatePullRequest,
    CreatePullRequestFromDiff, CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest,
    DiffFile, DispatchWorkflow, DownloadOpts, FileContent, FileEntry, FileKind, ForgeKind,
    GetLatestReleaseOpts, Issue, IssueState, IssueStateFilter, Label, LanguageStats, LanguageUnit,
    ListCommitsOpts, ListContributorsOpts, ListIssuesOpts, ListOwnerReposOpts,
    ListPullRequestsOpts, ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod, MergePullRequest,
    Milestone, Owner, PullRequest, PullRequestState, PullRequestStateFilter, RateLimit, Reaction,
    Release, RepoInfo, Repository, ReviewEvent, SearchCodeOpts, SearchCommitsOpts,
    SearchIssuesOpts, StatusCheck, SubmitReview, Tag, UpdateIssue, UpdatePullRequest,
    UploadReleaseAsset, User, Workflow, WorkflowJob, WorkflowRun, WorkflowStep, Workspace,
    WorkspaceChange, WorkspaceChangeKind, WorkspaceStatus,
};
use napi::bindgen_prelude::{Buffer, Error as NapiError, Result as NapiResult, Status};
use napi_derive::napi;

fn dt_opt(dt: Option<DateTime<Utc>>) -> Option<String> {
    dt.map(|d| d.to_rfc3339())
}

fn to_napi_err(err: githarbor::Error) -> NapiError {
    NapiError::new(Status::GenericFailure, err.to_string())
}

#[napi(object)]
#[derive(Default)]
pub struct JsClientOptions {
    pub token: Option<String>,
    pub forge: Option<String>,
    pub base_url: Option<String>,
    pub cli_credentials: Option<bool>,
}

fn build_opts(opts: Option<JsClientOptions>) -> NapiResult<ClientOptions> {
    let mut out = ClientOptions::default();
    if let Some(o) = opts {
        if let Some(t) = o.token {
            out = out.with_token(t);
        }
        if let Some(f) = o.forge {
            let parsed: ForgeKind = f.parse().map_err(to_napi_err)?;
            out = out.with_forge(parsed);
        }
        if let Some(b) = o.base_url {
            out = out.with_base_url(b);
        }
        if let Some(cc) = o.cli_credentials {
            out = out.with_cli_credentials(cc);
        }
    }
    Ok(out)
}

#[napi(object)]
pub struct JsCapabilities {
    pub workflows: bool,
    pub commit_search: bool,
    pub code_search: bool,
    pub review_comments: bool,
    pub releases: bool,
    pub languages: bool,
    pub diff_to_pr: bool,
}

impl From<Capabilities> for JsCapabilities {
    fn from(c: Capabilities) -> Self {
        Self {
            workflows: c.workflows,
            commit_search: c.commit_search,
            code_search: c.code_search,
            review_comments: c.review_comments,
            releases: c.releases,
            languages: c.languages,
            diff_to_pr: c.diff_to_pr,
        }
    }
}

#[napi(object)]
pub struct JsCodeSearchResult {
    pub path: String,
    pub name: String,
    pub sha: Option<String>,
    pub git_ref: Option<String>,
    pub line: Option<f64>,
    pub snippet: Option<String>,
    pub url: Option<String>,
}

impl From<CodeSearchResult> for JsCodeSearchResult {
    fn from(r: CodeSearchResult) -> Self {
        Self {
            path: r.path,
            name: r.name,
            sha: r.sha,
            git_ref: r.git_ref,
            line: r.line.map(|l| l as f64),
            snippet: r.snippet,
            url: r.url,
        }
    }
}

#[napi(object)]
#[derive(Default)]
pub struct JsSearchIssuesOptions {
    pub state: Option<String>,
    pub labels: Option<Vec<String>>,
    pub limit: Option<u32>,
}

#[napi(object)]
#[derive(Default)]
pub struct JsSearchCodeOptions {
    pub git_ref: Option<String>,
    pub path: Option<String>,
    pub extension: Option<String>,
    pub limit: Option<u32>,
}

#[napi(object)]
pub struct JsUploadReleaseAssetInput {
    pub tag_name: String,
    pub name: String,
    pub data: Buffer,
    pub label: Option<String>,
    pub content_type: Option<String>,
}

#[napi(object)]
pub struct JsUploadReleaseAssetFileInput {
    pub tag_name: String,
    pub file_path: String,
    pub name: Option<String>,
    pub label: Option<String>,
    pub content_type: Option<String>,
}

#[napi(object)]
pub struct JsRepoInfo {
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub description: Option<String>,
    pub default_branch: String,
    pub private: bool,
    pub archived: bool,
    pub fork: bool,
    pub stars: f64,
    pub forks: f64,
    pub open_issues_count: f64,
    pub language: Option<String>,
    pub topics: Vec<String>,
    pub license: Option<String>,
    pub html_url: String,
    pub clone_url: Option<String>,
    pub edit_base_uri: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub pushed_at: Option<String>,
}

impl From<RepoInfo> for JsRepoInfo {
    fn from(r: RepoInfo) -> Self {
        Self {
            owner: r.owner,
            name: r.name,
            full_name: r.full_name,
            description: r.description,
            default_branch: r.default_branch,
            private: r.private,
            archived: r.archived,
            fork: r.fork,
            stars: r.stars as f64,
            forks: r.forks as f64,
            open_issues_count: r.open_issues_count as f64,
            language: r.language,
            topics: r.topics,
            license: r.license,
            html_url: r.html_url,
            clone_url: r.clone_url,
            edit_base_uri: r.edit_base_uri,
            created_at: dt_opt(r.created_at),
            updated_at: dt_opt(r.updated_at),
            pushed_at: dt_opt(r.pushed_at),
        }
    }
}

#[napi(object)]
pub struct JsUser {
    pub username: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub bio: Option<String>,
    pub location: Option<String>,
    pub company: Option<String>,
    pub blog: Option<String>,
    pub url: Option<String>,
    pub is_admin: Option<bool>,
    pub followers: Option<f64>,
    pub following: Option<f64>,
    pub public_repos: Option<f64>,
    pub created_at: Option<String>,
}

impl From<User> for JsUser {
    fn from(u: User) -> Self {
        Self {
            username: u.username,
            name: u.name,
            email: u.email,
            avatar_url: u.avatar_url,
            bio: u.bio,
            location: u.location,
            company: u.company,
            blog: u.blog,
            url: u.url,
            is_admin: u.is_admin,
            followers: u.followers.map(|v| v as f64),
            following: u.following.map(|v| v as f64),
            public_repos: u.public_repos.map(|v| v as f64),
            created_at: dt_opt(u.created_at),
        }
    }
}

#[napi(object)]
pub struct JsLabel {
    pub name: String,
    pub color: String,
    pub description: String,
    pub url: Option<String>,
}

impl From<Label> for JsLabel {
    fn from(l: Label) -> Self {
        Self {
            name: l.name,
            color: l.color,
            description: l.description,
            url: l.url,
        }
    }
}

#[napi(object)]
pub struct JsComment {
    pub id: String,
    pub body: String,
    pub author: JsUser,
    pub created_at: String,
    pub updated_at: Option<String>,
    pub reply_to: Option<String>,
    pub url: Option<String>,
}

impl From<Comment> for JsComment {
    fn from(c: Comment) -> Self {
        Self {
            id: c.id,
            body: c.body,
            author: c.author.into(),
            created_at: c.created_at.to_rfc3339(),
            updated_at: dt_opt(c.updated_at),
            reply_to: c.reply_to,
            url: c.url,
        }
    }
}

#[napi(object)]
pub struct JsBranch {
    pub name: String,
    pub sha: String,
    pub protected: bool,
    pub default: bool,
    pub last_commit_date: Option<String>,
    pub last_commit_message: Option<String>,
    pub last_commit_author: Option<JsUser>,
}

impl From<Branch> for JsBranch {
    fn from(b: Branch) -> Self {
        Self {
            name: b.name,
            sha: b.sha,
            protected: b.protected,
            default: b.default,
            last_commit_date: dt_opt(b.last_commit_date),
            last_commit_message: b.last_commit_message,
            last_commit_author: b.last_commit_author.map(Into::into),
        }
    }
}

#[napi(object)]
pub struct JsTag {
    pub name: String,
    pub sha: String,
    pub message: Option<String>,
    pub created_at: Option<String>,
    pub author: Option<JsUser>,
    pub url: Option<String>,
    pub verified: bool,
}

impl From<Tag> for JsTag {
    fn from(t: Tag) -> Self {
        Self {
            name: t.name,
            sha: t.sha,
            message: t.message,
            created_at: dt_opt(t.created_at),
            author: t.author.map(Into::into),
            url: t.url,
            verified: t.verified,
        }
    }
}

#[napi(object)]
pub struct JsCommitStats {
    pub additions: f64,
    pub deletions: f64,
    pub total: f64,
}

impl From<CommitStats> for JsCommitStats {
    fn from(s: CommitStats) -> Self {
        Self {
            additions: s.additions as f64,
            deletions: s.deletions as f64,
            total: s.total as f64,
        }
    }
}

#[napi(object)]
pub struct JsCommit {
    pub sha: String,
    pub message: String,
    pub author: Option<JsUser>,
    pub committer: Option<JsUser>,
    pub created_at: Option<String>,
    pub parents: Vec<String>,
    pub url: Option<String>,
    pub verified: bool,
    pub stats: Option<JsCommitStats>,
    pub files_changed: Vec<String>,
}

impl From<Commit> for JsCommit {
    fn from(c: Commit) -> Self {
        Self {
            sha: c.sha,
            message: c.message,
            author: c.author.map(Into::into),
            committer: c.committer.map(Into::into),
            created_at: dt_opt(c.created_at),
            parents: c.parents,
            url: c.url,
            verified: c.verified,
            stats: c.stats.map(Into::into),
            files_changed: c.files_changed,
        }
    }
}

#[napi(object)]
pub struct JsDiffFile {
    pub path: String,
    pub status: String,
    pub additions: f64,
    pub deletions: f64,
    pub patch: Option<String>,
}

impl From<DiffFile> for JsDiffFile {
    fn from(f: DiffFile) -> Self {
        Self {
            path: f.path,
            status: f.status,
            additions: f.additions as f64,
            deletions: f.deletions as f64,
            patch: f.patch,
        }
    }
}

#[napi(object)]
pub struct JsCompareResult {
    pub base: String,
    pub head: String,
    pub ahead_by: Option<f64>,
    pub behind_by: Option<f64>,
    pub commits: Vec<JsCommit>,
    pub files: Vec<JsDiffFile>,
    pub total_additions: f64,
    pub total_deletions: f64,
}

impl From<CompareResult> for JsCompareResult {
    fn from(c: CompareResult) -> Self {
        Self {
            base: c.base,
            head: c.head,
            ahead_by: c.ahead_by.map(|v| v as f64),
            behind_by: c.behind_by.map(|v| v as f64),
            commits: c.commits.into_iter().map(Into::into).collect(),
            files: c.files.into_iter().map(Into::into).collect(),
            total_additions: c.total_additions as f64,
            total_deletions: c.total_deletions as f64,
        }
    }
}

#[napi(object)]
pub struct JsFileEntry {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub sha: Option<String>,
    pub size: Option<f64>,
    pub download_url: Option<String>,
}

impl From<FileEntry> for JsFileEntry {
    fn from(e: FileEntry) -> Self {
        let kind = match e.kind {
            FileKind::File => "file",
            FileKind::Dir => "dir",
            FileKind::Symlink => "symlink",
            FileKind::Submodule => "submodule",
        };
        Self {
            path: e.path,
            name: e.name,
            kind: kind.to_string(),
            sha: e.sha,
            size: e.size.map(|v| v as f64),
            download_url: e.download_url,
        }
    }
}

#[napi(object)]
pub struct JsFileContent {
    pub path: String,
    pub sha: Option<String>,
    pub size: f64,
    pub content: Buffer,
    pub text: Option<String>,
}

impl From<FileContent> for JsFileContent {
    fn from(f: FileContent) -> Self {
        let text = std::str::from_utf8(&f.bytes).ok().map(ToString::to_string);
        Self {
            path: f.path,
            sha: f.sha,
            size: f.size as f64,
            content: Buffer::from(f.bytes),
            text,
        }
    }
}

#[napi(object)]
pub struct JsIssue {
    pub number: f64,
    pub title: String,
    pub body: String,
    pub state: String,
    pub author: Option<JsUser>,
    pub assignees: Vec<JsUser>,
    pub labels: Vec<JsLabel>,
    pub milestone: Option<String>,
    pub comments_count: f64,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    pub url: Option<String>,
}

impl From<Issue> for JsIssue {
    fn from(i: Issue) -> Self {
        let state = match i.state {
            IssueState::Open => "open",
            IssueState::Closed => "closed",
        };
        Self {
            number: i.number as f64,
            title: i.title,
            body: i.body,
            state: state.to_string(),
            author: i.author.map(Into::into),
            assignees: i.assignees.into_iter().map(Into::into).collect(),
            labels: i.labels.into_iter().map(Into::into).collect(),
            milestone: i.milestone,
            comments_count: i.comments_count as f64,
            created_at: dt_opt(i.created_at),
            updated_at: dt_opt(i.updated_at),
            closed_at: dt_opt(i.closed_at),
            url: i.url,
        }
    }
}

#[napi(object)]
pub struct JsPullRequest {
    pub number: f64,
    pub title: String,
    pub body: String,
    pub state: String,
    pub draft: bool,
    pub source_branch: String,
    pub target_branch: String,
    pub author: Option<JsUser>,
    pub assignees: Vec<JsUser>,
    pub labels: Vec<JsLabel>,
    pub merged_by: Option<JsUser>,
    pub mergeable: Option<bool>,
    pub commits_count: Option<f64>,
    pub review_comments_count: Option<f64>,
    pub additions: Option<f64>,
    pub deletions: Option<f64>,
    pub changed_files: Option<f64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
    pub url: Option<String>,
}

impl From<PullRequest> for JsPullRequest {
    fn from(pr: PullRequest) -> Self {
        let state = match pr.state {
            PullRequestState::Open => "open",
            PullRequestState::Closed => "closed",
            PullRequestState::Merged => "merged",
        };
        Self {
            number: pr.number as f64,
            title: pr.title,
            body: pr.body,
            state: state.to_string(),
            draft: pr.draft,
            source_branch: pr.source_branch,
            target_branch: pr.target_branch,
            author: pr.author.map(Into::into),
            assignees: pr.assignees.into_iter().map(Into::into).collect(),
            labels: pr.labels.into_iter().map(Into::into).collect(),
            merged_by: pr.merged_by.map(Into::into),
            mergeable: pr.mergeable,
            commits_count: pr.commits_count.map(|v| v as f64),
            review_comments_count: pr.review_comments_count.map(|v| v as f64),
            additions: pr.additions.map(|v| v as f64),
            deletions: pr.deletions.map(|v| v as f64),
            changed_files: pr.changed_files.map(|v| v as f64),
            created_at: dt_opt(pr.created_at),
            updated_at: dt_opt(pr.updated_at),
            merged_at: dt_opt(pr.merged_at),
            closed_at: dt_opt(pr.closed_at),
            url: pr.url,
        }
    }
}

#[napi(object)]
pub struct JsAsset {
    pub name: String,
    pub url: String,
    pub size: f64,
    pub download_count: f64,
    pub content_type: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl From<Asset> for JsAsset {
    fn from(a: Asset) -> Self {
        Self {
            name: a.name,
            url: a.url,
            size: a.size as f64,
            download_count: a.download_count as f64,
            content_type: a.content_type,
            created_at: dt_opt(a.created_at),
            updated_at: dt_opt(a.updated_at),
        }
    }
}

#[napi(object)]
pub struct JsRelease {
    pub tag_name: String,
    pub name: String,
    pub body: String,
    pub draft: bool,
    pub prerelease: bool,
    pub target_commitish: Option<String>,
    pub author: Option<JsUser>,
    pub assets: Vec<JsAsset>,
    pub created_at: Option<String>,
    pub published_at: Option<String>,
    pub url: Option<String>,
}

impl From<Release> for JsRelease {
    fn from(r: Release) -> Self {
        Self {
            tag_name: r.tag_name,
            name: r.name,
            body: r.body,
            draft: r.draft,
            prerelease: r.prerelease,
            target_commitish: r.target_commitish,
            author: r.author.map(Into::into),
            assets: r.assets.into_iter().map(Into::into).collect(),
            created_at: dt_opt(r.created_at),
            published_at: dt_opt(r.published_at),
            url: r.url,
        }
    }
}

#[napi(object)]
pub struct JsWorkflow {
    pub id: String,
    pub name: String,
    pub path: String,
    pub state: String,
    pub badge_url: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl From<Workflow> for JsWorkflow {
    fn from(w: Workflow) -> Self {
        Self {
            id: w.id,
            name: w.name,
            path: w.path,
            state: w.state,
            badge_url: w.badge_url,
            created_at: dt_opt(w.created_at),
            updated_at: dt_opt(w.updated_at),
        }
    }
}

#[napi(object)]
pub struct JsWorkflowRun {
    pub id: String,
    pub workflow_id: String,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub branch: Option<String>,
    pub commit_sha: Option<String>,
    pub run_number: Option<f64>,
    pub url: Option<String>,
    pub logs_url: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

impl From<WorkflowRun> for JsWorkflowRun {
    fn from(w: WorkflowRun) -> Self {
        Self {
            id: w.id,
            workflow_id: w.workflow_id,
            name: w.name,
            status: w.status,
            conclusion: w.conclusion,
            branch: w.branch,
            commit_sha: w.commit_sha,
            run_number: w.run_number.map(|v| v as f64),
            url: w.url,
            logs_url: w.logs_url,
            created_at: dt_opt(w.created_at),
            updated_at: dt_opt(w.updated_at),
            started_at: dt_opt(w.started_at),
            completed_at: dt_opt(w.completed_at),
        }
    }
}

#[napi(object)]
pub struct JsLanguageStats {
    pub unit: String,
    pub languages: HashMap<String, f64>,
}

impl From<LanguageStats> for JsLanguageStats {
    fn from(l: LanguageStats) -> Self {
        let unit = match l.unit {
            LanguageUnit::Bytes => "bytes",
            LanguageUnit::Percent => "percent",
        };
        Self {
            unit: unit.to_string(),
            languages: l.languages.into_iter().collect(),
        }
    }
}

#[napi(object)]
pub struct JsRateLimit {
    pub limit: f64,
    pub remaining: f64,
    pub reset_at: Option<String>,
}

impl From<RateLimit> for JsRateLimit {
    fn from(r: RateLimit) -> Self {
        Self {
            limit: r.limit as f64,
            remaining: r.remaining as f64,
            reset_at: dt_opt(r.reset_at),
        }
    }
}

#[napi(object)]
#[derive(Default)]
pub struct JsListCommitsOptions {
    pub branch: Option<String>,
    pub author: Option<String>,
    pub path: Option<String>,
    pub limit: Option<u32>,
}

#[napi(object)]
#[derive(Default)]
pub struct JsListIssuesOptions {
    pub state: Option<String>,
    pub labels: Option<Vec<String>>,
    pub limit: Option<u32>,
}

#[napi(object)]
pub struct JsCreateIssueInput {
    pub title: String,
    pub body: Option<String>,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<String>>,
}

#[napi(object)]
#[derive(Default)]
pub struct JsListPullRequestsOptions {
    pub state: Option<String>,
    pub head_branch: Option<String>,
    pub limit: Option<u32>,
}

#[napi(object)]
pub struct JsCreatePullRequestInput {
    pub title: String,
    pub body: Option<String>,
    pub head_branch: String,
    pub base_branch: String,
    pub draft: Option<bool>,
}

#[napi(object)]
pub struct JsCreatePullRequestFromDiffInput {
    pub title: String,
    pub body: Option<String>,
    pub base_branch: String,
    pub diff: String,
    pub head_branch: Option<String>,
    pub draft: Option<bool>,
}

#[napi(object)]
pub struct JsCreateReviewCommentInput {
    pub number: u32,
    pub body: String,
    pub commit_id: String,
    pub path: String,
    pub line: u32,
}

#[napi(object)]
#[derive(Default)]
pub struct JsListReleasesOptions {
    pub include_drafts: Option<bool>,
    pub include_prereleases: Option<bool>,
    pub limit: Option<u32>,
}

#[napi(object)]
#[derive(Default)]
pub struct JsListContributorsOptions {
    pub sort_by: Option<String>,
    pub limit: Option<u32>,
}

#[napi(object)]
#[derive(Default)]
pub struct JsDownloadOptions {
    pub git_ref: Option<String>,
    pub recursive: Option<bool>,
}

fn status_state_str(s: CommitStatusState) -> String {
    match s {
        CommitStatusState::Success => "success",
        CommitStatusState::Pending => "pending",
        CommitStatusState::Failure => "failure",
        CommitStatusState::Error => "error",
        CommitStatusState::Unknown => "unknown",
    }
    .to_string()
}

#[napi(object)]
pub struct JsStatusCheck {
    pub context: String,
    pub state: String,
    pub description: Option<String>,
    pub target_url: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl From<StatusCheck> for JsStatusCheck {
    fn from(c: StatusCheck) -> Self {
        Self {
            context: c.context,
            state: status_state_str(c.state),
            description: c.description,
            target_url: c.target_url,
            created_at: dt_opt(c.created_at),
            updated_at: dt_opt(c.updated_at),
        }
    }
}

#[napi(object)]
pub struct JsCommitStatus {
    pub sha: String,
    pub state: String,
    pub checks: Vec<JsStatusCheck>,
}

impl From<CommitStatus> for JsCommitStatus {
    fn from(s: CommitStatus) -> Self {
        Self {
            sha: s.sha,
            state: status_state_str(s.state),
            checks: s.checks.into_iter().map(Into::into).collect(),
        }
    }
}

#[napi(object)]
#[derive(Default)]
pub struct JsUpdateIssueInput {
    pub title: Option<String>,
    pub body: Option<String>,
    pub state: Option<String>,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<String>>,
}

#[napi(object)]
#[derive(Default)]
pub struct JsUpdatePullRequestInput {
    pub title: Option<String>,
    pub body: Option<String>,
    pub state: Option<String>,
    pub base_branch: Option<String>,
}

#[napi(object)]
#[derive(Default)]
pub struct JsMergePullRequestInput {
    pub method: Option<String>,
    pub commit_title: Option<String>,
    pub commit_message: Option<String>,
    pub delete_branch: Option<bool>,
}

#[napi(object)]
pub struct JsCreateReleaseInput {
    pub tag_name: String,
    pub name: Option<String>,
    pub body: Option<String>,
    pub target_commitish: Option<String>,
    pub draft: Option<bool>,
    pub prerelease: Option<bool>,
}

#[napi(object)]
pub struct JsWorkflowStep {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub number: Option<f64>,
}

impl From<WorkflowStep> for JsWorkflowStep {
    fn from(s: WorkflowStep) -> Self {
        Self {
            name: s.name,
            status: s.status,
            conclusion: s.conclusion,
            number: s.number.map(|v| v as f64),
        }
    }
}

#[napi(object)]
pub struct JsWorkflowJob {
    pub id: String,
    pub run_id: String,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub runner_name: Option<String>,
    pub url: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub steps: Vec<JsWorkflowStep>,
}

impl From<WorkflowJob> for JsWorkflowJob {
    fn from(j: WorkflowJob) -> Self {
        Self {
            id: j.id,
            run_id: j.run_id,
            name: j.name,
            status: j.status,
            conclusion: j.conclusion,
            runner_name: j.runner_name,
            url: j.url,
            started_at: dt_opt(j.started_at),
            completed_at: dt_opt(j.completed_at),
            steps: j.steps.into_iter().map(Into::into).collect(),
        }
    }
}

#[napi(object)]
#[derive(Default)]
pub struct JsListWorkflowRunsOptions {
    pub workflow_id: Option<String>,
    pub branch: Option<String>,
    pub status: Option<String>,
    pub limit: Option<u32>,
}

#[napi(object)]
pub struct JsDispatchWorkflowInput {
    pub workflow_id: String,
    pub git_ref: Option<String>,
    pub inputs: Option<HashMap<String, String>>,
}

#[napi(object)]
pub struct JsCreateLabelInput {
    pub name: String,
    pub color: String,
    pub description: Option<String>,
}

#[napi(object)]
pub struct JsMilestone {
    pub number: f64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub open_issues: Option<f64>,
    pub closed_issues: Option<f64>,
    pub due_on: Option<String>,
    pub url: Option<String>,
}

impl From<Milestone> for JsMilestone {
    fn from(m: Milestone) -> Self {
        Self {
            number: m.number as f64,
            title: m.title,
            description: m.description,
            state: m.state,
            open_issues: m.open_issues.map(|v| v as f64),
            closed_issues: m.closed_issues.map(|v| v as f64),
            due_on: dt_opt(m.due_on),
            url: m.url,
        }
    }
}

#[napi(object)]
pub struct JsCreateMilestoneInput {
    pub title: String,
    pub description: Option<String>,
    pub due_on: Option<String>,
}

#[napi(object)]
pub struct JsReaction {
    pub id: Option<String>,
    pub content: String,
    pub user: Option<JsUser>,
    pub created_at: Option<String>,
}

impl From<Reaction> for JsReaction {
    fn from(r: Reaction) -> Self {
        Self {
            id: r.id,
            content: r.content,
            user: r.user.map(Into::into),
            created_at: dt_opt(r.created_at),
        }
    }
}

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
    pub async fn get_info(&self) -> NapiResult<JsRepoInfo> {
        self.inner
            .get_info()
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_owner_user(&self) -> NapiResult<JsUser> {
        self.inner
            .get_owner_user()
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_languages(&self) -> NapiResult<JsLanguageStats> {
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
    ) -> NapiResult<Vec<JsUser>> {
        let o = options.unwrap_or_default();
        let sort_by = match o.sort_by.as_deref() {
            Some("name") => ContributorSort::Name,
            _ => ContributorSort::Commits,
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
    pub async fn get_rate_limit(&self) -> NapiResult<Option<JsRateLimit>> {
        let rl = self.inner.get_rate_limit().await.map_err(to_napi_err)?;
        Ok(rl.map(Into::into))
    }

    #[napi]
    pub async fn get_branch(&self, name: String) -> NapiResult<JsBranch> {
        self.inner
            .get_branch(&name)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_branches(&self) -> NapiResult<Vec<JsBranch>> {
        let items = self.inner.list_branches().await.map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn create_branch(&self, name: String, base_commit: String) -> NapiResult<JsBranch> {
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
    ) -> NapiResult<JsCompareResult> {
        self.inner
            .compare_branches(&base, &head)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_tag(&self, name: String) -> NapiResult<JsTag> {
        self.inner
            .get_tag(&name)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_tags(&self) -> NapiResult<Vec<JsTag>> {
        let items = self.inner.list_tags().await.map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn get_commit(&self, sha: String) -> NapiResult<JsCommit> {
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
    ) -> NapiResult<Vec<JsCommit>> {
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

    #[napi]
    pub async fn search_commits(
        &self,
        query: String,
        options: Option<JsListCommitsOptions>,
    ) -> NapiResult<Vec<JsCommit>> {
        let o = options.unwrap_or_default();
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
    ) -> NapiResult<JsFileContent> {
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
    ) -> NapiResult<Vec<JsFileEntry>> {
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
    ) -> NapiResult<Vec<String>> {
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
    pub async fn get_issue(&self, number: u32) -> NapiResult<JsIssue> {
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
    ) -> NapiResult<Vec<JsIssue>> {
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
    pub async fn create_issue(&self, input: JsCreateIssueInput) -> NapiResult<JsIssue> {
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
    pub async fn add_issue_comment(&self, number: u32, body: String) -> NapiResult<JsComment> {
        self.inner
            .add_issue_comment(u64::from(number), &body)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_pull_request(&self, number: u32) -> NapiResult<JsPullRequest> {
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
    ) -> NapiResult<Vec<JsPullRequest>> {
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
    ) -> NapiResult<JsPullRequest> {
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

    #[napi]
    pub async fn create_pull_request_from_diff(
        &self,
        input: JsCreatePullRequestFromDiffInput,
    ) -> NapiResult<JsPullRequest> {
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
    pub async fn add_pr_comment(&self, number: u32, body: String) -> NapiResult<JsComment> {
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
    ) -> NapiResult<JsComment> {
        self.inner
            .add_pr_review_comment(&CreatePullRequestReviewComment {
                number: u64::from(input.number),
                body: input.body,
                commit_id: input.commit_id,
                path: input.path,
                line: u64::from(input.line),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_release(&self, tag: String) -> NapiResult<JsRelease> {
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
    ) -> NapiResult<JsRelease> {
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
    ) -> NapiResult<Vec<JsRelease>> {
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
    pub async fn list_workflows(&self) -> NapiResult<Vec<JsWorkflow>> {
        let items = self.inner.list_workflows().await.map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn get_workflow(&self, workflow_id: String) -> NapiResult<JsWorkflow> {
        self.inner
            .get_workflow(&workflow_id)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn get_workflow_run(&self, run_id: String) -> NapiResult<JsWorkflowRun> {
        self.inner
            .get_workflow_run(&run_id)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_workflow_runs(
        &self,
        options: Option<JsListWorkflowRunsOptions>,
    ) -> NapiResult<Vec<JsWorkflowRun>> {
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
    pub async fn list_workflow_jobs(&self, run_id: String) -> NapiResult<Vec<JsWorkflowJob>> {
        let items = self
            .inner
            .list_workflow_jobs(&run_id)
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn get_job_logs(&self, job_id: String) -> NapiResult<String> {
        self.inner.get_job_logs(&job_id).await.map_err(to_napi_err)
    }

    #[napi]
    pub async fn dispatch_workflow(&self, input: JsDispatchWorkflowInput) -> NapiResult<()> {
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
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn rerun_workflow_run(
        &self,
        run_id: String,
        failed_only: Option<bool>,
    ) -> NapiResult<()> {
        self.inner
            .rerun_workflow_run(&run_id, failed_only.unwrap_or(false))
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn cancel_workflow_run(&self, run_id: String) -> NapiResult<()> {
        self.inner
            .cancel_workflow_run(&run_id)
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_labels(&self) -> NapiResult<Vec<JsLabel>> {
        let items = self.inner.list_labels().await.map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn create_label(&self, input: JsCreateLabelInput) -> NapiResult<JsLabel> {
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
    pub async fn delete_label(&self, name: String) -> NapiResult<()> {
        self.inner.delete_label(&name).await.map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_milestones(&self, state: Option<String>) -> NapiResult<Vec<JsMilestone>> {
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
    pub async fn create_milestone(&self, input: JsCreateMilestoneInput) -> NapiResult<JsMilestone> {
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
    pub async fn get_commit_status(&self, git_ref: String) -> NapiResult<JsCommitStatus> {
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
    ) -> NapiResult<JsIssue> {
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
    pub async fn list_issue_comments(&self, number: u32) -> NapiResult<Vec<JsComment>> {
        let items = self
            .inner
            .list_issue_comments(u64::from(number))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn list_issue_reactions(&self, number: u32) -> NapiResult<Vec<JsReaction>> {
        let items = self
            .inner
            .list_issue_reactions(u64::from(number))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn add_issue_reaction(&self, number: u32, content: String) -> NapiResult<JsReaction> {
        self.inner
            .add_issue_reaction(u64::from(number), &content)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn remove_issue_reaction(&self, number: u32, reaction: String) -> NapiResult<()> {
        self.inner
            .remove_issue_reaction(u64::from(number), &reaction)
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_pr_reactions(&self, number: u32) -> NapiResult<Vec<JsReaction>> {
        let items = self
            .inner
            .list_pr_reactions(u64::from(number))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn add_pr_reaction(&self, number: u32, content: String) -> NapiResult<JsReaction> {
        self.inner
            .add_pr_reaction(u64::from(number), &content)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn remove_pr_reaction(&self, number: u32, reaction: String) -> NapiResult<()> {
        self.inner
            .remove_pr_reaction(u64::from(number), &reaction)
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn update_pull_request(
        &self,
        number: u32,
        input: JsUpdatePullRequestInput,
    ) -> NapiResult<JsPullRequest> {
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
    pub async fn list_pr_files(&self, number: u32) -> NapiResult<Vec<JsDiffFile>> {
        let items = self
            .inner
            .list_pr_files(u64::from(number))
            .await
            .map_err(to_napi_err)?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    #[napi]
    pub async fn get_pr_diff(&self, number: u32) -> NapiResult<String> {
        self.inner
            .get_pr_diff(u64::from(number))
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_pr_comments(&self, number: u32) -> NapiResult<Vec<JsComment>> {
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
    ) -> NapiResult<JsComment> {
        let event: ReviewEvent = event.parse().map_err(to_napi_err)?;
        self.inner
            .submit_pr_review(
                u64::from(number),
                &SubmitReview {
                    event,
                    body: body.unwrap_or_default(),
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
    ) -> NapiResult<()> {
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
                },
            )
            .await
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn create_release(&self, input: JsCreateReleaseInput) -> NapiResult<JsRelease> {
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
    ) -> NapiResult<JsAsset> {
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
    ) -> NapiResult<JsAsset> {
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
    ) -> NapiResult<Vec<JsIssue>> {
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
    ) -> NapiResult<Vec<JsCodeSearchResult>> {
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
    ) -> NapiResult<serde_json::Value> {
        self.inner
            .request_json(&method, &path, body.as_ref())
            .await
            .map_err(to_napi_err)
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
    pub async fn get_user(&self) -> NapiResult<JsUser> {
        self.inner
            .get_user()
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn list_repositories(&self, limit: Option<u32>) -> NapiResult<Vec<JsRepoInfo>> {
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
    pub async fn create_repository(
        &self,
        name: String,
        description: Option<String>,
        private: Option<bool>,
    ) -> NapiResult<JsRepoInfo> {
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
    pub async fn delete_repository(&self, name: String) -> NapiResult<()> {
        self.inner
            .delete_repository(&name)
            .await
            .map_err(to_napi_err)
    }
}

#[napi]
pub fn open(target: String, options: Option<JsClientOptions>) -> NapiResult<JsRepository> {
    let opts = build_opts(options)?;
    let inner = githarbor::open(&target, opts).map_err(to_napi_err)?;
    Ok(JsRepository { inner })
}

#[napi]
pub async fn open_auto(
    target: String,
    options: Option<JsClientOptions>,
) -> NapiResult<JsRepository> {
    let opts = build_opts(options)?;
    let inner = githarbor::open_auto(&target, opts)
        .await
        .map_err(to_napi_err)?;
    Ok(JsRepository { inner })
}

#[napi]
pub fn open_local(
    path: Option<String>,
    remote: Option<String>,
    options: Option<JsClientOptions>,
) -> NapiResult<JsRepository> {
    let opts = build_opts(options)?;
    let inner = githarbor::open_local(path.as_deref().unwrap_or("."), remote.as_deref(), opts)
        .map_err(to_napi_err)?;
    Ok(JsRepository { inner })
}

#[napi]
pub fn open_owner(url: String, options: Option<JsClientOptions>) -> NapiResult<JsOwner> {
    let opts = build_opts(options)?;
    let inner = githarbor::open_owner(&url, opts).map_err(to_napi_err)?;
    Ok(JsOwner { inner })
}

#[napi(object)]
pub struct JsWorkspaceChange {
    pub path: String,
    pub kind: String,
    pub staged: bool,
}

impl From<WorkspaceChange> for JsWorkspaceChange {
    fn from(c: WorkspaceChange) -> Self {
        let kind = match c.kind {
            WorkspaceChangeKind::Added => "added",
            WorkspaceChangeKind::Modified => "modified",
            WorkspaceChangeKind::Deleted => "deleted",
            WorkspaceChangeKind::Renamed => "renamed",
            WorkspaceChangeKind::Untracked => "untracked",
        };
        Self {
            path: c.path,
            kind: kind.to_string(),
            staged: c.staged,
        }
    }
}

#[napi(object)]
pub struct JsWorkspaceStatus {
    pub root: String,
    pub branch: Option<String>,
    pub head_sha: Option<String>,
    pub dirty: bool,
    pub changes: Vec<JsWorkspaceChange>,
    pub remote_name: String,
    pub remote_url: String,
    pub forge: String,
    pub owner: String,
    pub name: String,
}

impl From<WorkspaceStatus> for JsWorkspaceStatus {
    fn from(s: WorkspaceStatus) -> Self {
        Self {
            root: s.root,
            branch: s.branch,
            head_sha: s.head_sha,
            dirty: s.dirty,
            changes: s.changes.into_iter().map(Into::into).collect(),
            remote_name: s.remote_name,
            remote_url: s.remote_url,
            forge: s.forge.to_string(),
            owner: s.owner,
            name: s.name,
        }
    }
}

#[napi(object)]
pub struct JsCreatePrFromCurrentBranchInput {
    pub title: String,
    pub body: Option<String>,
    pub base_branch: Option<String>,
    pub draft: Option<bool>,
}

#[napi(object)]
pub struct JsCreatePrFromLocalDiffInput {
    pub title: String,
    pub body: Option<String>,
    pub base_branch: Option<String>,
    pub head_branch: Option<String>,
    pub draft: Option<bool>,
    pub include_untracked: Option<bool>,
}

#[napi(js_name = "Workspace")]
pub struct JsWorkspace {
    inner: Workspace,
}

#[napi]
impl JsWorkspace {
    #[napi(getter)]
    pub fn root(&self) -> String {
        self.inner.root().display().to_string()
    }

    #[napi(getter)]
    pub fn remote_name(&self) -> String {
        self.inner.remote_name().to_string()
    }

    #[napi(getter)]
    pub fn remote_url(&self) -> String {
        self.inner.remote_url().to_string()
    }

    #[napi(getter)]
    pub fn remote(&self) -> JsRepository {
        JsRepository {
            inner: self.inner.remote().clone(),
        }
    }

    #[napi]
    pub fn current_branch(&self) -> NapiResult<Option<String>> {
        self.inner.current_branch().map_err(to_napi_err)
    }

    #[napi]
    pub fn head_sha(&self) -> NapiResult<Option<String>> {
        self.inner.head_sha().map_err(to_napi_err)
    }

    #[napi]
    pub fn local_branches(&self) -> NapiResult<Vec<String>> {
        self.inner.local_branches().map_err(to_napi_err)
    }

    #[napi]
    pub fn local_tags(&self) -> NapiResult<Vec<String>> {
        self.inner.local_tags().map_err(to_napi_err)
    }

    #[napi]
    pub fn is_dirty(&self) -> NapiResult<bool> {
        self.inner.is_dirty().map_err(to_napi_err)
    }

    #[napi]
    pub fn status(&self) -> NapiResult<JsWorkspaceStatus> {
        self.inner.status().map(Into::into).map_err(to_napi_err)
    }

    #[napi]
    pub fn local_diff(
        &self,
        base_ref: Option<String>,
        include_untracked: Option<bool>,
    ) -> NapiResult<String> {
        self.inner
            .local_diff(base_ref.as_deref(), include_untracked.unwrap_or(false))
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn current_pr(&self) -> NapiResult<Option<JsPullRequest>> {
        let pr = self.inner.current_pr().await.map_err(to_napi_err)?;
        Ok(pr.map(Into::into))
    }

    #[napi]
    pub async fn current_status(&self) -> NapiResult<JsCommitStatus> {
        self.inner
            .current_status()
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn create_pr_from_current_branch(
        &self,
        input: JsCreatePrFromCurrentBranchInput,
    ) -> NapiResult<JsPullRequest> {
        self.inner
            .create_pr_from_current_branch(&CreatePrFromCurrentBranch {
                title: input.title,
                body: input.body.unwrap_or_default(),
                base_branch: input.base_branch,
                draft: input.draft.unwrap_or(false),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn create_pr_from_local_diff(
        &self,
        input: JsCreatePrFromLocalDiffInput,
    ) -> NapiResult<JsPullRequest> {
        self.inner
            .create_pr_from_local_diff(&CreatePrFromLocalDiff {
                title: input.title,
                body: input.body.unwrap_or_default(),
                base_branch: input.base_branch,
                head_branch: input.head_branch,
                draft: input.draft.unwrap_or(false),
                include_untracked: input.include_untracked.unwrap_or(false),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }
}

#[napi]
pub fn open_workspace(
    path: Option<String>,
    remote: Option<String>,
    options: Option<JsClientOptions>,
) -> NapiResult<JsWorkspace> {
    let opts = build_opts(options)?;
    let inner = githarbor::open_workspace(path.as_deref().unwrap_or("."), remote.as_deref(), opts)
        .map_err(to_napi_err)?;
    Ok(JsWorkspace { inner })
}

#[napi]
pub async fn open_workspace_auto(
    path: Option<String>,
    remote: Option<String>,
    options: Option<JsClientOptions>,
) -> NapiResult<JsWorkspace> {
    let opts = build_opts(options)?;
    let inner =
        githarbor::open_workspace_auto(path.as_deref().unwrap_or("."), remote.as_deref(), opts)
            .await
            .map_err(to_napi_err)?;
    Ok(JsWorkspace { inner })
}

#[napi]
pub fn resolve_local_remote(path: Option<String>, remote: Option<String>) -> NapiResult<String> {
    githarbor::resolve_local_remote(path.as_deref().unwrap_or("."), remote.as_deref())
        .map_err(to_napi_err)
}

#[napi]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
