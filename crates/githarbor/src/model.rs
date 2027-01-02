use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Utc};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};

use crate::error::Error;

/// Supported Git hosting forges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ForgeKind {
    GitHub,
    GitLab,
    Gitea,
    Gitly,
    GitCafe,
    #[serde(rename = "azure-devops")]
    AzureDevOps,
    #[serde(rename = "cursor-origin")]
    CursorOrigin,
    #[serde(rename = "tanstack-source")]
    TanStackSource,
    #[serde(rename = "bitbucket")]
    Bitbucket,
}

impl fmt::Display for ForgeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GitHub => f.write_str("github"),
            Self::GitLab => f.write_str("gitlab"),
            Self::Gitea => f.write_str("gitea"),
            Self::Gitly => f.write_str("gitly"),
            Self::GitCafe => f.write_str("gitcafe"),
            Self::AzureDevOps => f.write_str("azure-devops"),
            Self::CursorOrigin => f.write_str("cursor-origin"),
            Self::TanStackSource => f.write_str("tanstack-source"),
            Self::Bitbucket => f.write_str("bitbucket"),
        }
    }
}

impl FromStr for ForgeKind {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "github" | "gh" => Ok(Self::GitHub),
            "gitlab" | "gl" => Ok(Self::GitLab),
            "gitea" | "forgejo" | "codeberg" => Ok(Self::Gitea),
            "gitly" => Ok(Self::Gitly),
            "gitcafe" | "git.cafe" => Ok(Self::GitCafe),
            "azure-devops" | "azure" | "azuredevops" | "ado" => Ok(Self::AzureDevOps),
            "cursor-origin" | "cursororigin" | "origin" => Ok(Self::CursorOrigin),
            "tanstack-source" | "tanstack" | "tanstacksource" => Ok(Self::TanStackSource),
            "bitbucket" | "bb" => Ok(Self::Bitbucket),
            other => Err(Error::InvalidUrl(format!("unknown forge kind: '{other}'"))),
        }
    }
}

/// Capabilities declared by a forge provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Capabilities {
    pub workflows: bool,
    pub commit_search: bool,
    pub code_search: bool,
    pub review_comments: bool,
    pub releases: bool,
    pub languages: bool,
    pub diff_to_pr: bool,
}

/// Client construction options.
#[derive(Clone)]
pub struct ClientOptions {
    pub token: Option<SecretString>,
    /// See [`ClientOptions::with_token_origin`].
    pub token_origin: Option<String>,
    pub forge: Option<ForgeKind>,
    pub base_url: Option<String>,
    pub timeout: Duration,
    pub max_retries: u32,
    pub user_agent: Option<String>,
    pub etag_cache: bool,
    pub cli_credentials: bool,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            token: None,
            token_origin: None,
            forge: None,
            base_url: None,
            timeout: Duration::from_secs(30),
            max_retries: 3,
            user_agent: None,
            etag_cache: true,
            cli_credentials: true,
        }
    }
}

impl fmt::Debug for ClientOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientOptions")
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .field("token_origin", &self.token_origin)
            .field("forge", &self.forge)
            .field("base_url", &self.base_url)
            .field("timeout", &self.timeout)
            .field("max_retries", &self.max_retries)
            .field("user_agent", &self.user_agent)
            .field("etag_cache", &self.etag_cache)
            .field("cli_credentials", &self.cli_credentials)
            .finish()
    }
}

