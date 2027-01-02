from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Any, Literal

__version__: str

ForgeKind = Literal["github", "gitlab", "gitea", "gitly", "gitcafe", "azure-devops", "cursor-origin", "tanstack-source", "bitbucket"]
IssueState = Literal["open", "closed", "all"]
PullRequestState = Literal["open", "closed", "all"]

class GitHarborError(Exception): ...
class AuthError(GitHarborError): ...
class RateLimitError(GitHarborError): ...
class NotFoundError(GitHarborError): ...
class NotSupportedError(GitHarborError): ...
class ValidationError(GitHarborError): ...

class HeadMovedError(GitHarborError):
    """The head of the pull request or branch is not `expected_head_sha`: read it again."""

    expected: str
    actual: str | None

class PartialReviewError(GitHarborError):
    """A review was written only in part, or it is not known which parts were."""

    posted: list[str]
    """Ids of the published line comments."""
    drafts: list[str]
    """Ids of line comments that stay as drafts, which only their author sees."""
    unknown: int
    """Number of line comments that may or may not be there: look before sending them again."""
    total: int
    """Number of line comments in the request."""
    summary: bool | None
    """Whether the text of the review was posted, None when that is not known."""
    verdict: bool | None
    """Whether the approval or the request for changes was recorded, None when not known."""
    draft_review: str | None
    """Id of an unfinished review that stays on the forge."""

class Capabilities:
    workflows: bool
    commit_search: bool
    code_search: bool
    review_comments: bool
    releases: bool
    languages: bool
    diff_to_pr: bool

class CodeSearchResult:
    path: str
    name: str
    sha: str | None
    git_ref: str | None
    line: int | None
    snippet: str | None
    url: str | None
    def to_dict(self) -> dict[str, Any]: ...

class RepoInfo:
    owner: str
    name: str
    full_name: str
    description: str | None
    default_branch: str
    private: bool
    archived: bool
    fork: bool
    stars: int
    forks: int
    open_issues_count: int
    language: str | None
    topics: list[str]
    license: str | None
    html_url: str
    clone_url: str | None
    edit_base_uri: str
    created_at: str | None
    updated_at: str | None
    pushed_at: str | None
    def to_dict(self) -> dict[str, Any]: ...

class User:
    username: str
    name: str | None
    email: str | None
    avatar_url: str | None
    bio: str | None
    location: str | None
    company: str | None
    blog: str | None
    url: str | None
    is_admin: bool | None
    followers: int | None
    following: int | None
    public_repos: int | None
    created_at: str | None
    def to_dict(self) -> dict[str, Any]: ...

class Label:
    name: str
    color: str
    description: str
    url: str | None

class Comment:
    id: str
    body: str
    author: User
    created_at: str
    updated_at: str | None
    reply_to: str | None
    url: str | None

class Branch:
    name: str
    sha: str
    protected: bool
    default: bool
    last_commit_date: str | None
    last_commit_message: str | None
    last_commit_author: User | None

class Tag:
    name: str
    sha: str
    message: str | None
    created_at: str | None
    author: User | None
    url: str | None
    verified: bool

class CommitStats:
    additions: int
    deletions: int
    total: int

class Commit:
    sha: str
    message: str
    author: User | None
    committer: User | None
    created_at: str | None
    parents: list[str]
    url: str | None
    verified: bool
    stats: CommitStats | None
    files_changed: list[str]

class DiffFile:
    path: str
    status: str
    additions: int
    deletions: int
    patch: str | None

class CompareResult:
    base: str
    head: str
    ahead_by: int | None
    behind_by: int | None
    commits: list[Commit]
    files: list[DiffFile]
    total_additions: int
    total_deletions: int

class FileEntry:
    path: str
    name: str
    kind: Literal["file", "dir", "symlink", "submodule"]
    sha: str | None
    size: int | None
    download_url: str | None

class FileContent:
    path: str
    sha: str | None
    size: int
    @property
    def content(self) -> bytes: ...
    def text(self) -> str: ...

