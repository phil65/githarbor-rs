use std::collections::HashMap;

use githarbor::{
    Asset, Branch, Capabilities, CiTriage, CodeSearchResult, Comment, Commit, CommitBrief,
    CommitStats, CommitStatus, CommitStatusState, CompareResult, DiffFile, DiffSide, DispatchedRun,
    EventPage, FailedJobSummary, FileContent, FileEntry, FileKind, ForgeEvent, Issue, IssueBrief,
    IssueState, JobAnnotation, Label, LanguageStats, LanguageUnit, Milestone, PrContext,
    PullRequest, PullRequestBrief, PullRequestState, Push, RateLimit, Reaction, Release,
    ReleaseBrief, RepoInfo, RepoSummary, Review, ReviewLineComment, ReviewThread, StatusCheck, Tag,
    User, Workflow, WorkflowArtifact, WorkflowJob, WorkflowRun, WorkflowStep, WorkspaceBrief,
    WorkspaceChange, WorkspaceChangeKind, WorkspaceStatus,
};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList};

fn dt_opt(dt: Option<chrono::DateTime<chrono::Utc>>) -> Option<String> {
    dt.map(|d| d.to_rfc3339())
}

pub(crate) fn json_to_py<'py>(
    py: Python<'py>,
    value: &serde_json::Value,
) -> PyResult<Bound<'py, PyAny>> {
    match value {
        serde_json::Value::Null => Ok(py.None().into_bound(py)),
        serde_json::Value::Bool(b) => Ok(b.into_pyobject(py)?.to_owned().into_any()),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i.into_pyobject(py)?.into_any())
            } else if let Some(u) = n.as_u64() {
                Ok(u.into_pyobject(py)?.into_any())
            } else {
                Ok(n.as_f64().unwrap_or(0.0).into_pyobject(py)?.into_any())
            }
        }
        serde_json::Value::String(s) => Ok(s.into_pyobject(py)?.into_any()),
        serde_json::Value::Array(arr) => {
            let items: PyResult<Vec<_>> = arr.iter().map(|v| json_to_py(py, v)).collect();
            Ok(PyList::new(py, items?)?.into_any())
        }
        serde_json::Value::Object(map) => {
            let dict = PyDict::new(py);
            for (k, v) in map {
                dict.set_item(k, json_to_py(py, v)?)?;
            }
            Ok(dict.into_any())
        }
    }
}

fn serialize_to_py<'py, T: serde::Serialize>(
    py: Python<'py>,
    val: &T,
) -> PyResult<Bound<'py, PyAny>> {
    let json = serde_json::to_value(val)
        .map_err(|e| crate::error::GitHarborError::new_err(e.to_string()))?;
    json_to_py(py, &json)
}

#[pyclass(name = "Capabilities", frozen, get_all)]
#[derive(Clone)]
pub struct PyCapabilities {
    pub workflows: bool,
    pub commit_search: bool,
    pub code_search: bool,
    pub review_comments: bool,
    pub releases: bool,
    pub languages: bool,
    pub diff_to_pr: bool,
}