impl ClientOptions {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(SecretString::from(token.into()));
        self
    }

    #[must_use]
    pub fn with_secret_token(mut self, token: SecretString) -> Self {
        self.token = Some(token);
        self
    }

    /// Bind the explicit token to the scheme, host and port of `url`, an API base URL such as
    /// [`crate::url::api_base_url`] returns.
    ///
    /// The `open*` functions then use the token only for a repository or owner whose API is there.
    /// Anything else is opened as if no token had been passed. For callers that open targets they
    /// did not choose themselves.
    #[must_use]
    pub fn with_token_origin(mut self, url: impl Into<String>) -> Self {
        self.token_origin = Some(url.into());
        self
    }

    /// These options for requests to `api_base_url`: without the token if it is bound to another
    /// origin.
    pub(crate) fn for_api(&self, api_base_url: &str) -> Cow<'_, Self> {
        match self.token_origin {
            Some(ref origin)
                if self.token.is_some() && !crate::http::same_origin(origin, api_base_url) =>
            {
                Cow::Owned(Self {
                    token: None,
                    ..self.clone()
                })
            }
            _ => Cow::Borrowed(self),
        }
    }

    #[must_use]
    pub fn with_forge(mut self, forge: ForgeKind) -> Self {
        self.forge = Some(forge);
        self
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }

    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    #[must_use]
    pub fn with_max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    #[must_use]
    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = Some(user_agent.into());
        self
    }

    #[must_use]
    pub fn with_etag_cache(mut self, enabled: bool) -> Self {
        self.etag_cache = enabled;
        self
    }

    #[must_use]
    pub fn with_cli_credentials(mut self, enabled: bool) -> Self {
        self.cli_credentials = enabled;
        self
    }
}

/// Repository metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RepoInfo {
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
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub pushed_at: Option<DateTime<Utc>>,
}

/// User or organization account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct User {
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
    pub created_at: Option<DateTime<Utc>>,
}

/// Issue / pull request label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Label {
    pub name: String,
    pub color: String,
    pub description: String,
    pub url: Option<String>,
}

/// Comment on an issue or pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Comment {
    pub id: String,
    pub body: String,
    pub author: User,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
    pub reply_to: Option<String>,
    pub url: Option<String>,
}

/// Submitted review of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Review {
    pub id: String,
    /// `approved`, `changes_requested`, `commented` or `dismissed`.
    pub state: String,
    pub body: String,
    pub author: User,
    pub submitted_at: Option<DateTime<Utc>>,
    /// The commit that was reviewed.
    pub commit_sha: Option<String>,
    pub url: Option<String>,
}

/// Change of the tip of a branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Push {
    /// `None` for a push to more than three branches or tags at once on GitLab, which has only one
    /// entry for it, without the names.
    pub branch: Option<String>,
    /// The tip before. `None` when the branch is new.
    pub before: Option<String>,
    pub after: Option<String>,
    /// Whether the branch does not have the old tip any more. `None` when the forge does not say.
    pub forced: Option<bool>,
    /// Who did it.
    pub author: Option<User>,
}

/// Repository branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Branch {
    pub name: String,
    pub sha: String,
    pub protected: bool,
    pub default: bool,
    pub last_commit_date: Option<DateTime<Utc>>,
    pub last_commit_message: Option<String>,
    pub last_commit_author: Option<User>,
}

/// Repository tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Tag {
    pub name: String,
    pub sha: String,
    pub message: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub author: Option<User>,
    pub url: Option<String>,
    pub verified: bool,
}

/// Diff statistics for a single commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CommitStats {
    pub additions: u64,
    pub deletions: u64,
    pub total: u64,
}

/// Git commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Commit {
    pub sha: String,
    pub message: String,
    pub author: Option<User>,
    pub committer: Option<User>,
    pub created_at: Option<DateTime<Utc>>,
    pub parents: Vec<String>,
    pub url: Option<String>,
    pub verified: bool,
    pub stats: Option<CommitStats>,
    /// Only `get_commit` has them on most forges. GitHub gives up to 3,000.
    pub files_changed: Vec<String>,
}

/// Single file entry in a branch comparison diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DiffFile {
    pub path: String,
    pub status: String,
    /// 0, like `deletions`, when GitLab leaves out the diff of a large file in a comparison, or for all
    /// files of a comparison on Forgejo and Gitea before 1.27. `patch` is `None` then.
    pub additions: u64,
    pub deletions: u64,
    /// `None` when the forge has none for the file or leaves it out because of its size.
    pub patch: Option<String>,
}

/// Result of comparing two branches or commits.
///
/// On GitHub, commits are paginated across all pages while the `files` list is capped at 300 by
/// the GitHub REST API (so `files`, `total_additions`, and `total_deletions` only reflect those
/// first 300 files for very large comparisons).
///
/// Forgejo and Gitea before 1.27 do not count the lines of a comparison: `total_additions` and
/// `total_deletions` are the sums of its commits there. Before Forgejo 18, `files` are those of the
/// commits, too, so one can be there that is the same on both sides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CompareResult {
    pub base: String,
    pub head: String,
    pub ahead_by: Option<u64>,
    pub behind_by: Option<u64>,
    pub commits: Vec<Commit>,
    pub files: Vec<DiffFile>,
    pub total_additions: u64,
    pub total_deletions: u64,
}

