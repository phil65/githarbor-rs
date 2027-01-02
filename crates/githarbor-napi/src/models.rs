use std::collections::HashMap;

use githarbor::*;
use napi::bindgen_prelude::{Buffer, Either};
use napi_derive::napi;

use crate::{JsWorkspaceStatus, dt_opt};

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
    pub visibility: Option<String>,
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
            visibility: i.visibility.map(|v| v.to_string()),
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
    pub head_sha: Option<String>,
    pub head_repo: Option<String>,
    pub from_fork: Option<bool>,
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
    pub visibility: Option<String>,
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
            head_sha: pr.head_sha,
            head_repo: pr.head_repo,
            from_fork: pr.from_fork,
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
            visibility: pr.visibility.map(|v| v.to_string()),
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

/// The searches of the forges have no filter for the author.
#[napi(object)]
#[derive(Default)]
pub struct JsSearchCommitsOptions {
    pub branch: Option<String>,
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
pub struct JsCommitFilesInput {
    pub branch: String,
    /// The commit the branch must be at: a full SHA or a prefix of at least 7 digits.
    pub expected_head_sha: String,
    pub message: String,
    /// Files to create or replace, by their path in the repository.
    pub write: Option<HashMap<String, Either<String, Buffer>>>,
    /// Paths of files to delete.
    pub delete: Option<Vec<String>>,
}

impl From<JsCommitFilesInput> for CommitFiles {
    fn from(input: JsCommitFilesInput) -> Self {
        let mut writes: Vec<_> = input.write.unwrap_or_default().into_iter().collect();
        writes.sort_by(|a, b| a.0.cmp(&b.0));
        let writes = writes.into_iter().map(|(path, content)| FileChange::Write {
            path,
            content: match content {
                Either::A(text) => text.into_bytes(),
                Either::B(bytes) => bytes.into(),
            },
        });
        let deletes = input.delete.unwrap_or_default().into_iter();
        Self {
            branch: input.branch,
            expected_head_sha: input.expected_head_sha,
            message: input.message,
            changes: writes
                .chain(deletes.map(|path| FileChange::Delete { path }))
                .collect(),
        }
    }
}

#[napi(object)]
pub struct JsCreateReviewCommentInput {
    pub number: u32,
    pub body: String,
    pub commit_id: String,
    pub path: String,
    /// Line, or last line of a range.
    pub line: u32,
    /// First line of a range.
    pub start_line: Option<u32>,
    /// "new" (default), or "old" for removed lines, with line numbers of the old file.
    pub side: Option<String>,
}

/// Comment on a line, or on the lines `startLine` to `line`, as part of a review.
#[napi(object)]
pub struct JsReviewLineComment {
    pub path: String,
    /// Line, or last line of a range.
    pub line: u32,
    /// First line of a range.
    pub start_line: Option<u32>,
    /// "new" (default), or "old" for removed lines, with line numbers of the old file.
    pub side: Option<String>,
    pub body: String,
}

pub(crate) fn diff_side(side: Option<&str>) -> napi::Result<DiffSide> {
    side.map_or(Ok(DiffSide::default()), |s| {
        s.parse().map_err(crate::to_napi_err)
    })
}

impl JsReviewLineComment {
    pub(crate) fn into_core(self) -> napi::Result<ReviewLineComment> {
        Ok(ReviewLineComment {
            side: diff_side(self.side.as_deref())?,
            path: self.path,
            line: u64::from(self.line),
            start_line: self.start_line.map(u64::from),
            body: self.body,
        })
    }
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
    /// Merge only this head commit (full SHA or at least 7 characters); another head rejects with
    /// the `code` `Cancelled`.
    pub expected_head_sha: Option<String>,
}

#[napi(object)]
#[derive(Default)]
pub struct JsSubmitReviewOptions {
    /// Comments on lines of the diff, posted together with the review.
    pub comments: Option<Vec<JsReviewLineComment>>,
    /// Review only this head commit (full SHA or at least 7 characters); another head rejects with
    /// the `code` `Cancelled`.
    pub expected_head_sha: Option<String>,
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
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

impl From<WorkflowStep> for JsWorkflowStep {
    fn from(s: WorkflowStep) -> Self {
        Self {
            name: s.name,
            status: s.status,
            conclusion: s.conclusion,
            number: s.number.map(|v| v as f64),
            started_at: dt_opt(s.started_at),
            completed_at: dt_opt(s.completed_at),
        }
    }
}

#[napi(object)]
pub struct JsJobAnnotation {
    pub path: Option<String>,
    pub start_line: Option<f64>,
    pub end_line: Option<f64>,
    pub level: Option<String>,
    pub title: Option<String>,
    pub message: String,
}

impl From<JobAnnotation> for JsJobAnnotation {
    fn from(a: JobAnnotation) -> Self {
        Self {
            path: a.path,
            start_line: a.start_line.map(|v| v as f64),
            end_line: a.end_line.map(|v| v as f64),
            level: a.level,
            title: a.title,
            message: a.message,
        }
    }
}

#[napi(object)]
pub struct JsDispatchedRun {
    pub run_id: Option<String>,
    pub url: Option<String>,
}

impl From<DispatchedRun> for JsDispatchedRun {
    fn from(d: DispatchedRun) -> Self {
        Self {
            run_id: d.run_id,
            url: d.url,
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
pub struct JsReview {
    pub id: String,
    #[napi(ts_type = "'approved' | 'changes_requested' | 'commented' | 'dismissed'")]
    pub state: String,
    pub body: String,
    pub author: JsUser,
    pub submitted_at: Option<String>,
    pub commit_sha: Option<String>,
    pub url: Option<String>,
}

impl From<Review> for JsReview {
    fn from(r: Review) -> Self {
        Self {
            id: r.id,
            state: r.state,
            body: r.body,
            author: r.author.into(),
            submitted_at: dt_opt(r.submitted_at),
            commit_sha: r.commit_sha,
            url: r.url,
        }
    }
}

#[napi(object)]
pub struct JsPush {
    /// Not set for a push to more than three branches or tags at once on GitLab.
    pub branch: Option<String>,
    /// Not set when the branch is new.
    pub before: Option<String>,
    pub after: Option<String>,
    pub forced: Option<bool>,
    pub author: Option<JsUser>,
}

impl From<Push> for JsPush {
    fn from(p: Push) -> Self {
        Self {
            branch: p.branch,
            before: p.before,
            after: p.after,
            forced: p.forced,
            author: p.author.map(Into::into),
        }
    }
}

#[napi(object)]
pub struct JsForgeEvent {
    /// The same event always has the same id, also when it is delivered twice.
    pub id: String,
    #[napi(
        ts_type = "'pull_request.opened' | 'pull_request.updated' | 'pull_request.merged' | 'pull_request.closed' | 'workflow_run.completed' | 'issue.commented' | 'pull_request.commented' | 'pull_request.reviewed' | 'release.published' | 'branch.pushed'"
    )]
    pub kind: String,
    pub timestamp: String,
    pub pull_request: Option<JsPullRequest>,
    pub workflow_run: Option<JsWorkflowRun>,
    /// Of the issue or pull request.
    pub number: Option<f64>,
    pub comment: Option<JsComment>,
    pub review: Option<JsReview>,
    pub release: Option<JsRelease>,
    pub push: Option<JsPush>,
}

impl From<ForgeEvent> for JsForgeEvent {
    fn from(e: ForgeEvent) -> Self {
        Self {
            id: e.id,
            kind: e.kind.to_string(),
            timestamp: e.timestamp.to_rfc3339(),
            pull_request: e.pull_request.map(Into::into),
            workflow_run: e.workflow_run.map(Into::into),
            number: e.number.map(|n| n as f64),
            comment: e.comment.map(Into::into),
            review: e.review.map(Into::into),
            release: e.release.map(Into::into),
            push: e.push.map(Into::into),
        }
    }
}

#[napi(object)]
pub struct JsEventPage {
    pub events: Vec<JsForgeEvent>,
    pub cursor: String,
    pub has_more: bool,
    pub truncated: bool,
    pub next_poll_secs: u32,
}

impl From<EventPage> for JsEventPage {
    fn from(p: EventPage) -> Self {
        Self {
            events: p.events.into_iter().map(Into::into).collect(),
            cursor: p.cursor,
            has_more: p.has_more,
            truncated: p.truncated,
            next_poll_secs: p.next_poll_secs as u32,
        }
    }
}

#[napi(object)]
#[derive(Default)]
pub struct JsPollEventsOptions {
    /// Empty: the first four `pull_request` kinds and `workflow_run.completed`. The others have to be
    /// named. `eventKinds` is what the forge supports.
    pub kinds: Option<Vec<String>>,
    /// Cursor of the previous page. Without one, the first page only has the cursor to start from.
    pub cursor: Option<String>,
    pub limit: Option<u32>,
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

#[napi(object)]
pub struct JsReviewThread {
    pub id: String,
    pub path: Option<String>,
    pub line: Option<f64>,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub comments: Vec<JsComment>,
}

impl From<ReviewThread> for JsReviewThread {
    fn from(t: ReviewThread) -> Self {
        Self {
            id: t.id,
            path: t.path,
            line: t.line.map(|v| v as f64),
            is_resolved: t.is_resolved,
            is_outdated: t.is_outdated,
            comments: t.comments.into_iter().map(Into::into).collect(),
        }
    }
}

#[napi(object)]
pub struct JsWorkflowArtifact {
    pub id: String,
    pub name: String,
    pub size_in_bytes: Option<f64>,
    pub expired: bool,
    pub download_url: Option<String>,
    pub created_at: Option<String>,
    pub expires_at: Option<String>,
}

impl From<WorkflowArtifact> for JsWorkflowArtifact {
    fn from(a: WorkflowArtifact) -> Self {
        Self {
            id: a.id,
            name: a.name,
            size_in_bytes: a.size_in_bytes.map(|v| v as f64),
            expired: a.expired,
            download_url: a.download_url,
            created_at: dt_opt(a.created_at),
            expires_at: dt_opt(a.expires_at),
        }
    }
}

#[napi(object)]
#[derive(Default)]
pub struct JsPrContextOptions {
    pub include_diff: Option<bool>,
    pub max_diff_bytes: Option<u32>,
    pub unresolved_threads_only: Option<bool>,
}

#[napi(object)]
pub struct JsPrContext {
    pub pr: JsPullRequest,
    pub status: Option<JsCommitStatus>,
    pub files: Vec<JsDiffFile>,
    pub review_threads: Vec<JsReviewThread>,
    pub diff: Option<String>,
    pub diff_truncated: bool,
    pub diff_total_bytes: f64,
    /// Head commit that `files` and `diff` are of, when that is known and both could be read.
    pub diff_head_sha: Option<String>,
    pub warnings: Vec<String>,
}

impl From<PrContext> for JsPrContext {
    fn from(c: PrContext) -> Self {
        Self {
            pr: c.pr.into(),
            status: c.status.map(Into::into),
            files: c.files.into_iter().map(Into::into).collect(),
            review_threads: c.review_threads.into_iter().map(Into::into).collect(),
            diff: c.diff,
            diff_truncated: c.diff_truncated,
            diff_total_bytes: c.diff_total_bytes as f64,
            diff_head_sha: c.diff_head_sha,
            warnings: c.warnings,
        }
    }
}

#[napi(object)]
#[derive(Default)]
pub struct JsCiTriageOptions {
    pub run_id: Option<String>,
    pub branch: Option<String>,
    /// Log slicing mode: `"error"` (default: 50 lines / 8 KiB) or `"tail"` (200 lines / 16 KiB).
    pub log_mode: Option<String>,
    pub max_failed_jobs: Option<u32>,
    pub max_log_bytes_per_job: Option<u32>,
    pub max_log_lines_per_job: Option<u32>,
    pub strip_ansi: Option<bool>,
}

#[napi(object)]
pub struct JsFailedJobSummary {
    pub job: JsWorkflowJob,
    pub failed_steps: Vec<String>,
    pub runner_failed: bool,
    pub annotations: Vec<JsJobAnnotation>,
    pub failed_tests: Vec<String>,
    pub skipped_failed_tests: u32,
    pub log_excerpt: Option<String>,
    pub log_truncated: bool,
    pub log_total_bytes: f64,
}

impl From<FailedJobSummary> for JsFailedJobSummary {
    fn from(f: FailedJobSummary) -> Self {
        Self {
            job: f.job.into(),
            failed_steps: f.failed_steps,
            runner_failed: f.runner_failed,
            annotations: f.annotations.into_iter().map(Into::into).collect(),
            failed_tests: f.failed_tests,
            skipped_failed_tests: f.skipped_failed_tests as u32,
            log_excerpt: f.log_excerpt,
            log_truncated: f.log_truncated,
            log_total_bytes: f.log_total_bytes as f64,
        }
    }
}

#[napi(object)]
pub struct JsCiTriage {
    pub run: Option<JsWorkflowRun>,
    pub total_jobs: u32,
    pub failed_job_count: u32,
    pub failed_jobs: Vec<JsFailedJobSummary>,
    pub skipped_failed_jobs: u32,
    pub warnings: Vec<String>,
}

impl From<CiTriage> for JsCiTriage {
    fn from(t: CiTriage) -> Self {
        Self {
            run: t.run.map(Into::into),
            total_jobs: t.total_jobs as u32,
            failed_job_count: t.failed_job_count as u32,
            failed_jobs: t.failed_jobs.into_iter().map(Into::into).collect(),
            skipped_failed_jobs: t.skipped_failed_jobs as u32,
            warnings: t.warnings,
        }
    }
}

#[napi(object)]
#[derive(Default)]
pub struct JsWorkspaceBriefOptions {
    pub include_ci_triage: Option<bool>,
    pub max_failed_jobs: Option<u32>,
    pub max_log_bytes_per_job: Option<u32>,
    pub max_log_lines_per_job: Option<u32>,
}

#[napi(object)]
pub struct JsWorkspaceBrief {
    pub status: JsWorkspaceStatus,
    pub pr: Option<JsPullRequest>,
    pub commit_status: Option<JsCommitStatus>,
    pub unresolved_review_threads: Vec<JsReviewThread>,
    pub ci_triage: Option<JsCiTriage>,
    pub warnings: Vec<String>,
}

impl From<WorkspaceBrief> for JsWorkspaceBrief {
    fn from(b: WorkspaceBrief) -> Self {
        Self {
            status: b.status.into(),
            pr: b.pr.map(Into::into),
            commit_status: b.commit_status.map(Into::into),
            unresolved_review_threads: b
                .unresolved_review_threads
                .into_iter()
                .map(Into::into)
                .collect(),
            ci_triage: b.ci_triage.map(Into::into),
            warnings: b.warnings,
        }
    }
}

#[napi(object)]
#[derive(Default)]
pub struct JsListRepoSummariesOptions {
    pub limit: Option<u32>,
    pub exclude_forks: Option<bool>,
    pub include_archived: Option<bool>,
    pub max_prs_per_repo: Option<u32>,
    pub max_issues_per_repo: Option<u32>,
    pub max_workflows_per_repo: Option<u32>,
    /// Map of lowercase `full_name` -> RFC 3339 timestamp for REST dirty-gate skipping.
    pub known_updated_at: Option<HashMap<String, String>>,
    pub concurrency: Option<u32>,
}

#[napi(object)]
pub struct JsPullRequestBrief {
    pub number: f64,
    pub title: String,
    pub draft: bool,
    pub author: Option<String>,
    pub review_decision: Option<String>,
    pub ci_state: String,
    pub updated_at: Option<String>,
    pub url: Option<String>,
    pub visibility: Option<String>,
}

impl From<PullRequestBrief> for JsPullRequestBrief {
    fn from(p: PullRequestBrief) -> Self {
        Self {
            number: p.number as f64,
            title: p.title,
            draft: p.draft,
            author: p.author,
            review_decision: p.review_decision,
            ci_state: status_state_str(p.ci_state),
            updated_at: dt_opt(p.updated_at),
            url: p.url,
            visibility: p.visibility.map(|v| v.to_string()),
        }
    }
}

#[napi(object)]
pub struct JsIssueBrief {
    pub number: f64,
    pub title: String,
    pub author: Option<String>,
    pub labels: Vec<JsLabel>,
    pub updated_at: Option<String>,
    pub url: Option<String>,
    pub visibility: Option<String>,
}

impl From<IssueBrief> for JsIssueBrief {
    fn from(i: IssueBrief) -> Self {
        Self {
            number: i.number as f64,
            title: i.title,
            author: i.author,
            labels: i.labels.into_iter().map(Into::into).collect(),
            updated_at: dt_opt(i.updated_at),
            url: i.url,
            visibility: i.visibility.map(|v| v.to_string()),
        }
    }
}

#[napi(object)]
pub struct JsReleaseBrief {
    pub tag_name: String,
    pub name: Option<String>,
    pub prerelease: bool,
    pub commit_sha: Option<String>,
    pub published_at: Option<String>,
    pub url: Option<String>,
}

impl From<ReleaseBrief> for JsReleaseBrief {
    fn from(r: ReleaseBrief) -> Self {
        Self {
            tag_name: r.tag_name,
            name: r.name,
            prerelease: r.prerelease,
            commit_sha: r.commit_sha,
            published_at: dt_opt(r.published_at),
            url: r.url,
        }
    }
}

#[napi(object)]
pub struct JsCommitBrief {
    pub sha: String,
    pub headline: String,
    pub author: Option<String>,
    pub committed_at: Option<String>,
    pub url: Option<String>,
}

impl From<CommitBrief> for JsCommitBrief {
    fn from(c: CommitBrief) -> Self {
        Self {
            sha: c.sha,
            headline: c.headline,
            author: c.author,
            committed_at: dt_opt(c.committed_at),
            url: c.url,
        }
    }
}

#[napi(object)]
pub struct JsRepoSummary {
    pub forge: String,
    pub info: JsRepoInfo,
    pub languages: Vec<String>,
    pub head_commit: Option<JsCommitBrief>,
    pub ci_state: String,
    pub workflows: Vec<JsWorkflowRun>,
    pub latest_release: Option<JsReleaseBrief>,
    pub unreleased_commits: Option<f64>,
    pub unreleased_capped: bool,
    pub open_pr_count: f64,
    pub open_prs: Vec<JsPullRequestBrief>,
    pub open_issue_count: f64,
    pub open_issues: Vec<JsIssueBrief>,
    pub unchanged: bool,
    /// What could not be read; the matching fields are then empty because of the error.
    pub warnings: Vec<String>,
}

impl From<RepoSummary> for JsRepoSummary {
    fn from(s: RepoSummary) -> Self {
        Self {
            forge: s.forge.to_string(),
            info: s.info.into(),
            languages: s.languages,
            head_commit: s.head_commit.map(Into::into),
            ci_state: status_state_str(s.ci_state),
            workflows: s.workflows.into_iter().map(Into::into).collect(),
            latest_release: s.latest_release.map(Into::into),
            unreleased_commits: s.unreleased_commits.map(|v| v as f64),
            unreleased_capped: s.unreleased_capped,
            open_pr_count: s.open_pr_count as f64,
            open_prs: s.open_prs.into_iter().map(Into::into).collect(),
            open_issue_count: s.open_issue_count as f64,
            open_issues: s.open_issues.into_iter().map(Into::into).collect(),
            unchanged: s.unchanged,
            warnings: s.warnings,
        }
    }
}