impl From<Capabilities> for PyCapabilities {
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

#[pyclass(name = "RepoInfo", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyRepoInfo {
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub description: Option<String>,
    pub default_branch: String,
    pub private: bool,
    pub archived: bool,
    pub fork: bool,
    pub stars: u64,
    pub forks: u64,
    pub open_issues_count: u64,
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

#[pymethods]
impl PyRepoInfo {
    fn __repr__(&self) -> String {
        format!(
            "RepoInfo(full_name={:?}, stars={})",
            self.full_name, self.stars
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<RepoInfo> for PyRepoInfo {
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
            stars: r.stars,
            forks: r.forks,
            open_issues_count: r.open_issues_count,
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

#[pyclass(name = "User", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyUser {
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
    pub followers: Option<u64>,
    pub following: Option<u64>,
    pub public_repos: Option<u64>,
    pub created_at: Option<String>,
}

#[pymethods]
impl PyUser {
    fn __repr__(&self) -> String {
        format!("User(username={:?})", self.username)
    }
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<User> for PyUser {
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
            followers: u.followers,
            following: u.following,
            public_repos: u.public_repos,
            created_at: dt_opt(u.created_at),
        }
    }
}

#[pyclass(name = "Label", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyLabel {
    pub name: String,
    pub color: String,
    pub description: String,
    pub url: Option<String>,
}

impl From<Label> for PyLabel {
    fn from(l: Label) -> Self {
        Self {
            name: l.name,
            color: l.color,
            description: l.description,
            url: l.url,
        }
    }
}

#[pyclass(name = "Comment", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyComment {
    pub id: String,
    pub body: String,
    pub author: PyUser,
    pub created_at: String,
    pub updated_at: Option<String>,
    pub reply_to: Option<String>,
    pub url: Option<String>,
}

impl From<Comment> for PyComment {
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

#[pyclass(name = "Branch", frozen, get_all)]
#[derive(Clone)]
pub struct PyBranch {
    pub name: String,
    pub sha: String,
    pub protected: bool,
    pub default: bool,
    pub last_commit_date: Option<String>,
    pub last_commit_message: Option<String>,
    pub last_commit_author: Option<PyUser>,
}

#[pymethods]
impl PyBranch {
    fn __repr__(&self) -> String {
        format!("Branch(name={:?}, sha={:?})", self.name, self.sha)
    }
}

impl From<Branch> for PyBranch {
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

#[pyclass(name = "Tag", frozen, get_all)]
#[derive(Clone)]
pub struct PyTag {
    pub name: String,
    pub sha: String,
    pub message: Option<String>,
    pub created_at: Option<String>,
    pub author: Option<PyUser>,
    pub url: Option<String>,
    pub verified: bool,
}

impl From<Tag> for PyTag {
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

#[pyclass(name = "CommitStats", frozen, get_all)]
#[derive(Clone)]
pub struct PyCommitStats {
    pub additions: u64,
    pub deletions: u64,
    pub total: u64,
}

impl From<CommitStats> for PyCommitStats {
    fn from(s: CommitStats) -> Self {
        Self {
            additions: s.additions,
            deletions: s.deletions,
            total: s.total,
        }
    }
}

#[pyclass(name = "Commit", frozen, get_all)]
#[derive(Clone)]
pub struct PyCommit {
    pub sha: String,
    pub message: String,
    pub author: Option<PyUser>,
    pub committer: Option<PyUser>,
    pub created_at: Option<String>,
    pub parents: Vec<String>,
    pub url: Option<String>,
    pub verified: bool,
    pub stats: Option<PyCommitStats>,
    pub files_changed: Vec<String>,
}

#[pymethods]
impl PyCommit {
    fn __repr__(&self) -> String {
        let short = &self.sha[..self.sha.floor_char_boundary(self.sha.len().min(8))];
        format!("Commit(sha={short:?})")
    }
}

impl From<Commit> for PyCommit {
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

#[pyclass(name = "DiffFile", frozen, get_all)]
#[derive(Clone)]
pub struct PyDiffFile {
    pub path: String,
    pub status: String,
    pub additions: u64,
    pub deletions: u64,
    pub patch: Option<String>,
}

impl From<DiffFile> for PyDiffFile {
    fn from(f: DiffFile) -> Self {
        Self {
            path: f.path,
            status: f.status,
            additions: f.additions,
            deletions: f.deletions,
            patch: f.patch,
        }
    }
}

#[pyclass(name = "CompareResult", frozen, get_all)]
#[derive(Clone)]
pub struct PyCompareResult {
    pub base: String,
    pub head: String,
    pub ahead_by: Option<u64>,
    pub behind_by: Option<u64>,
    pub commits: Vec<PyCommit>,
    pub files: Vec<PyDiffFile>,
    pub total_additions: u64,
    pub total_deletions: u64,
}

impl From<CompareResult> for PyCompareResult {
    fn from(c: CompareResult) -> Self {
        Self {
            base: c.base,
            head: c.head,
            ahead_by: c.ahead_by,
            behind_by: c.behind_by,
            commits: c.commits.into_iter().map(Into::into).collect(),
            files: c.files.into_iter().map(Into::into).collect(),
            total_additions: c.total_additions,
            total_deletions: c.total_deletions,
        }
    }
}

#[pyclass(name = "FileEntry", frozen, get_all)]
#[derive(Clone)]
pub struct PyFileEntry {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub sha: Option<String>,
    pub size: Option<u64>,
    pub download_url: Option<String>,
}

impl From<FileEntry> for PyFileEntry {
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
            size: e.size,
            download_url: e.download_url,
        }
    }
}

#[pyclass(name = "FileContent", frozen)]
#[derive(Clone)]
pub struct PyFileContent {
    #[pyo3(get)]
    pub path: String,
    #[pyo3(get)]
    pub sha: Option<String>,
    #[pyo3(get)]
    pub size: u64,
    bytes: Vec<u8>,
}

#[pymethods]
impl PyFileContent {
    #[getter]
    fn content<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.bytes)
    }