/// Kind of entry in a repository tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    File,
    Dir,
    Symlink,
    Submodule,
}

/// Entry in a repository file tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FileEntry {
    pub path: String,
    pub name: String,
    pub kind: FileKind,
    pub sha: Option<String>,
    pub size: Option<u64>,
    pub download_url: Option<String>,
}

/// Raw file content fetched from a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FileContent {
    pub path: String,
    pub sha: Option<String>,
    pub size: u64,
    pub bytes: Vec<u8>,
}

impl FileContent {
    /// Interpret the file bytes as UTF-8 text.
    pub fn text(&self) -> Result<&str, std::str::Utf8Error> {
        std::str::from_utf8(&self.bytes)
    }
}

/// Who may read a single issue or pull request, compared with the repository it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    /// Everyone who can read the repository.
    Public,
    /// Only some of them, such as its members. Do not quote it where others can read along.
    Private,
}

impl fmt::Display for Visibility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Public => "public",
            Self::Private => "private",
        })
    }
}

/// State of an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum IssueState {
    Open,
    Closed,
}

/// State filter for listing issues.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum IssueStateFilter {
    #[default]
    Open,
    Closed,
    All,
}

impl FromStr for IssueStateFilter {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "open" | "opened" => Ok(Self::Open),
            "closed" => Ok(Self::Closed),
            "all" => Ok(Self::All),
            other => Err(Error::Validation(format!("invalid issue state: '{other}'"))),
        }
    }
}

/// Repository issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: IssueState,
    pub author: Option<User>,
    pub assignees: Vec<User>,
    pub labels: Vec<Label>,
    pub milestone: Option<String>,
    pub comments_count: u64,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub closed_at: Option<DateTime<Utc>>,
    pub url: Option<String>,
    /// Who may read it, for forges where a single one can be hidden. `None` when the forge has no
    /// such notion or does not say.
    pub visibility: Option<Visibility>,
}

/// State of a pull / merge request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum PullRequestState {
    Open,
    Closed,
    Merged,
}

/// State filter for listing pull / merge requests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum PullRequestStateFilter {
    #[default]
    Open,
    Closed,
    All,
}

impl FromStr for PullRequestStateFilter {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "open" | "opened" => Ok(Self::Open),
            "closed" => Ok(Self::Closed),
            "all" => Ok(Self::All),
            other => Err(Error::Validation(format!("invalid PR state: '{other}'"))),
        }
    }
}

/// Pull request / merge request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: PullRequestState,
    pub draft: bool,
    pub source_branch: String,
    pub target_branch: String,
    /// Commit SHA at the head of the source branch, when the forge reports it.
    ///
    /// Right after a push, the files and the diff may still be of the previous head (GitLab, Gitea,
    /// Forgejo). Only `get_pull_request` then has that one here, as far as the forge tells it: a
    /// list, `create_pull_request` and `update_pull_request` may be ahead of the diff.
    /// `get_pr_diff_head_sha` is always the head of the diff, or `None`.
    pub head_sha: Option<String>,
    /// Full name (`owner/name`) of the repository holding the source branch. `None` when the
    /// forge does not name it or that repository was deleted.
    pub head_repo: Option<String>,
    /// Whether the source branch lives in another repository. `None` when the forge does not say.
    pub from_fork: Option<bool>,
    pub author: Option<User>,
    pub assignees: Vec<User>,
    pub labels: Vec<Label>,
    pub merged_by: Option<User>,
    pub mergeable: Option<bool>,
    pub commits_count: Option<u64>,
    pub review_comments_count: Option<u64>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub changed_files: Option<u64>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub merged_at: Option<DateTime<Utc>>,
    pub closed_at: Option<DateTime<Utc>>,
    pub url: Option<String>,
    /// Who may read it, for forges where a single one can be hidden. `None` when the forge has no
    /// such notion or does not say.
    pub visibility: Option<Visibility>,
}