class Issue:
    number: int
    title: str
    body: str
    state: Literal["open", "closed"]
    author: User | None
    assignees: list[User]
    labels: list[Label]
    milestone: str | None
    comments_count: int
    created_at: str | None
    updated_at: str | None
    closed_at: str | None
    url: str | None
    visibility: Literal["public", "private"] | None
    def to_dict(self) -> dict[str, Any]: ...

class PullRequest:
    number: int
    title: str
    body: str
    state: Literal["open", "closed", "merged"]
    draft: bool
    source_branch: str
    target_branch: str
    head_sha: str | None
    head_repo: str | None
    from_fork: bool | None
    author: User | None
    assignees: list[User]
    labels: list[Label]
    merged_by: User | None
    mergeable: bool | None
    commits_count: int | None
    review_comments_count: int | None
    additions: int | None
    deletions: int | None
    changed_files: int | None
    created_at: str | None
    updated_at: str | None
    merged_at: str | None
    closed_at: str | None
    url: str | None
    visibility: Literal["public", "private"] | None
    def to_dict(self) -> dict[str, Any]: ...

class Asset:
    name: str
    url: str
    size: int
    download_count: int
    content_type: str | None
    created_at: str | None
    updated_at: str | None

class Release:
    tag_name: str
    name: str
    body: str
    draft: bool
    prerelease: bool
    target_commitish: str | None
    author: User | None
    assets: list[Asset]
    created_at: str | None
    published_at: str | None
    url: str | None

class Workflow:
    id: str
    name: str
    path: str
    state: str
    badge_url: str | None
    created_at: str | None
    updated_at: str | None

class WorkflowRun:
    id: str
    workflow_id: str
    name: str
    status: str
    conclusion: str | None
    branch: str | None
    commit_sha: str | None
    run_number: int | None
    url: str | None
    logs_url: str | None
    created_at: str | None
    updated_at: str | None
    started_at: str | None
    completed_at: str | None

EventKind = Literal[
    "pull_request.opened",
    "pull_request.updated",
    "pull_request.merged",
    "pull_request.closed",
    "workflow_run.completed",
    "issue.commented",
    "pull_request.commented",
    "pull_request.reviewed",
    "release.published",
    "branch.pushed",
]

class Review:
    id: str
    state: Literal["approved", "changes_requested", "commented", "dismissed"]
    body: str
    author: User
    submitted_at: str | None
    commit_sha: str | None
    url: str | None

class Push:
    branch: str | None
    before: str | None
    after: str | None
    forced: bool | None
    author: User | None

class ForgeEvent:
    id: str
    kind: EventKind
    timestamp: str
    pull_request: PullRequest | None
    workflow_run: WorkflowRun | None
    number: int | None
    comment: Comment | None
    review: Review | None
    release: Release | None
    push: Push | None

class EventPage:
    events: list[ForgeEvent]
    cursor: str
    has_more: bool
    truncated: bool
    next_poll_secs: int

class WorkflowStep:
    name: str
    status: str
    conclusion: str | None
    number: int | None
    started_at: str | None
    completed_at: str | None
    def to_dict(self) -> dict[str, Any]: ...

class JobAnnotation:
    path: str | None
    start_line: int | None
    end_line: int | None
    level: str | None
    title: str | None
    message: str
    def to_dict(self) -> dict[str, Any]: ...

class DispatchedRun:
    run_id: str | None
    url: str | None
    def to_dict(self) -> dict[str, Any]: ...

class WorkflowJob:
    id: str
    run_id: str
    name: str
    status: str
    conclusion: str | None
    runner_name: str | None
    url: str | None
    started_at: str | None
    completed_at: str | None
    steps: list[WorkflowStep]
    def to_dict(self) -> dict[str, Any]: ...

class Milestone:
    number: int
    title: str
    description: str
    state: str
    open_issues: int | None
    closed_issues: int | None
    due_on: str | None
    url: str | None
    def to_dict(self) -> dict[str, Any]: ...