    fn text(&self) -> PyResult<String> {
        String::from_utf8(self.bytes.clone())
            .map_err(|e| crate::error::GitHarborError::new_err(e.to_string()))
    }
}

impl From<FileContent> for PyFileContent {
    fn from(f: FileContent) -> Self {
        Self {
            path: f.path,
            sha: f.sha,
            size: f.size,
            bytes: f.bytes,
        }
    }
}

#[pyclass(name = "Issue", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyIssue {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: String,
    pub author: Option<PyUser>,
    pub assignees: Vec<PyUser>,
    pub labels: Vec<PyLabel>,
    pub milestone: Option<String>,
    pub comments_count: u64,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    pub url: Option<String>,
    pub visibility: Option<String>,
}

#[pymethods]
impl PyIssue {
    fn __repr__(&self) -> String {
        format!("Issue(number={}, title={:?})", self.number, self.title)
    }
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<Issue> for PyIssue {
    fn from(i: Issue) -> Self {
        let state = match i.state {
            IssueState::Open => "open",
            IssueState::Closed => "closed",
        };
        Self {
            number: i.number,
            title: i.title,
            body: i.body,
            state: state.to_string(),
            author: i.author.map(Into::into),
            assignees: i.assignees.into_iter().map(Into::into).collect(),
            labels: i.labels.into_iter().map(Into::into).collect(),
            milestone: i.milestone,
            comments_count: i.comments_count,
            created_at: dt_opt(i.created_at),
            updated_at: dt_opt(i.updated_at),
            closed_at: dt_opt(i.closed_at),
            url: i.url,
            visibility: i.visibility.map(|v| v.to_string()),
        }
    }
}

#[pyclass(name = "PullRequest", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyPullRequest {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: String,
    pub draft: bool,
    pub source_branch: String,
    pub target_branch: String,
    pub head_sha: Option<String>,
    pub head_repo: Option<String>,
    pub from_fork: Option<bool>,
    pub author: Option<PyUser>,
    pub assignees: Vec<PyUser>,
    pub labels: Vec<PyLabel>,
    pub merged_by: Option<PyUser>,
    pub mergeable: Option<bool>,
    pub commits_count: Option<u64>,
    pub review_comments_count: Option<u64>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub changed_files: Option<u64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
    pub url: Option<String>,
    pub visibility: Option<String>,
}