/// Release asset attachment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub download_count: u64,
    pub content_type: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// Repository release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Release {
    pub tag_name: String,
    pub name: String,
    pub body: String,
    pub draft: bool,
    pub prerelease: bool,
    pub target_commitish: Option<String>,
    pub author: Option<User>,
    pub assets: Vec<Asset>,
    pub created_at: Option<DateTime<Utc>>,
    pub published_at: Option<DateTime<Utc>>,
    pub url: Option<String>,
}

/// CI/CD workflow or pipeline definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub path: String,
    pub state: String,
    pub badge_url: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// Single CI/CD workflow or pipeline run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkflowRun {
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
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
}

impl WorkflowRun {
    /// Whether a raw run status represents a finished run, whatever the outcome.
    pub(crate) fn status_is_finished(status: &str) -> bool {
        matches!(
            status.trim().to_ascii_lowercase().as_str(),
            "completed"
                | "success"
                | "failed"
                | "failure"
                | "canceled"
                | "cancelled"
                | "skipped"
                | "timed_out"
                | "action_required"
                | "neutral"
                | "stale"
                | "startup_failure"
        )
    }

    /// Whether the run has ended, whatever the outcome.
    pub fn is_finished(&self) -> bool {
        Self::status_is_finished(&self.status)
    }
}

/// Unit for language breakdown values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum LanguageUnit {
    Bytes,
    Percent,
}

/// Repository language statistics with explicit measurement unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LanguageStats {
    pub unit: LanguageUnit,
    pub languages: BTreeMap<String, f64>,
}

/// Forge API rate-limit status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RateLimit {
    pub limit: u64,
    pub remaining: u64,
    pub reset_at: Option<DateTime<Utc>>,
}

/// Sort order for repository contributors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ContributorSort {
    #[default]
    Commits,
    Name,
}

/// Options for listing commits.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListCommitsOpts {
    pub branch: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub author: Option<String>,
    pub path: Option<String>,
    pub limit: Option<usize>,
}

/// Options for searching commits.
///
/// Where the forge's own search lacks a filter (GitHub: `path`, and any `branch` but the default one;
/// GitLab: `path`), the messages of the listed commits are searched for every word of the query. That
/// is an error when 5000 commits do not have as many matches as `limit` asks for.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SearchCommitsOpts {
    pub branch: Option<String>,
    pub path: Option<String>,
    pub limit: Option<usize>,
}

/// Options for listing issues.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListIssuesOpts {
    pub state: IssueStateFilter,
    pub labels: Vec<String>,
    pub limit: Option<usize>,
}

/// Request to create an issue.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateIssue {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
}

impl CreateIssue {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            labels: Vec::new(),
            assignees: Vec::new(),
        }
    }
}

/// Options for listing pull / merge requests.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListPullRequestsOpts {
    pub state: PullRequestStateFilter,
    #[serde(default)]
    pub head_branch: Option<String>,
    pub limit: Option<usize>,
}

/// Request to create a pull / merge request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreatePullRequest {
    pub title: String,
    pub body: String,
    pub head_branch: String,
    pub base_branch: String,
    pub draft: bool,
}

/// Side of a diff that a line number counts on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum DiffSide {
    /// The changed file: added and unchanged lines.
    #[default]
    New,
    /// The file before the change: removed lines.
    Old,
}

impl FromStr for DiffSide {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "new" => Ok(Self::New),
            "old" => Ok(Self::Old),
            other => Err(Error::Validation(format!(
                "invalid diff side: '{other}' (expected new or old)"
            ))),
        }
    }
}

/// Comment on a line, or on the lines `start_line..=line`, as part of a review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
// A misspelled `start_line` or `side` must not silently put the comment somewhere else.
#[serde(deny_unknown_fields)]
pub struct ReviewLineComment {
    pub path: String,
    /// Line, or last line of a range.
    pub line: u64,
    /// First line of a range.
    #[serde(default)]
    pub start_line: Option<u64>,
    /// "new" (default), or "old" for removed lines, with line numbers of the old file.
    #[serde(default)]
    pub side: DiffSide,
    pub body: String,
}