class Reaction:
    id: str | None
    content: str
    user: User | None
    created_at: str | None
    def to_dict(self) -> dict[str, Any]: ...

class ReviewLineComment:
    """Comment on a line, or on the lines `start_line` to `line`, as part of a review.

    With the side "old", for removed lines, the numbers count in the old file.
    """

    path: str
    line: int
    body: str
    start_line: int | None
    side: Literal["new", "old"]
    def __init__(
        self,
        path: str,
        line: int,
        body: str,
        *,
        start_line: int | None = None,
        side: Literal["new", "old"] = "new",
    ) -> None: ...
    def to_dict(self) -> dict[str, Any]: ...

class ReviewThread:
    id: str
    path: str | None
    line: int | None
    is_resolved: bool
    is_outdated: bool
    comments: list[Comment]
    def to_dict(self) -> dict[str, Any]: ...

class WorkflowArtifact:
    id: str
    name: str
    size_in_bytes: int | None
    expired: bool
    download_url: str | None
    created_at: str | None
    expires_at: str | None
    def to_dict(self) -> dict[str, Any]: ...

class LanguageStats:
    unit: Literal["bytes", "percent"]
    languages: dict[str, float]

class RateLimit:
    limit: int
    remaining: int
    reset_at: str | None

class StatusCheck:
    context: str
    state: Literal["success", "pending", "failure", "error", "unknown"]
    description: str | None
    target_url: str | None
    created_at: str | None
    updated_at: str | None

class CommitStatus:
    sha: str
    state: Literal["success", "pending", "failure", "error", "unknown"]
    checks: list[StatusCheck]

class WorkspaceChange:
    path: str
    kind: Literal["added", "modified", "deleted", "renamed", "untracked"]
    staged: bool

class WorkspaceStatus:
    root: str
    branch: str | None
    head_sha: str | None
    dirty: bool
    changes: list[WorkspaceChange]
    remote_name: str
    remote_url: str
    forge: ForgeKind
    owner: str
    name: str
    def to_dict(self) -> dict[str, Any]: ...