#[pymethods]
impl PyPullRequest {
    fn __repr__(&self) -> String {
        format!(
            "PullRequest(number={}, title={:?})",
            self.number, self.title
        )
    }
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<PullRequest> for PyPullRequest {
    fn from(pr: PullRequest) -> Self {
        let state = match pr.state {
            PullRequestState::Open => "open",
            PullRequestState::Closed => "closed",
            PullRequestState::Merged => "merged",
        };
        Self {
            number: pr.number,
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
            commits_count: pr.commits_count,
            review_comments_count: pr.review_comments_count,
            additions: pr.additions,
            deletions: pr.deletions,
            changed_files: pr.changed_files,
            created_at: dt_opt(pr.created_at),
            updated_at: dt_opt(pr.updated_at),
            merged_at: dt_opt(pr.merged_at),
            closed_at: dt_opt(pr.closed_at),
            url: pr.url,
            visibility: pr.visibility.map(|v| v.to_string()),
        }
    }
}

#[pyclass(name = "Asset", frozen, get_all)]
#[derive(Clone)]
pub struct PyAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub download_count: u64,
    pub content_type: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl From<Asset> for PyAsset {
    fn from(a: Asset) -> Self {
        Self {
            name: a.name,
            url: a.url,
            size: a.size,
            download_count: a.download_count,
            content_type: a.content_type,
            created_at: dt_opt(a.created_at),
            updated_at: dt_opt(a.updated_at),
        }
    }
}

#[pyclass(name = "Release", frozen, get_all)]
#[derive(Clone)]
pub struct PyRelease {
    pub tag_name: String,
    pub name: String,
    pub body: String,
    pub draft: bool,
    pub prerelease: bool,
    pub target_commitish: Option<String>,
    pub author: Option<PyUser>,
    pub assets: Vec<PyAsset>,
    pub created_at: Option<String>,
    pub published_at: Option<String>,
    pub url: Option<String>,
}

impl From<Release> for PyRelease {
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

#[pyclass(name = "Workflow", frozen, get_all)]
#[derive(Clone)]
pub struct PyWorkflow {
    pub id: String,
    pub name: String,
    pub path: String,
    pub state: String,
    pub badge_url: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl From<Workflow> for PyWorkflow {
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

#[pyclass(name = "WorkflowRun", frozen, get_all)]
#[derive(Clone)]
pub struct PyWorkflowRun {
    pub id: String,
    pub workflow_id: String,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub branch: Option<String>,
    pub commit_sha: Option<String>,
    pub run_number: Option<u64>,
    pub url: Option<String>,
    pub logs_url: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

impl From<WorkflowRun> for PyWorkflowRun {
    fn from(w: WorkflowRun) -> Self {
        Self {
            id: w.id,
            workflow_id: w.workflow_id,
            name: w.name,
            status: w.status,
            conclusion: w.conclusion,
            branch: w.branch,
            commit_sha: w.commit_sha,
            run_number: w.run_number,
            url: w.url,
            logs_url: w.logs_url,
            created_at: dt_opt(w.created_at),
            updated_at: dt_opt(w.updated_at),
            started_at: dt_opt(w.started_at),
            completed_at: dt_opt(w.completed_at),
        }
    }
}

#[pyclass(name = "Review", frozen, get_all)]
#[derive(Clone)]
pub struct PyReview {
    pub id: String,
    pub state: String,
    pub body: String,
    pub author: PyUser,
    pub submitted_at: Option<String>,
    pub commit_sha: Option<String>,
    pub url: Option<String>,
}

impl From<Review> for PyReview {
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

#[pyclass(name = "Push", frozen, get_all)]
#[derive(Clone)]
pub struct PyPush {
    pub branch: Option<String>,
    pub before: Option<String>,
    pub after: Option<String>,
    pub forced: Option<bool>,
    pub author: Option<PyUser>,
}

impl From<Push> for PyPush {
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

#[pyclass(name = "ForgeEvent", frozen, get_all)]
#[derive(Clone)]
pub struct PyForgeEvent {
    pub id: String,
    pub kind: String,
    pub timestamp: String,
    pub pull_request: Option<PyPullRequest>,
    pub workflow_run: Option<PyWorkflowRun>,
    pub number: Option<u64>,
    pub comment: Option<PyComment>,
    pub review: Option<PyReview>,
    pub release: Option<PyRelease>,
    pub push: Option<PyPush>,
}

impl From<ForgeEvent> for PyForgeEvent {
    fn from(e: ForgeEvent) -> Self {
        Self {
            id: e.id,
            kind: e.kind.to_string(),
            timestamp: e.timestamp.to_rfc3339(),
            pull_request: e.pull_request.map(Into::into),
            workflow_run: e.workflow_run.map(Into::into),
            number: e.number,
            comment: e.comment.map(Into::into),
            review: e.review.map(Into::into),
            release: e.release.map(Into::into),
            push: e.push.map(Into::into),
        }
    }
}

#[pyclass(name = "EventPage", frozen, get_all)]
#[derive(Clone)]
pub struct PyEventPage {
    pub events: Vec<PyForgeEvent>,
    pub cursor: String,
    pub has_more: bool,
    pub truncated: bool,
    pub next_poll_secs: u64,
}

impl From<EventPage> for PyEventPage {
    fn from(p: EventPage) -> Self {
        Self {
            events: p.events.into_iter().map(Into::into).collect(),
            cursor: p.cursor,
            has_more: p.has_more,
            truncated: p.truncated,
            next_poll_secs: p.next_poll_secs,
        }
    }
}

#[pyclass(name = "LanguageStats", frozen, get_all)]
#[derive(Clone)]
pub struct PyLanguageStats {
    pub unit: String,
    pub languages: HashMap<String, f64>,
}

impl From<LanguageStats> for PyLanguageStats {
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

#[pyclass(name = "RateLimit", frozen, get_all)]
#[derive(Clone)]
pub struct PyRateLimit {
    pub limit: u64,
    pub remaining: u64,
    pub reset_at: Option<String>,
}

impl From<RateLimit> for PyRateLimit {
    fn from(r: RateLimit) -> Self {
        Self {
            limit: r.limit,
            remaining: r.remaining,
            reset_at: dt_opt(r.reset_at),
        }
    }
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

#[pyclass(name = "StatusCheck", frozen, get_all)]
#[derive(Clone)]
pub struct PyStatusCheck {
    pub context: String,
    pub state: String,
    pub description: Option<String>,
    pub target_url: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl From<StatusCheck> for PyStatusCheck {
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

#[pyclass(name = "CommitStatus", frozen, get_all)]
#[derive(Clone)]
pub struct PyCommitStatus {
    pub sha: String,
    pub state: String,
    pub checks: Vec<PyStatusCheck>,
}

impl From<CommitStatus> for PyCommitStatus {
    fn from(s: CommitStatus) -> Self {
        Self {
            sha: s.sha,
            state: status_state_str(s.state),
            checks: s.checks.into_iter().map(Into::into).collect(),
        }
    }
}

#[pyclass(name = "WorkspaceChange", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyWorkspaceChange {
    pub path: String,
    pub kind: String,
    pub staged: bool,
}

impl From<WorkspaceChange> for PyWorkspaceChange {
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

#[pyclass(name = "WorkspaceStatus", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyWorkspaceStatus {
    pub root: String,
    pub branch: Option<String>,
    pub head_sha: Option<String>,
    pub dirty: bool,
    pub changes: Vec<PyWorkspaceChange>,
    pub remote_name: String,
    pub remote_url: String,
    pub forge: String,
    pub owner: String,
    pub name: String,
}

#[pymethods]
impl PyWorkspaceStatus {
    fn __repr__(&self) -> String {
        format!(
            "WorkspaceStatus(branch={:?}, dirty={}, changes={})",
            self.branch,
            self.dirty,
            self.changes.len()
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<WorkspaceStatus> for PyWorkspaceStatus {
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

#[pyclass(name = "CodeSearchResult", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyCodeSearchResult {
    pub path: String,
    pub name: String,
    pub sha: Option<String>,
    pub git_ref: Option<String>,
    pub line: Option<u64>,
    pub snippet: Option<String>,
    pub url: Option<String>,
}

#[pymethods]
impl PyCodeSearchResult {
    fn __repr__(&self) -> String {
        format!(
            "CodeSearchResult(path={:?}, line={:?})",
            self.path, self.line
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<CodeSearchResult> for PyCodeSearchResult {
    fn from(r: CodeSearchResult) -> Self {
        Self {
            path: r.path,
            name: r.name,
            sha: r.sha,
            git_ref: r.git_ref,
            line: r.line,
            snippet: r.snippet,
            url: r.url,
        }
    }
}

#[pyclass(name = "WorkflowStep", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyWorkflowStep {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub number: Option<u64>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

#[pymethods]
impl PyWorkflowStep {
    fn __repr__(&self) -> String {
        format!(
            "WorkflowStep(name={:?}, status={:?}, conclusion={:?})",
            self.name, self.status, self.conclusion
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<WorkflowStep> for PyWorkflowStep {
    fn from(s: WorkflowStep) -> Self {
        Self {
            name: s.name,
            status: s.status,
            conclusion: s.conclusion,
            number: s.number,
            started_at: dt_opt(s.started_at),
            completed_at: dt_opt(s.completed_at),
        }
    }
}

#[pyclass(name = "JobAnnotation", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyJobAnnotation {
    pub path: Option<String>,
    pub start_line: Option<u64>,
    pub end_line: Option<u64>,
    pub level: Option<String>,
    pub title: Option<String>,
    pub message: String,
}

#[pymethods]
impl PyJobAnnotation {
    fn __repr__(&self) -> String {
        format!(
            "JobAnnotation(level={:?}, path={:?}, message={:?})",
            self.level, self.path, self.message
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<JobAnnotation> for PyJobAnnotation {
    fn from(a: JobAnnotation) -> Self {
        Self {
            path: a.path,
            start_line: a.start_line,
            end_line: a.end_line,
            level: a.level,
            title: a.title,
            message: a.message,
        }
    }
}

#[pyclass(name = "DispatchedRun", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyDispatchedRun {
    pub run_id: Option<String>,
    pub url: Option<String>,
}

#[pymethods]
impl PyDispatchedRun {
    fn __repr__(&self) -> String {
        format!(
            "DispatchedRun(run_id={:?}, url={:?})",
            self.run_id, self.url
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<DispatchedRun> for PyDispatchedRun {
    fn from(d: DispatchedRun) -> Self {
        Self {
            run_id: d.run_id,
            url: d.url,
        }
    }
}

#[pyclass(name = "WorkflowJob", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyWorkflowJob {
    pub id: String,
    pub run_id: String,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub runner_name: Option<String>,
    pub url: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub steps: Vec<PyWorkflowStep>,
}

#[pymethods]
impl PyWorkflowJob {
    fn __repr__(&self) -> String {
        format!(
            "WorkflowJob(id={:?}, name={:?}, status={:?})",
            self.id, self.name, self.status
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<WorkflowJob> for PyWorkflowJob {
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

#[pyclass(name = "Milestone", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyMilestone {
    pub number: u64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub open_issues: Option<u64>,
    pub closed_issues: Option<u64>,
    pub due_on: Option<String>,
    pub url: Option<String>,
}

#[pymethods]
impl PyMilestone {
    fn __repr__(&self) -> String {
        format!(
            "Milestone(number={}, title={:?}, state={:?})",
            self.number, self.title, self.state
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<Milestone> for PyMilestone {
    fn from(m: Milestone) -> Self {
        Self {
            number: m.number,
            title: m.title,
            description: m.description,
            state: m.state,
            open_issues: m.open_issues,
            closed_issues: m.closed_issues,
            due_on: dt_opt(m.due_on),
            url: m.url,
        }
    }
}

#[pyclass(name = "Reaction", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyReaction {
    pub id: Option<String>,
    pub content: String,
    pub user: Option<PyUser>,
    pub created_at: Option<String>,
}

#[pymethods]
impl PyReaction {
    fn __repr__(&self) -> String {
        format!("Reaction(content={:?}, id={:?})", self.content, self.id)
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<Reaction> for PyReaction {
    fn from(r: Reaction) -> Self {
        Self {
            id: r.id,
            content: r.content,
            user: r.user.map(Into::into),
            created_at: dt_opt(r.created_at),
        }
    }
}

#[pyclass(name = "ReviewThread", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyReviewThread {
    pub id: String,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub comments: Vec<PyComment>,
}

#[pymethods]
impl PyReviewThread {
    fn __repr__(&self) -> String {
        format!(
            "ReviewThread(id={:?}, path={:?}, resolved={})",
            self.id, self.path, self.is_resolved
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<ReviewThread> for PyReviewThread {
    fn from(t: ReviewThread) -> Self {
        Self {
            id: t.id,
            path: t.path,
            line: t.line,
            is_resolved: t.is_resolved,
            is_outdated: t.is_outdated,
            comments: t.comments.into_iter().map(Into::into).collect(),
        }
    }
}

/// Comment on a line, or on the lines `start_line` to `line`, as part of a review.
#[pyclass(name = "ReviewLineComment", frozen, get_all, from_py_object)]
#[derive(Clone, serde::Serialize)]
pub struct PyReviewLineComment {
    pub path: String,
    pub line: u64,
    pub body: String,
    pub start_line: Option<u64>,
    pub side: String,
}

#[pymethods]
impl PyReviewLineComment {
    #[new]
    #[pyo3(signature = (path, line, body, *, start_line = None, side = "new"))]
    fn new(
        path: String,
        line: u64,
        body: String,
        start_line: Option<u64>,
        side: &str,
    ) -> PyResult<Self> {
        side.parse::<DiffSide>().map_err(crate::error::err_to_py)?;
        Ok(Self {
            path,
            line,
            body,
            start_line,
            side: side.trim().to_ascii_lowercase(),
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "ReviewLineComment(path={:?}, line={}, side={:?})",
            self.path, self.line, self.side
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl PyReviewLineComment {
    pub fn into_core(self) -> githarbor::Result<ReviewLineComment> {
        Ok(ReviewLineComment {
            side: self.side.parse()?,
            path: self.path,
            line: self.line,
            start_line: self.start_line,
            body: self.body,
        })
    }
}

#[pyclass(name = "WorkflowArtifact", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyWorkflowArtifact {
    pub id: String,
    pub name: String,
    pub size_in_bytes: Option<u64>,
    pub expired: bool,
    pub download_url: Option<String>,
    pub created_at: Option<String>,
    pub expires_at: Option<String>,
}

#[pymethods]
impl PyWorkflowArtifact {
    fn __repr__(&self) -> String {
        format!(
            "WorkflowArtifact(id={:?}, name={:?}, expired={})",
            self.id, self.name, self.expired
        )
    }

    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<WorkflowArtifact> for PyWorkflowArtifact {
    fn from(a: WorkflowArtifact) -> Self {
        Self {
            id: a.id,
            name: a.name,
            size_in_bytes: a.size_in_bytes,
            expired: a.expired,
            download_url: a.download_url,
            created_at: dt_opt(a.created_at),
            expires_at: dt_opt(a.expires_at),
        }
    }
}

#[pyclass(name = "PrContext", get_all)]
#[derive(Clone)]
pub struct PyPrContext {
    pub pr: PyPullRequest,
    pub status: Option<PyCommitStatus>,
    pub files: Vec<PyDiffFile>,
    pub review_threads: Vec<PyReviewThread>,
    pub diff: Option<String>,
    pub diff_truncated: bool,
    pub diff_total_bytes: usize,
    pub diff_head_sha: Option<String>,
    pub warnings: Vec<String>,
}

impl From<PrContext> for PyPrContext {
    fn from(c: PrContext) -> Self {
        Self {
            pr: c.pr.into(),
            status: c.status.map(Into::into),
            files: c.files.into_iter().map(Into::into).collect(),
            review_threads: c.review_threads.into_iter().map(Into::into).collect(),
            diff: c.diff,
            diff_truncated: c.diff_truncated,
            diff_total_bytes: c.diff_total_bytes,
            diff_head_sha: c.diff_head_sha,
            warnings: c.warnings,
        }
    }
}

#[pyclass(name = "FailedJobSummary", get_all)]
#[derive(Clone)]
pub struct PyFailedJobSummary {
    pub job: PyWorkflowJob,
    pub failed_steps: Vec<String>,
    pub runner_failed: bool,
    pub annotations: Vec<PyJobAnnotation>,
    pub failed_tests: Vec<String>,
    pub skipped_failed_tests: usize,
    pub log_excerpt: Option<String>,
    pub log_truncated: bool,
    pub log_total_bytes: usize,
}

impl From<FailedJobSummary> for PyFailedJobSummary {
    fn from(f: FailedJobSummary) -> Self {
        Self {
            job: f.job.into(),
            failed_steps: f.failed_steps,
            runner_failed: f.runner_failed,
            annotations: f.annotations.into_iter().map(Into::into).collect(),
            failed_tests: f.failed_tests,
            skipped_failed_tests: f.skipped_failed_tests,
            log_excerpt: f.log_excerpt,
            log_truncated: f.log_truncated,
            log_total_bytes: f.log_total_bytes,
        }
    }
}

#[pyclass(name = "CiTriage", get_all)]
#[derive(Clone)]
pub struct PyCiTriage {
    pub run: Option<PyWorkflowRun>,
    pub total_jobs: usize,
    pub failed_job_count: usize,
    pub failed_jobs: Vec<PyFailedJobSummary>,
    pub skipped_failed_jobs: usize,
    pub warnings: Vec<String>,
}

impl From<CiTriage> for PyCiTriage {
    fn from(t: CiTriage) -> Self {
        Self {
            run: t.run.map(Into::into),
            total_jobs: t.total_jobs,
            failed_job_count: t.failed_job_count,
            failed_jobs: t.failed_jobs.into_iter().map(Into::into).collect(),
            skipped_failed_jobs: t.skipped_failed_jobs,
            warnings: t.warnings,
        }
    }
}

#[pyclass(name = "WorkspaceBrief", get_all)]
#[derive(Clone)]
pub struct PyWorkspaceBrief {
    pub status: PyWorkspaceStatus,
    pub pr: Option<PyPullRequest>,
    pub commit_status: Option<PyCommitStatus>,
    pub unresolved_review_threads: Vec<PyReviewThread>,
    pub ci_triage: Option<PyCiTriage>,
    pub warnings: Vec<String>,
}

impl From<WorkspaceBrief> for PyWorkspaceBrief {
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

#[pyclass(name = "PullRequestBrief", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyPullRequestBrief {
    pub number: u64,
    pub title: String,
    pub draft: bool,
    pub author: Option<String>,
    pub review_decision: Option<String>,
    pub ci_state: String,
    pub updated_at: Option<String>,
    pub url: Option<String>,
    pub visibility: Option<String>,
}

#[pymethods]
impl PyPullRequestBrief {
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<PullRequestBrief> for PyPullRequestBrief {
    fn from(p: PullRequestBrief) -> Self {
        Self {
            number: p.number,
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

#[pyclass(name = "IssueBrief", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyIssueBrief {
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub labels: Vec<PyLabel>,
    pub updated_at: Option<String>,
    pub url: Option<String>,
    pub visibility: Option<String>,
}

#[pymethods]
impl PyIssueBrief {
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<IssueBrief> for PyIssueBrief {
    fn from(i: IssueBrief) -> Self {
        Self {
            number: i.number,
            title: i.title,
            author: i.author,
            labels: i.labels.into_iter().map(Into::into).collect(),
            updated_at: dt_opt(i.updated_at),
            url: i.url,
            visibility: i.visibility.map(|v| v.to_string()),
        }
    }
}

#[pyclass(name = "ReleaseBrief", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyReleaseBrief {
    pub tag_name: String,
    pub name: Option<String>,
    pub prerelease: bool,
    pub commit_sha: Option<String>,
    pub published_at: Option<String>,
    pub url: Option<String>,
}

#[pymethods]
impl PyReleaseBrief {
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<ReleaseBrief> for PyReleaseBrief {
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

#[pyclass(name = "CommitBrief", frozen, get_all)]
#[derive(Clone, serde::Serialize)]
pub struct PyCommitBrief {
    pub sha: String,
    pub headline: String,
    pub author: Option<String>,
    pub committed_at: Option<String>,
    pub url: Option<String>,
}

#[pymethods]
impl PyCommitBrief {
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        serialize_to_py(py, self)
    }
}

impl From<CommitBrief> for PyCommitBrief {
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

#[pyclass(name = "RepoSummary", frozen, get_all)]
#[derive(Clone)]
pub struct PyRepoSummary {
    pub forge: String,
    pub info: PyRepoInfo,
    pub languages: Vec<String>,
    pub head_commit: Option<PyCommitBrief>,
    pub ci_state: String,
    pub workflows: Vec<PyWorkflowRun>,
    pub latest_release: Option<PyReleaseBrief>,
    pub unreleased_commits: Option<u64>,
    pub unreleased_capped: bool,
    pub open_pr_count: u64,
    pub open_prs: Vec<PyPullRequestBrief>,
    pub open_issue_count: u64,
    pub open_issues: Vec<PyIssueBrief>,
    pub unchanged: bool,
    pub warnings: Vec<String>,
}

impl From<RepoSummary> for PyRepoSummary {
    fn from(s: RepoSummary) -> Self {
        Self {
            forge: s.forge.to_string(),
            info: s.info.into(),
            languages: s.languages,
            head_commit: s.head_commit.map(Into::into),
            ci_state: status_state_str(s.ci_state),
            workflows: s.workflows.into_iter().map(Into::into).collect(),
            latest_release: s.latest_release.map(Into::into),
            unreleased_commits: s.unreleased_commits,
            unreleased_capped: s.unreleased_capped,
            open_pr_count: s.open_pr_count,
            open_prs: s.open_prs.into_iter().map(Into::into).collect(),
            open_issue_count: s.open_issue_count,
            open_issues: s.open_issues.into_iter().map(Into::into).collect(),
            unchanged: s.unchanged,
            warnings: s.warnings,
        }
    }
}

pub fn register_models(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyCapabilities>()?;
    m.add_class::<PyCodeSearchResult>()?;
    m.add_class::<PyPrContext>()?;
    m.add_class::<PyFailedJobSummary>()?;
    m.add_class::<PyCiTriage>()?;
    m.add_class::<PyWorkspaceBrief>()?;
    m.add_class::<PyPullRequestBrief>()?;
    m.add_class::<PyIssueBrief>()?;
    m.add_class::<PyReleaseBrief>()?;
    m.add_class::<PyCommitBrief>()?;
    m.add_class::<PyRepoSummary>()?;
    m.add_class::<PyRepoInfo>()?;
    m.add_class::<PyUser>()?;
    m.add_class::<PyLabel>()?;
    m.add_class::<PyMilestone>()?;
    m.add_class::<PyReaction>()?;
    m.add_class::<PyReviewThread>()?;
    m.add_class::<PyReviewLineComment>()?;
    m.add_class::<PyWorkflowArtifact>()?;
    m.add_class::<PyComment>()?;
    m.add_class::<PyBranch>()?;
    m.add_class::<PyTag>()?;
    m.add_class::<PyCommitStats>()?;
    m.add_class::<PyCommit>()?;
    m.add_class::<PyDiffFile>()?;
    m.add_class::<PyCompareResult>()?;
    m.add_class::<PyFileEntry>()?;
    m.add_class::<PyFileContent>()?;
    m.add_class::<PyIssue>()?;
    m.add_class::<PyPullRequest>()?;
    m.add_class::<PyAsset>()?;
    m.add_class::<PyRelease>()?;
    m.add_class::<PyWorkflow>()?;
    m.add_class::<PyWorkflowRun>()?;
    m.add_class::<PyReview>()?;
    m.add_class::<PyPush>()?;
    m.add_class::<PyForgeEvent>()?;
    m.add_class::<PyEventPage>()?;
    m.add_class::<PyWorkflowJob>()?;
    m.add_class::<PyWorkflowStep>()?;
    m.add_class::<PyJobAnnotation>()?;
    m.add_class::<PyDispatchedRun>()?;
    m.add_class::<PyLanguageStats>()?;
    m.add_class::<PyRateLimit>()?;
    m.add_class::<PyStatusCheck>()?;
    m.add_class::<PyCommitStatus>()?;
    m.add_class::<PyWorkspaceChange>()?;
    m.add_class::<PyWorkspaceStatus>()?;
    Ok(())
}