impl ReviewLineComment {
    /// Comment on one line of the new side.
    pub fn new(path: impl Into<String>, line: u64, body: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            line,
            body: body.into(),
            ..Default::default()
        }
    }

    /// Comment on the range from `start_line`.
    pub fn from_line(mut self, start_line: u64) -> Self {
        self.start_line = Some(start_line);
        self
    }

    /// Comment on removed lines, with line numbers of the old file.
    pub fn on_old_side(mut self) -> Self {
        self.side = DiffSide::Old;
        self
    }
}

/// Request to add a line-level review comment on a pull / merge request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreatePullRequestReviewComment {
    pub number: u64,
    pub body: String,
    pub commit_id: String,
    pub path: String,
    /// Line, or last line of a range.
    pub line: u64,
    /// First line of a range.
    #[serde(default)]
    pub start_line: Option<u64>,
    /// Which file the lines count in: the new one, or the old one for removed lines.
    #[serde(default)]
    pub side: DiffSide,
}

/// Request to change several files of a branch in one commit.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CommitFiles {
    /// Existing branch the commit goes on.
    pub branch: String,
    /// Commit the changes were made for, the head of the branch: a SHA, or at least 7 characters of
    /// one. When the branch has another head by now, nothing is written
    /// ([`Error::HeadMoved`](crate::Error::HeadMoved)).
    pub expected_head_sha: String,
    pub message: String,
    pub changes: Vec<FileChange>,
}

/// What a commit does to one file. Paths are relative to the root of the repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FileChange {
    /// Create the file, or replace all of its content. On GitHub, Gitea and Forgejo an
    /// executable file stays executable.
    Write { path: String, content: Vec<u8> },
    /// Delete the file, which has to exist.
    Delete { path: String },
}

impl FileChange {
    pub fn path(&self) -> &str {
        match self {
            Self::Write { path, .. } | Self::Delete { path } => path,
        }
    }
}

/// Request to create a pull / merge request directly from a unified diff.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreatePullRequestFromDiff {
    pub title: String,
    pub body: String,
    pub base_branch: String,
    pub diff: String,
    pub head_branch: Option<String>,
    pub draft: bool,
}

/// Options for listing releases.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListReleasesOpts {
    pub include_drafts: bool,
    pub include_prereleases: bool,
    pub limit: Option<usize>,
}

/// Options for fetching the latest release.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GetLatestReleaseOpts {
    pub include_drafts: bool,
    pub include_prereleases: bool,
}

/// Options for listing contributors.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListContributorsOpts {
    pub sort_by: ContributorSort,
    pub limit: Option<usize>,
}

/// Options for downloading repository content to disk.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DownloadOpts {
    pub git_ref: Option<String>,
    pub recursive: bool,
}

/// Options for listing repositories owned by a user/org/group.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListOwnerReposOpts {
    pub limit: Option<usize>,
}

/// Request to create a new repository under an owner.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateRepoRequest {
    pub name: String,
    pub description: String,
    pub private: bool,
}

/// Aggregated commit / CI check status state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum CommitStatusState {
    Success,
    Pending,
    Failure,
    Error,
    Unknown,
}

impl CommitStatusState {
    pub fn parse_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "success" | "passed" => Self::Success,
            "pending" | "running" | "created" | "waiting_for_resource" | "preparing" | "queued" => {
                Self::Pending
            }
            "failure" | "failed" => Self::Failure,
            "error" | "canceled" | "cancelled" => Self::Error,
            _ => Self::Unknown,
        }
    }
}

/// Single commit status check entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StatusCheck {
    pub context: String,
    pub state: CommitStatusState,
    pub description: Option<String>,
    pub target_url: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// Combined CI / commit status for a git ref or SHA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CommitStatus {
    pub sha: String,
    pub state: CommitStatusState,
    pub checks: Vec<StatusCheck>,
}

/// Merge strategy for merging a pull / merge request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum MergeMethod {
    #[default]
    Merge,
    Squash,
    Rebase,
}

impl FromStr for MergeMethod {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "merge" => Ok(Self::Merge),
            "squash" => Ok(Self::Squash),
            "rebase" => Ok(Self::Rebase),
            other => Err(Error::Validation(format!(
                "invalid merge method: '{other}' (expected merge, squash, or rebase)"
            ))),
        }
    }
}