class Repository:
    @property
    def forge(self) -> ForgeKind: ...
    @property
    def owner(self) -> str: ...
    @property
    def name(self) -> str: ...
    @property
    def capabilities(self) -> Capabilities: ...
    async def get_info(self) -> RepoInfo: ...
    async def get_owner_user(self) -> User: ...
    async def get_languages(self) -> LanguageStats: ...
    async def get_contributors(
        self, *, sort_by: Literal["commits", "name"] = "commits", limit: int | None = None
    ) -> list[User]: ...
    async def get_rate_limit(self) -> RateLimit | None: ...
    async def get_branch(self, name: str) -> Branch: ...
    async def list_branches(self) -> list[Branch]: ...
    async def create_branch(self, name: str, base_commit: str) -> Branch: ...
    async def compare_branches(self, base: str, head: str) -> CompareResult: ...
    async def get_tag(self, name: str) -> Tag: ...
    async def list_tags(self) -> list[Tag]: ...
    async def get_commit(self, sha: str) -> Commit: ...
    async def list_commits(
        self,
        *,
        branch: str | None = None,
        author: str | None = None,
        path: str | None = None,
        limit: int | None = None,
    ) -> list[Commit]: ...
    async def search_commits(
        self,
        query: str,
        *,
        branch: str | None = None,
        path: str | None = None,
        limit: int | None = None,
    ) -> list[Commit]: ...
    async def get_file(self, path: str, *, git_ref: str | None = None) -> FileContent: ...
    async def list_tree(
        self, path: str = "", *, git_ref: str | None = None, recursive: bool = False
    ) -> list[FileEntry]: ...
    async def download(
        self,
        path: str,
        destination: str | Path,
        *,
        git_ref: str | None = None,
        recursive: bool = False,
    ) -> list[str]: ...
    async def get_issue(self, number: int) -> Issue: ...
    async def list_issues(
        self,
        *,
        state: IssueState = "open",
        labels: list[str] | None = None,
        limit: int | None = None,
    ) -> list[Issue]: ...
    async def create_issue(
        self,
        title: str,
        body: str = "",
        *,
        labels: list[str] | None = None,
        assignees: list[str] | None = None,
    ) -> Issue: ...
    async def add_issue_comment(self, number: int, body: str) -> Comment: ...
    async def get_pull_request(self, number: int) -> PullRequest: ...
    async def list_pull_requests(
        self,
        *,
        state: PullRequestState = "open",
        head_branch: str | None = None,
        limit: int | None = None,
    ) -> list[PullRequest]: ...
    async def create_pull_request(
        self,
        title: str,
        body: str,
        head_branch: str,
        base_branch: str,
        *,
        draft: bool = False,
    ) -> PullRequest: ...
    async def commit_files(
        self,
        branch: str,
        expected_head_sha: str,
        message: str,
        *,
        write: Mapping[str, str | bytes] = ...,
        delete: Sequence[str] = (),
    ) -> Commit:
        """Write and delete several files of a branch in one commit.

        For GitHub, GitLab and Gitea / Forgejo. Raises `HeadMovedError` and changes nothing when the
        branch is not at `expected_head_sha` any more.
        """

    async def create_pull_request_from_diff(
        self,
        title: str,
        body: str,
        base_branch: str,
        diff: str,
        *,
        head_branch: str | None = None,
        draft: bool = False,
    ) -> PullRequest: ...
    async def add_pr_comment(self, number: int, body: str) -> Comment: ...
    async def add_pr_review_comment(
        self,
        number: int,
        body: str,
        commit_id: str,
        path: str,
        line: int,
        *,
        start_line: int | None = None,
        side: Literal["new", "old"] = "new",
    ) -> Comment: ...
    async def get_release(self, tag: str) -> Release: ...
    async def get_latest_release(
        self, *, include_drafts: bool = False, include_prereleases: bool = False
    ) -> Release: ...
    async def list_releases(
        self,
        *,
        include_drafts: bool = False,
        include_prereleases: bool = False,
        limit: int | None = None,
    ) -> list[Release]: ...
    async def list_workflows(self) -> list[Workflow]: ...
    async def get_workflow(self, workflow_id: str) -> Workflow: ...
    async def get_workflow_run(self, run_id: str) -> WorkflowRun: ...
    @property
    def event_kinds(self) -> list[EventKind]: ...
    async def poll_events(
        self,
        kinds: Sequence[EventKind] | None = None,
        *,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> EventPage: ...
    async def list_workflow_runs(
        self,
        *,
        workflow_id: str | None = None,
        branch: str | None = None,
        status: str | None = None,
        limit: int | None = None,
    ) -> list[WorkflowRun]: ...
    async def list_workflow_jobs(self, run_id: str) -> list[WorkflowJob]: ...
    async def get_job_logs(self, job_id: str) -> str: ...
    async def list_job_annotations(self, job_id: str) -> list[JobAnnotation]: ...
    async def dispatch_workflow(
        self,
        workflow_id: str,
        git_ref: str = "main",
        *,
        inputs: dict[str, str] | None = None,
    ) -> DispatchedRun: ...
    async def rerun_workflow_run(
        self, run_id: str, *, failed_only: bool = False
    ) -> None: ...
    async def cancel_workflow_run(self, run_id: str) -> None: ...
    async def list_workflow_artifacts(self, run_id: str) -> list[WorkflowArtifact]: ...
    async def download_workflow_artifact(self, artifact_id: str) -> bytes: ...
    async def download_workflow_artifact_to(
        self, artifact_id: str, destination: str | Path
    ) -> int: ...
    async def list_labels(self) -> list[Label]: ...
    async def create_label(
        self, name: str, color: str, *, description: str | None = None
    ) -> Label: ...
    async def delete_label(self, name: str) -> None: ...
    async def list_milestones(self, *, state: IssueState = "open") -> list[Milestone]: ...
    async def create_milestone(
        self,
        title: str,
        *,
        description: str | None = None,
        due_on: str | None = None,
    ) -> Milestone: ...
    async def get_commit_status(self, git_ref: str) -> CommitStatus: ...
    async def update_issue(
        self,
        number: int,
        *,
        title: str | None = None,
        body: str | None = None,
        state: Literal["open", "closed"] | None = None,
        labels: list[str] | None = None,
        assignees: list[str] | None = None,
    ) -> Issue: ...
    async def list_issue_comments(self, number: int) -> list[Comment]: ...
    async def list_issue_reactions(self, number: int) -> list[Reaction]: ...
    async def add_issue_reaction(self, number: int, content: str) -> Reaction: ...
    async def remove_issue_reaction(self, number: int, reaction: str) -> None: ...
    async def list_pr_reactions(self, number: int) -> list[Reaction]: ...
    async def add_pr_reaction(self, number: int, content: str) -> Reaction: ...
    async def remove_pr_reaction(self, number: int, reaction: str) -> None: ...
    async def update_issue_comment(
        self, number: int, comment_id: str, body: str
    ) -> Comment: ...
    async def delete_issue_comment(self, number: int, comment_id: str) -> None: ...
    async def update_pr_comment(
        self, number: int, comment_id: str, body: str
    ) -> Comment: ...
    async def delete_pr_comment(self, number: int, comment_id: str) -> None: ...
    async def list_comment_reactions(
        self, number: int, comment_id: str, *, is_pr: bool = False
    ) -> list[Reaction]: ...
    async def add_comment_reaction(
        self, number: int, comment_id: str, content: str, *, is_pr: bool = False
    ) -> Reaction: ...
    async def remove_comment_reaction(
        self, number: int, comment_id: str, reaction: str, *, is_pr: bool = False
    ) -> None: ...
    async def list_pr_review_threads(self, number: int) -> list[ReviewThread]: ...
    async def reply_pr_review_thread(
        self, number: int, thread_id: str, body: str
    ) -> Comment: ...
    async def resolve_pr_review_thread(
        self, number: int, thread_id: str, *, resolved: bool = True
    ) -> None: ...
    async def update_pull_request(
        self,
        number: int,
        *,
        title: str | None = None,
        body: str | None = None,
        state: Literal["open", "closed"] | None = None,
        base_branch: str | None = None,
    ) -> PullRequest: ...
    async def list_pr_files(self, number: int) -> list[DiffFile]: ...
    async def get_pr_diff(self, number: int) -> str: ...
    async def list_pr_comments(self, number: int) -> list[Comment]: ...
    async def submit_pr_review(
        self,
        number: int,
        event: Literal["approve", "request_changes", "comment"],
        body: str = "",
        *,
        expected_head_sha: str | None = None,
        comments: Sequence[ReviewLineComment] = (),
    ) -> Comment: ...
    async def merge_pull_request(
        self,
        number: int,
        *,
        method: Literal["merge", "squash", "rebase"] = "merge",
        commit_title: str | None = None,
        commit_message: str | None = None,
        delete_branch: bool = False,
        expected_head_sha: str | None = None,
    ) -> None: ...
    async def create_release(
        self,
        tag_name: str,
        *,
        name: str | None = None,
        body: str = "",
        target_commitish: str | None = None,
        draft: bool = False,
        prerelease: bool = False,
    ) -> Release: ...
    async def upload_release_asset(
        self,
        tag_name: str,
        name: str,
        data: bytes,
        *,
        label: str | None = None,
        content_type: str | None = None,
    ) -> Asset: ...
    async def upload_release_asset_file(
        self,
        tag_name: str,
        file_path: str | Path,
        *,
        name: str | None = None,
        label: str | None = None,
        content_type: str | None = None,
    ) -> Asset: ...
    async def search_issues(
        self,
        query: str,
        *,
        state: IssueState | None = None,
        labels: list[str] | None = None,
        limit: int | None = None,
    ) -> list[Issue]: ...
    async def search_code(
        self,
        query: str,
        *,
        git_ref: str | None = None,
        path: str | None = None,
        extension: str | None = None,
        limit: int | None = None,
    ) -> list[CodeSearchResult]: ...
    async def request_json(
        self, method: str, path: str, *, body_json: str | None = None
    ) -> Any: ...
    async def pr_context(
        self,
        number: int,
        *,
        include_diff: bool = True,
        max_diff_bytes: int | None = None,
        unresolved_threads_only: bool = True,
    ) -> PrContext: ...
    async def ci_triage(
        self,
        *,
        run_id: str | None = None,
        branch: str | None = None,
        log_mode: Literal["error", "tail"] = "error",
        max_failed_jobs: int | None = None,
        max_log_bytes_per_job: int | None = None,
        max_log_lines_per_job: int | None = None,
        strip_ansi: bool = True,
    ) -> CiTriage: ...

class PrContext:
    pr: PullRequest
    status: CommitStatus | None
    files: list[DiffFile]
    review_threads: list[ReviewThread]
    diff: str | None
    diff_truncated: bool
    diff_total_bytes: int
    diff_head_sha: str | None
    warnings: list[str]

class FailedJobSummary:
    job: WorkflowJob
    failed_steps: list[str]
    runner_failed: bool
    annotations: list[JobAnnotation]
    failed_tests: list[str]
    skipped_failed_tests: int
    log_excerpt: str | None
    log_truncated: bool
    log_total_bytes: int

class CiTriage:
    run: WorkflowRun | None
    total_jobs: int
    failed_job_count: int
    failed_jobs: list[FailedJobSummary]
    skipped_failed_jobs: int
    warnings: list[str]

class WorkspaceBrief:
    status: WorkspaceStatus
    pr: PullRequest | None
    commit_status: CommitStatus | None
    unresolved_review_threads: list[ReviewThread]
    ci_triage: CiTriage | None
    warnings: list[str]

class PullRequestBrief:
    number: int
    title: str
    draft: bool
    author: str | None
    review_decision: str | None
    ci_state: CommitStatusState
    updated_at: str | None
    url: str | None
    visibility: Literal["public", "private"] | None
    def to_dict(self) -> dict[str, Any]: ...

class IssueBrief:
    number: int
    title: str
    author: str | None
    labels: list[Label]
    updated_at: str | None
    url: str | None
    visibility: Literal["public", "private"] | None
    def to_dict(self) -> dict[str, Any]: ...

class ReleaseBrief:
    tag_name: str
    name: str | None
    prerelease: bool
    commit_sha: str | None
    published_at: str | None
    url: str | None
    def to_dict(self) -> dict[str, Any]: ...

class CommitBrief:
    sha: str
    headline: str
    author: str | None
    committed_at: str | None
    url: str | None
    def to_dict(self) -> dict[str, Any]: ...

class RepoSummary:
    forge: ForgeKind
    info: RepoInfo
    languages: list[str]
    head_commit: CommitBrief | None
    ci_state: CommitStatusState
    workflows: list[WorkflowRun]
    latest_release: ReleaseBrief | None
    unreleased_commits: int | None
    unreleased_capped: bool
    open_pr_count: int
    open_prs: list[PullRequestBrief]
    open_issue_count: int
    open_issues: list[IssueBrief]
    unchanged: bool
    warnings: list[str]

class Owner:
    @property
    def forge(self) -> ForgeKind: ...
    @property
    def name(self) -> str: ...
    def open_repository(self, name: str) -> Repository: ...
    async def get_user(self) -> User: ...
    async def list_repositories(self, *, limit: int | None = None) -> list[RepoInfo]: ...
    async def list_repository_summaries(
        self,
        *,
        limit: int | None = None,
        exclude_forks: bool = True,
        include_archived: bool = True,
        max_prs_per_repo: int = 10,
        max_issues_per_repo: int = 8,
        max_workflows_per_repo: int = 10,
        known_updated_at: dict[str, str] | None = None,
        concurrency: int = 6,
    ) -> list[RepoSummary]: ...
    async def create_repository(
        self, name: str, *, description: str = "", private: bool = False
    ) -> RepoInfo: ...
    async def delete_repository(self, name: str) -> None: ...

def open(
    target: str,
    *,
    token: str | None = None,
    forge: ForgeKind | None = None,
    base_url: str | None = None,
    cli_credentials: bool = True,
    timeout: float | None = None,
    max_retries: int | None = None,
) -> Repository: ...

async def open_auto(
    target: str,
    *,
    token: str | None = None,
    forge: ForgeKind | None = None,
    base_url: str | None = None,
    cli_credentials: bool = True,
    timeout: float | None = None,
    max_retries: int | None = None,
) -> Repository: ...

def open_local(
    path: str = ".",
    *,
    remote: str | None = None,
    token: str | None = None,
    forge: ForgeKind | None = None,
    base_url: str | None = None,
    cli_credentials: bool = True,
    timeout: float | None = None,
    max_retries: int | None = None,
) -> Repository: ...

def open_owner(
    url: str,
    *,
    token: str | None = None,
    forge: ForgeKind | None = None,
    base_url: str | None = None,
    cli_credentials: bool = True,
    timeout: float | None = None,
    max_retries: int | None = None,
) -> Owner: ...

class Workspace:
    @property
    def root(self) -> str: ...
    @property
    def remote_name(self) -> str: ...
    @property
    def remote_url(self) -> str: ...
    @property
    def remote(self) -> Repository: ...
    def current_branch(self) -> str | None: ...
    def head_sha(self) -> str | None: ...
    def local_branches(self) -> list[str]: ...
    def local_tags(self) -> list[str]: ...
    def is_dirty(self) -> bool: ...
    def status(self) -> WorkspaceStatus: ...
    def local_diff(
        self, *, base_ref: str | None = None, include_untracked: bool = False
    ) -> str: ...
    async def current_pr(self) -> PullRequest | None: ...
    async def current_status(self) -> CommitStatus: ...
    async def create_pr_from_current_branch(
        self,
        title: str,
        body: str = "",
        *,
        base_branch: str | None = None,
        draft: bool = False,
    ) -> PullRequest: ...
    async def create_pr_from_local_diff(
        self,
        title: str,
        body: str = "",
        *,
        base_branch: str | None = None,
        head_branch: str | None = None,
        draft: bool = False,
        include_untracked: bool = False,
    ) -> PullRequest: ...
    async def current_pr_context(
        self,
        *,
        include_diff: bool = True,
        max_diff_bytes: int | None = None,
        unresolved_threads_only: bool = True,
    ) -> PrContext | None: ...
    async def ci_triage(
        self,
        *,
        run_id: str | None = None,
        branch: str | None = None,
        log_mode: Literal["error", "tail"] = "error",
        max_failed_jobs: int | None = None,
        max_log_bytes_per_job: int | None = None,
        max_log_lines_per_job: int | None = None,
        strip_ansi: bool = True,
    ) -> CiTriage: ...
    async def brief(
        self,
        *,
        include_ci_triage: bool = True,
        max_failed_jobs: int | None = None,
        max_log_bytes_per_job: int | None = None,
        max_log_lines_per_job: int | None = None,
    ) -> WorkspaceBrief: ...

def open_workspace(
    path: str = ".",
    *,
    remote: str | None = None,
    token: str | None = None,
    forge: ForgeKind | None = None,
    base_url: str | None = None,
    cli_credentials: bool = True,
    timeout: float | None = None,
    max_retries: int | None = None,
) -> Workspace: ...

async def open_workspace_auto(
    path: str = ".",
    *,
    remote: str | None = None,
    token: str | None = None,
    forge: ForgeKind | None = None,
    base_url: str | None = None,
    cli_credentials: bool = True,
    timeout: float | None = None,
    max_retries: int | None = None,
) -> Workspace: ...

def resolve_local_remote(path: str = ".", *, remote: str | None = None) -> str: ...