/// Request to merge a pull / merge request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MergePullRequest {
    pub method: MergeMethod,
    pub commit_title: Option<String>,
    pub commit_message: Option<String>,
    pub delete_branch: bool,
    /// Merge only this head commit: the one that was read. A full SHA or a prefix of at least 7
    /// characters; when the head is another commit, nothing is merged
    /// ([`Error::HeadMoved`](crate::Error::HeadMoved)).
    #[serde(default)]
    pub expected_head_sha: Option<String>,
}

/// Review decision for a pull / merge request review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

impl FromStr for ReviewEvent {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "approve" | "approved" => Ok(Self::Approve),
            "request_changes" | "request-changes" => Ok(Self::RequestChanges),
            "comment" => Ok(Self::Comment),
            other => Err(Error::Validation(format!(
                "invalid review event: '{other}' (expected approve, request_changes, or comment)"
            ))),
        }
    }
}

/// Request to submit a review on a pull / merge request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SubmitReview {
    pub event: ReviewEvent,
    pub body: String,
    /// Review only this head commit: the one that was read. A full SHA or a prefix of at least 7
    /// characters; when the head is another commit, nothing is written
    /// ([`Error::HeadMoved`](crate::Error::HeadMoved)).
    #[serde(default)]
    pub expected_head_sha: Option<String>,
    /// Comments on lines of the diff, posted together with the review. They are about
    /// `expected_head_sha`, or else the head at the time of the call. What the forge cannot express
    /// is [`Error::NotSupported`](crate::Error::NotSupported) before anything is written; a forge
    /// that needs several requests can fail in between
    /// ([`Error::PartialReview`](crate::Error::PartialReview)).
    #[serde(default)]
    pub comments: Vec<ReviewLineComment>,
}

impl SubmitReview {
    pub fn new(event: ReviewEvent, body: impl Into<String>) -> Self {
        Self {
            event,
            body: body.into(),
            expected_head_sha: None,
            comments: Vec::new(),
        }
    }

    /// Add comments on lines of the diff, see [`SubmitReview::comments`].
    pub fn with_comments(mut self, comments: impl IntoIterator<Item = ReviewLineComment>) -> Self {
        self.comments.extend(comments);
        self
    }

    /// Review only this head commit, see [`SubmitReview::expected_head_sha`].
    pub fn with_expected_head(mut self, sha: impl Into<String>) -> Self {
        self.expected_head_sha = Some(sha.into());
        self
    }
}

/// Partial update for an existing issue.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UpdateIssue {
    pub title: Option<String>,
    pub body: Option<String>,
    pub state: Option<IssueState>,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<String>>,
}

/// Partial update for an existing pull / merge request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UpdatePullRequest {
    /// On GitLab, Gitea and Forgejo a prefix of the title (`Draft:`, `WIP:`) makes a draft. It is kept
    /// when the new title has none, unless the title stays the same otherwise: then the pull request
    /// is ready.
    pub title: Option<String>,
    pub body: Option<String>,
    pub state: Option<IssueState>,
    pub base_branch: Option<String>,
}

/// Request to create a new repository release.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateRelease {
    pub tag_name: String,
    pub name: Option<String>,
    pub body: String,
    pub target_commitish: Option<String>,
    pub draft: bool,
    pub prerelease: bool,
}

/// Request to upload a binary asset to an existing release.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UploadReleaseAsset {
    pub tag_name: String,
    pub name: String,
    pub label: Option<String>,
    pub content_type: Option<String>,
    pub bytes: Vec<u8>,
}

/// Options for searching issues within a repository.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SearchIssuesOpts {
    pub state: Option<IssueStateFilter>,
    pub labels: Vec<String>,
    pub limit: Option<usize>,
}

/// Options for searching code within a repository.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SearchCodeOpts {
    pub git_ref: Option<String>,
    pub path: Option<String>,
    pub extension: Option<String>,
    pub limit: Option<usize>,
}

/// Single code search match within a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CodeSearchResult {
    pub path: String,
    pub name: String,
    pub sha: Option<String>,
    pub git_ref: Option<String>,
    pub line: Option<u64>,
    pub snippet: Option<String>,
    pub url: Option<String>,
}

/// Kind of local change in a Git working tree or index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
}

/// Single changed path reported by a local Git checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkspaceChange {
    pub path: String,
    pub kind: WorkspaceChangeKind,
    pub staged: bool,
}

/// Snapshot of a local Git workspace paired with its remote forge repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkspaceStatus {
    pub root: String,
    pub branch: Option<String>,
    pub head_sha: Option<String>,
    pub dirty: bool,
    pub changes: Vec<WorkspaceChange>,
    pub remote_name: String,
    /// Without credentials that the configured URL may have.
    pub remote_url: String,
    pub forge: ForgeKind,
    pub owner: String,
    pub name: String,
}

/// Request to open a pull / merge request from the workspace's current local branch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreatePrFromCurrentBranch {
    pub title: String,
    pub body: String,
    pub base_branch: Option<String>,
    pub draft: bool,
}

/// Request to turn uncommitted local workspace changes directly into a remote pull / merge request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreatePrFromLocalDiff {
    pub title: String,
    pub body: String,
    pub base_branch: Option<String>,
    pub head_branch: Option<String>,
    pub draft: bool,
    pub include_untracked: bool,
}

/// Single step inside a CI/CD workflow job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkflowStep {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
}

/// Diagnostic annotation attached to a CI job or check run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct JobAnnotation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub message: String,
}

/// Individual job belonging to a CI/CD workflow or pipeline run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkflowJob {
    pub id: String,
    pub run_id: String,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub runner_name: Option<String>,
    pub url: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub steps: Vec<WorkflowStep>,
}

/// Options for listing CI/CD workflow or pipeline runs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListWorkflowRunsOpts {
    pub workflow_id: Option<String>,
    pub branch: Option<String>,
    pub status: Option<String>,
    pub limit: Option<usize>,
}

/// Request to manually trigger a CI/CD workflow or pipeline run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DispatchWorkflow {
    pub workflow_id: String,
    pub git_ref: String,
    pub inputs: BTreeMap<String, String>,
}

/// Result of manually triggering a CI/CD workflow or pipeline run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DispatchedRun {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Request to create a repository label.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateLabel {
    pub name: String,
    pub color: String,
    pub description: Option<String>,
}

/// Repository milestone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Milestone {
    pub number: u64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub open_issues: Option<u64>,
    pub closed_issues: Option<u64>,
    pub due_on: Option<DateTime<Utc>>,
    pub url: Option<String>,
}

/// Request to create a repository milestone.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateMilestone {
    pub title: String,
    pub description: Option<String>,
    pub due_on: Option<DateTime<Utc>>,
}

/// Emoji reaction on an issue or pull / merge request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Reaction {
    /// Forge-assigned reaction / award ID (may be absent on Gitea / Forgejo).
    pub id: Option<String>,
    /// Canonical reaction shortcode (`+1`, `-1`, `laugh`, `confused`, `heart`, `hooray`, `rocket`,
    /// `eyes`, or a forge-specific emoji name).
    pub content: String,
    pub user: Option<User>,
    pub created_at: Option<DateTime<Utc>>,
}

/// Normalize common emoji aliases (`thumbsup`, `thumbsdown`, `laughing`, `tada`) into the
/// canonical cross-forge reaction vocabulary (`+1`, `-1`, `laugh`, `hooray`, ...).
pub fn normalize_reaction_content(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(':');
    match trimmed {
        "thumbsup" | "thumbs_up" | "+1" => "+1".to_string(),
        "thumbsdown" | "thumbs_down" | "-1" => "-1".to_string(),
        "laughing" | "laugh" | "smile" => "laugh".to_string(),
        "tada" | "hooray" => "hooray".to_string(),
        other => other.to_string(),
    }
}

/// Line-level code review discussion thread on a pull / merge request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReviewThread {
    /// Forge-specific thread or discussion identifier (used for replying and resolving).
    pub id: String,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub comments: Vec<Comment>,
}

/// Downloadable build / CI artifact produced by a workflow or pipeline run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkflowArtifact {
    /// Forge-specific artifact identifier (GitHub artifact ID or GitLab job ID).
    pub id: String,
    pub name: String,
    pub size_in_bytes: Option<u64>,
    pub expired: bool,
    pub download_url: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

/// Options for [`crate::Owner::list_repository_summaries`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListRepoSummariesOpts {
    /// Maximum number of repositories to return (`None` = all).
    pub limit: Option<usize>,
    /// Exclude forked repositories (default: `true`).
    pub exclude_forks: bool,
    /// Include archived repositories (default: `true`).
    pub include_archived: bool,
    /// Maximum number of open pull / merge requests embedded per repository (default: `10`).
    pub max_prs_per_repo: usize,
    /// Maximum number of open issues embedded per repository (default: `8`).
    pub max_issues_per_repo: usize,
    /// Maximum number of latest default-branch workflow / pipeline runs per repository (default: `10`).
    pub max_workflows_per_repo: usize,
    /// Optional map of lowercase `full_name` -> last known `pushed_at` / `updated_at` timestamp.
    /// REST-only forges use this as a dirty-gate: unchanged repositories skip per-repo fan-out
    /// and are returned with `unchanged = true`.
    pub known_updated_at: BTreeMap<String, DateTime<Utc>>,
    /// Maximum concurrent per-repository requests for REST-only forges (default: `6`).
    pub concurrency: usize,
}

impl Default for ListRepoSummariesOpts {
    fn default() -> Self {
        Self {
            limit: None,
            exclude_forks: true,
            include_archived: true,
            max_prs_per_repo: 10,
            max_issues_per_repo: 8,
            max_workflows_per_repo: 10,
            known_updated_at: BTreeMap::new(),
            concurrency: 6,
        }
    }
}

/// Lightweight pull / merge request entry embedded in [`RepoSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PullRequestBrief {
    pub number: u64,
    pub title: String,
    pub draft: bool,
    pub author: Option<String>,
    pub review_decision: Option<String>,
    pub ci_state: CommitStatusState,
    pub updated_at: Option<DateTime<Utc>>,
    pub url: Option<String>,
    /// Who may read it, for forges where a single one can be hidden. `None` when the forge has no
    /// such notion or does not say.
    pub visibility: Option<Visibility>,
}

/// Lightweight issue entry embedded in [`RepoSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct IssueBrief {
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub labels: Vec<Label>,
    pub updated_at: Option<DateTime<Utc>>,
    pub url: Option<String>,
    /// Who may read it, for forges where a single one can be hidden. `None` when the forge has no
    /// such notion or does not say.
    pub visibility: Option<Visibility>,
}

/// Lightweight release entry embedded in [`RepoSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReleaseBrief {
    pub tag_name: String,
    pub name: Option<String>,
    pub prerelease: bool,
    pub commit_sha: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub url: Option<String>,
}

/// Lightweight commit entry embedded in [`RepoSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CommitBrief {
    pub sha: String,
    pub headline: String,
    pub author: Option<String>,
    pub committed_at: Option<DateTime<Utc>>,
    pub url: Option<String>,
}

/// Batched dashboard summary of a repository across any supported forge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RepoSummary {
    pub forge: ForgeKind,
    pub info: RepoInfo,
    pub languages: Vec<String>,
    pub head_commit: Option<CommitBrief>,
    pub ci_state: CommitStatusState,
    pub workflows: Vec<WorkflowRun>,
    pub latest_release: Option<ReleaseBrief>,
    /// Commits on the default branch since `latest_release` (if determinable).
    pub unreleased_commits: Option<u64>,
    /// `true` when `unreleased_commits` is a lower bound (e.g. exceeded a GraphQL history window).
    pub unreleased_capped: bool,
    /// GitHub, GitLab (GraphQL) and Gitea report the total. Elsewhere this is the length of `open_prs`,
    /// with a warning when that reached `max_prs_per_repo`.
    pub open_pr_count: u64,
    pub open_prs: Vec<PullRequestBrief>,
    pub open_issue_count: u64,
    pub open_issues: Vec<IssueBrief>,
    /// `true` when a REST-only forge skipped per-repo enrichment because `known_updated_at` matched.
    pub unchanged: bool,
    /// What could not be read, or only in part. The matching fields are then empty because of the
    /// error, not because the repository has none.
    pub warnings: Vec<String>,
}
