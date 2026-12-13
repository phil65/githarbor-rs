use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::http::deserialize_opt_datetime;
use crate::model::{
    Branch, Comment, Commit, CommitStatusState, DiffFile, FileEntry, FileKind, PullRequest,
    PullRequestState, RepoInfo, StatusCheck, Tag, User, WorkflowJob, WorkflowRun,
};

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|v| !v.trim().is_empty())
}

pub(super) fn is_full_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Paginated collection. Only `values` and `next` are guaranteed by the API. `values` is required
/// here too: listing the path of a JSON file returns its content, which must not read as empty.
#[derive(Deserialize)]
#[serde(bound = "T: Deserialize<'de>")]
pub(super) struct BbPage<T> {
    pub(super) values: Vec<T>,
    pub(super) next: Option<String>,
}

/// Collection reduced to its size (`?fields=size`).
#[derive(Deserialize)]
pub(super) struct BbSize {
    pub(super) size: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct BbLink {
    pub(super) href: Option<String>,
    pub(super) name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct BbLinks {
    #[serde(rename = "self")]
    pub(super) self_link: Option<BbLink>,
    pub(super) html: Option<BbLink>,
    pub(super) avatar: Option<BbLink>,
    pub(super) clone: Option<Vec<BbLink>>,
}

fn html_href(links: &Option<BbLinks>) -> Option<String> {
    links.as_ref()?.html.as_ref()?.href.clone()
}

/// User, workspace ("team"), or app account.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct BbAccount {
    /// Only sent for workspace accounts; people have no public username.
    pub(super) username: Option<String>,
    /// Handle chosen by the user: not unique, may contain spaces, not usable in URLs.
    pub(super) nickname: Option<String>,
    pub(super) display_name: Option<String>,
    pub(super) uuid: Option<String>,
    pub(super) account_id: Option<String>,
    pub(super) links: Option<BbLinks>,
}

pub(super) fn plain_user(username: String) -> User {
    User {
        username,
        name: None,
        email: None,
        avatar_url: None,
        bio: None,
        location: None,
        company: None,
        blog: None,
        url: None,
        is_admin: None,
        followers: None,
        following: None,
        public_repos: None,
        created_at: None,
    }
}

/// Placeholder author for deleted accounts (same as the GitHub and Gitea providers).
pub(super) fn ghost_user() -> User {
    plain_user("ghost".to_string())
}

impl BbAccount {
    pub(super) fn into_model(self) -> User {
        let name = non_empty(self.display_name);
        let username = non_empty(self.nickname)
            .or_else(|| non_empty(self.username))
            .or_else(|| name.clone())
            .or_else(|| non_empty(self.uuid))
            .unwrap_or_else(|| "ghost".to_string());
        User {
            name,
            avatar_url: self
                .links
                .as_ref()
                .and_then(|l| l.avatar.as_ref())
                .and_then(|a| a.href.clone()),
            url: html_href(&self.links),
            ..plain_user(username)
        }
    }

    /// Case-insensitive match against every identifier of the account.
    fn matches(&self, needle: &str) -> bool {
        [
            &self.username,
            &self.nickname,
            &self.display_name,
            &self.uuid,
            &self.account_id,
        ]
        .into_iter()
        .flatten()
        .any(|v| v.to_lowercase().contains(needle))
    }
}

#[derive(Deserialize)]
pub(super) struct BbWorkspace {
    pub(super) slug: Option<String>,
    pub(super) name: Option<String>,
    pub(super) links: Option<BbLinks>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_on: Option<DateTime<Utc>>,
}

impl BbWorkspace {
    pub(super) fn into_user(self, fallback: &str) -> User {
        User {
            name: non_empty(self.name),
            avatar_url: self
                .links
                .as_ref()
                .and_then(|l| l.avatar.as_ref())
                .and_then(|a| a.href.clone()),
            url: html_href(&self.links),
            created_at: self.created_on,
            ..plain_user(non_empty(self.slug).unwrap_or_else(|| fallback.to_string()))
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct BbRefName {
    pub(super) name: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct BbRepo {
    pub(super) full_name: String,
    /// Addresses the repository; the separate `name` is a free-form display name.
    pub(super) slug: Option<String>,
    pub(super) description: Option<String>,
    #[serde(default)]
    pub(super) is_private: bool,
    pub(super) parent: Option<serde_json::Value>,
    pub(super) owner: Option<BbAccount>,
    pub(super) language: Option<String>,
    /// `null` for an empty repository.
    pub(super) mainbranch: Option<BbRefName>,
    pub(super) links: Option<BbLinks>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_on: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_on: Option<DateTime<Utc>>,
}

impl BbRepo {
    pub(super) fn default_branch(&self) -> Option<String> {
        non_empty(self.mainbranch.as_ref().and_then(|b| b.name.clone()))
    }

    pub(super) fn into_model(self, web_base: &str, forks: u64) -> RepoInfo {
        let default_branch = self.default_branch().unwrap_or_default();
        let (owner, slug) = match self.full_name.split_once('/') {
            Some((o, s)) => (o.to_string(), s.to_string()),
            None => (String::new(), self.full_name.clone()),
        };
        let clone_url = self
            .links
            .as_ref()
            .and_then(|l| l.clone.as_ref())
            .and_then(|c| c.iter().find(|l| l.name.as_deref() == Some("https")))
            .and_then(|l| l.href.clone());
        RepoInfo {
            owner,
            name: non_empty(self.slug).unwrap_or(slug),
            html_url: html_href(&self.links)
                .unwrap_or_else(|| format!("{web_base}/{}", self.full_name)),
            edit_base_uri: format!("src/{default_branch}/"),
            full_name: self.full_name,
            description: non_empty(self.description),
            default_branch,
            private: self.is_private,
            archived: false,
            fork: self.parent.is_some(),
            // Bitbucket has neither stars nor (since August 2026) issues.
            stars: 0,
            forks,
            open_issues_count: 0,
            language: non_empty(self.language),
            topics: Vec::new(),
            license: None,
            clone_url,
            created_at: self.created_on,
            updated_at: self.updated_on,
            pushed_at: None,
        }
    }
}

/// Git author line plus the matching Bitbucket account, if any.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct BbAuthor {
    pub(super) raw: Option<String>,
    pub(super) user: Option<BbAccount>,
}

/// Split `Jane Doe <jane@example.com>` into name and email.
fn split_author(raw: &str) -> (Option<String>, Option<String>) {
    let raw = raw.trim();
    match raw.rsplit_once('<') {
        Some((name, rest)) => (
            non_empty(Some(name.trim().to_string())),
            non_empty(Some(rest.trim_end_matches('>').trim().to_string())),
        ),
        None => (non_empty(Some(raw.to_string())), None),
    }
}

impl BbAuthor {
    pub(super) fn into_model(self) -> Option<User> {
        let (name, email) = self.raw.as_deref().map(split_author).unwrap_or_default();
        match self.user {
            Some(account) => Some(User {
                email,
                ..account.into_model()
            }),
            None => {
                let username = name.clone().or_else(|| email.clone())?;
                Some(User {
                    name,
                    email,
                    ..plain_user(username)
                })
            }
        }
    }

    pub(super) fn matches(&self, needle: &str) -> bool {
        self.raw
            .as_deref()
            .is_some_and(|r| r.to_lowercase().contains(needle))
            || self.user.as_ref().is_some_and(|u| u.matches(needle))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct BbCommitRef {
    pub(super) hash: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct BbCommit {
    pub(super) hash: String,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) date: Option<DateTime<Utc>>,
    pub(super) author: Option<BbAuthor>,
    pub(super) committer: Option<BbAuthor>,
    pub(super) message: Option<String>,
    pub(super) parents: Option<Vec<BbCommitRef>>,
    pub(super) links: Option<BbLinks>,
}

impl BbCommit {
    pub(super) fn into_model(self) -> Commit {
        Commit {
            url: html_href(&self.links),
            sha: self.hash,
            message: self.message.unwrap_or_default(),
            author: self.author.and_then(BbAuthor::into_model),
            committer: self.committer.and_then(BbAuthor::into_model),
            created_at: self.date,
            parents: self
                .parents
                .unwrap_or_default()
                .into_iter()
                .filter_map(|p| p.hash)
                .collect(),
            verified: false,
            stats: None,
            files_changed: Vec::new(),
        }
    }
}

/// Branch or tag.
#[derive(Deserialize)]
pub(super) struct BbRef {
    pub(super) name: String,
    /// `null` when the target object is not a commit.
    pub(super) target: Option<BbCommit>,
    pub(super) links: Option<BbLinks>,
    /// Annotated tags only.
    pub(super) message: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) date: Option<DateTime<Utc>>,
    pub(super) tagger: Option<BbAuthor>,
}

impl BbRef {
    pub(super) fn sha(&self) -> String {
        self.target
            .as_ref()
            .map(|t| t.hash.clone())
            .unwrap_or_default()
    }

    pub(super) fn into_branch(self, default_branch: Option<&str>) -> Branch {
        let sha = self.sha();
        let default = default_branch == Some(self.name.as_str());
        let (date, message, author) = match self.target {
            Some(t) => (t.date, t.message, t.author.and_then(BbAuthor::into_model)),
            None => (None, None, None),
        };
        Branch {
            name: self.name,
            sha,
            // Branch restrictions are only readable by repository admins.
            protected: false,
            default,
            last_commit_date: date,
            last_commit_message: message,
            last_commit_author: author,
        }
    }

    pub(super) fn into_tag(self) -> Tag {
        Tag {
            sha: self.sha(),
            url: html_href(&self.links),
            name: self.name,
            message: non_empty(self.message),
            created_at: self.date,
            author: self.tagger.and_then(BbAuthor::into_model),
            verified: false,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct BbTreeEntry {
    /// `commit_file` or `commit_directory`.
    #[serde(rename = "type")]
    pub(super) kind: String,
    pub(super) path: String,
    pub(super) size: Option<u64>,
    pub(super) attributes: Option<Vec<String>>,
    pub(super) commit: Option<BbCommitRef>,
    pub(super) links: Option<BbLinks>,
}

impl BbTreeEntry {
    pub(super) fn is_dir(&self) -> bool {
        self.kind == "commit_directory"
    }

    pub(super) fn has_attribute(&self, name: &str) -> bool {
        self.attributes
            .as_ref()
            .is_some_and(|a| a.iter().any(|v| v == name))
    }

    pub(super) fn into_model(self) -> FileEntry {
        let kind = if self.is_dir() {
            FileKind::Dir
        } else if self.has_attribute("subrepository") {
            FileKind::Submodule
        } else if self.has_attribute("link") {
            FileKind::Symlink
        } else {
            FileKind::File
        };
        FileEntry {
            name: self
                .path
                .rsplit('/')
                .next()
                .unwrap_or(self.path.as_str())
                .to_string(),
            path: self.path,
            kind,
            // The API has no blob ids.
            sha: None,
            size: self.size,
            download_url: (kind != FileKind::Dir)
                .then(|| self.links.and_then(|l| l.self_link).and_then(|l| l.href))
                .flatten(),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct BbDiffFile {
    pub(super) path: Option<String>,
    /// The path as it appears in the raw diff.
    pub(super) escaped_path: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct BbDiffStat {
    pub(super) status: Option<String>,
    pub(super) lines_added: Option<u64>,
    pub(super) lines_removed: Option<u64>,
    pub(super) old: Option<BbDiffFile>,
    pub(super) new: Option<BbDiffFile>,
}

impl BbDiffStat {
    /// Build the model; `patch_for` looks a patch up by path as written in the raw diff.
    pub(super) fn into_model(
        self,
        mut patch_for: impl FnMut(&str) -> Option<String>,
    ) -> Option<DiffFile> {
        let file = self.new.or(self.old)?;
        let path = file.path?;
        let patch = file
            .escaped_path
            .as_deref()
            .and_then(&mut patch_for)
            .or_else(|| patch_for(&path));
        Some(DiffFile {
            path,
            status: non_empty(self.status).unwrap_or_else(|| "modified".to_string()),
            additions: self.lines_added.unwrap_or(0),
            deletions: self.lines_removed.unwrap_or(0),
            patch,
        })
    }
}

#[derive(Deserialize)]
pub(super) struct BbBuildStatus {
    pub(super) key: Option<String>,
    pub(super) name: Option<String>,
    pub(super) state: Option<String>,
    pub(super) description: Option<String>,
    pub(super) url: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_on: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_on: Option<DateTime<Utc>>,
}

impl BbBuildStatus {
    pub(super) fn into_model(self) -> StatusCheck {
        let state = match self.state.as_deref() {
            Some("SUCCESSFUL") => CommitStatusState::Success,
            Some("INPROGRESS") => CommitStatusState::Pending,
            Some("FAILED") => CommitStatusState::Failure,
            Some("STOPPED") => CommitStatusState::Error,
            _ => CommitStatusState::Unknown,
        };
        StatusCheck {
            context: non_empty(self.name)
                .or_else(|| non_empty(self.key))
                .unwrap_or_default(),
            state,
            description: non_empty(self.description),
            target_url: non_empty(self.url),
            created_at: self.created_on,
            updated_at: self.updated_on,
        }
    }
}

/// Overall state: one bad check decides, and only an all-successful list counts as success.
pub(super) fn combined_state(checks: &[StatusCheck]) -> CommitStatusState {
    [
        CommitStatusState::Failure,
        CommitStatusState::Error,
        CommitStatusState::Pending,
        CommitStatusState::Unknown,
    ]
    .into_iter()
    .find(|s| checks.iter().any(|c| c.state == *s))
    .unwrap_or(if checks.is_empty() {
        CommitStatusState::Unknown
    } else {
        CommitStatusState::Success
    })
}

#[derive(Deserialize)]
pub(super) struct BbRepoRef {
    pub(super) full_name: Option<String>,
    pub(super) uuid: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct BbEndpoint {
    pub(super) branch: Option<BbRefName>,
    /// `null` for a deleted source repository. The hash has 12 characters unless `fields` asks for
    /// the other commit fields.
    pub(super) commit: Option<BbCommitRef>,
    /// `null` for a deleted (or inaccessible) fork.
    pub(super) repository: Option<BbRepoRef>,
}

#[derive(Deserialize)]
pub(super) struct BbRendered {
    pub(super) raw: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct BbPullRequest {
    pub(super) id: u64,
    pub(super) title: Option<String>,
    pub(super) description: Option<String>,
    pub(super) summary: Option<BbRendered>,
    pub(super) state: Option<String>,
    pub(super) draft: Option<bool>,
    pub(super) queued: Option<bool>,
    pub(super) author: Option<BbAccount>,
    pub(super) closed_by: Option<BbAccount>,
    pub(super) source: BbEndpoint,
    pub(super) destination: BbEndpoint,
    pub(super) comment_count: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_on: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_on: Option<DateTime<Utc>>,
    /// Only sent when requested with `fields=+closed_on`.
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) closed_on: Option<DateTime<Utc>>,
    pub(super) links: Option<BbLinks>,
}

impl BbPullRequest {
    pub(super) fn state(&self) -> PullRequestState {
        match self.state.as_deref() {
            Some("MERGED") => PullRequestState::Merged,
            // `SUPERSEDED`: replaced by another pull request for the same branch.
            Some("DECLINED" | "SUPERSEDED") => PullRequestState::Closed,
            _ => PullRequestState::Open,
        }
    }

    /// Whether source and destination are known to be the same repository.
    pub(super) fn same_repository(&self) -> bool {
        let (Some(src), Some(dst)) = (&self.source.repository, &self.destination.repository) else {
            return false;
        };
        match (&src.uuid, &dst.uuid) {
            (Some(a), Some(b)) => a == b,
            _ => match (&src.full_name, &dst.full_name) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            },
        }
    }

    pub(super) fn head_hash(&self) -> Option<String> {
        non_empty(self.source.commit.as_ref().and_then(|c| c.hash.clone()))
    }

    pub(super) fn into_model(self) -> PullRequest {
        let state = self.state();
        let from_fork = !self.same_repository();
        let closed_at = self.closed_on.filter(|_| state != PullRequestState::Open);
        let merged = state == PullRequestState::Merged;
        // `head_sha` is compared with full hashes: an abbreviated one would never match.
        let head_sha = self.head_hash().filter(|h| is_full_sha(h));
        let branch = |e: Option<BbRefName>| e.and_then(|b| b.name).unwrap_or_default();
        PullRequest {
            number: self.id,
            title: self.title.unwrap_or_default(),
            body: self
                .description
                .or_else(|| self.summary.and_then(|s| s.raw))
                .unwrap_or_default(),
            state,
            draft: self.draft.unwrap_or(false),
            source_branch: branch(self.source.branch),
            target_branch: branch(self.destination.branch),
            head_sha,
            head_repo: self.source.repository.and_then(|r| r.full_name),
            from_fork: Some(from_fork),
            author: self.author.map(BbAccount::into_model),
            assignees: Vec::new(),
            labels: Vec::new(),
            merged_by: self.closed_by.filter(|_| merged).map(BbAccount::into_model),
            mergeable: None,
            commits_count: None,
            review_comments_count: self.comment_count,
            additions: None,
            deletions: None,
            changed_files: None,
            created_at: self.created_on,
            updated_at: self.updated_on,
            merged_at: closed_at.filter(|_| merged),
            closed_at,
            url: html_href(&self.links),
            visibility: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct BbCommentParent {
    pub(super) id: u64,
}

#[derive(Deserialize)]
pub(super) struct BbInline {
    pub(super) path: Option<String>,
    /// Line in the new version of the file.
    pub(super) to: Option<i64>,
    /// Line in the old version of the file (comments on removed lines).
    pub(super) from: Option<i64>,
    pub(super) outdated: Option<bool>,
}

impl BbInline {
    pub(super) fn line(&self) -> Option<u64> {
        let line = self.to.or(self.from)?;
        u64::try_from(line).ok().filter(|l| *l > 0)
    }
}

#[derive(Deserialize)]
pub(super) struct BbComment {
    pub(super) id: u64,
    pub(super) content: Option<BbRendered>,
    pub(super) user: Option<BbAccount>,
    pub(super) created_on: DateTime<Utc>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_on: Option<DateTime<Utc>>,
    /// Deleted comments stay in the list (with empty content) to keep their replies attached.
    pub(super) deleted: Option<bool>,
    /// Draft of an unfinished review, only visible to its author.
    pub(super) pending: Option<bool>,
    pub(super) parent: Option<BbCommentParent>,
    pub(super) inline: Option<BbInline>,
    pub(super) resolution: Option<serde_json::Value>,
    pub(super) links: Option<BbLinks>,
}

impl BbComment {
    pub(super) fn is_visible(&self) -> bool {
        self.deleted != Some(true) && self.pending != Some(true)
    }

    pub(super) fn is_resolved(&self) -> bool {
        self.resolution.is_some()
    }

    pub(super) fn into_model(self) -> Comment {
        Comment {
            id: self.id.to_string(),
            body: self.content.and_then(|c| c.raw).unwrap_or_default(),
            author: self
                .user
                .map(BbAccount::into_model)
                .unwrap_or_else(ghost_user),
            created_at: self.created_on,
            updated_at: self.updated_on,
            reply_to: self.parent.map(|p| p.id.to_string()),
            url: html_href(&self.links),
        }
    }
}

/// Review vote, returned by `approve` and `request-changes`.
#[derive(Deserialize)]
pub(super) struct BbParticipant {
    pub(super) user: Option<BbAccount>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) participated_on: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
pub(super) struct BbStateName {
    pub(super) name: Option<String>,
}

/// State of a pipeline or of one of its steps.
#[derive(Deserialize)]
pub(super) struct BbPipelineState {
    pub(super) name: Option<String>,
    pub(super) result: Option<BbStateName>,
    pub(super) stage: Option<BbStateName>,
}

/// Map a pipeline / step state onto the `(status, conclusion)` vocabulary of the other forges.
pub(super) fn run_state(state: Option<&BbPipelineState>) -> (String, Option<String>) {
    let name = |s: Option<&BbStateName>| s.and_then(|s| s.name.clone()).unwrap_or_default();
    let Some(state) = state else {
        return ("unknown".to_string(), None);
    };
    let stage = name(state.stage.as_ref());
    let status = match state.name.as_deref() {
        Some("COMPLETED") => "completed",
        Some("PENDING" | "IN_PROGRESS") if matches!(stage.as_str(), "PAUSED" | "HALTED") => {
            "waiting"
        }
        Some("PENDING" | "READY" | "PARSING") => "queued",
        Some("IN_PROGRESS") => "in_progress",
        Some(other) => return (other.to_ascii_lowercase(), None),
        None => "unknown",
    };
    if status != "completed" {
        return (status.to_string(), None);
    }
    let conclusion = match name(state.result.as_ref()).as_str() {
        "SUCCESSFUL" => "success".to_string(),
        "FAILED" | "ERROR" => "failure".to_string(),
        "STOPPED" => "cancelled".to_string(),
        "EXPIRED" => "timed_out".to_string(),
        "NOT_RUN" => "skipped".to_string(),
        "" => "unknown".to_string(),
        other => other.to_ascii_lowercase(),
    };
    (status.to_string(), Some(conclusion))
}

/// Which definition of `bitbucket-pipelines.yml` a pipeline ran.
#[derive(Deserialize)]
pub(super) struct BbSelector {
    #[serde(rename = "type")]
    pub(super) kind: Option<String>,
    pub(super) pattern: Option<String>,
}

impl BbSelector {
    /// `default`, or `<type>:<pattern>` such as `custom:deploy` or `branches:main`.
    pub(super) fn id(&self) -> String {
        let kind = self.kind.as_deref().unwrap_or("default");
        match self.pattern.as_deref().filter(|p| !p.is_empty()) {
            Some(pattern) => format!("{kind}:{pattern}"),
            None => kind.to_string(),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct BbPipelineTarget {
    pub(super) selector: Option<BbSelector>,
    pub(super) commit: Option<BbCommitRef>,
    pub(super) ref_name: Option<String>,
    /// Source branch of a pull request pipeline.
    pub(super) source: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct BbPipeline {
    pub(super) uuid: String,
    pub(super) build_number: Option<u64>,
    pub(super) state: Option<BbPipelineState>,
    pub(super) target: Option<BbPipelineTarget>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_on: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) completed_on: Option<DateTime<Utc>>,
}

pub(super) fn strip_braces(uuid: &str) -> String {
    uuid.trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .to_string()
}

impl BbPipeline {
    pub(super) fn into_model(self, repo_url: &str) -> WorkflowRun {
        let (status, conclusion) = run_state(self.state.as_ref());
        let (selector, commit, branch) = match self.target {
            Some(t) => (t.selector, t.commit, t.ref_name.or(t.source)),
            None => (None, None, None),
        };
        let workflow_id = selector.map_or_else(|| "default".to_string(), |s| s.id());
        WorkflowRun {
            id: strip_braces(&self.uuid),
            name: workflow_id.clone(),
            workflow_id,
            status,
            conclusion,
            branch,
            commit_sha: commit.and_then(|c| c.hash),
            run_number: self.build_number,
            url: self
                .build_number
                .map(|n| format!("{repo_url}/pipelines/results/{n}")),
            logs_url: None,
            created_at: self.created_on,
            updated_at: self.completed_on.or(self.created_on),
            started_at: None,
            completed_at: self.completed_on,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct BbStep {
    pub(super) uuid: String,
    /// Absent for steps without a `name:` in `bitbucket-pipelines.yml`.
    pub(super) name: Option<String>,
    pub(super) state: Option<BbPipelineState>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) started_on: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) completed_on: Option<DateTime<Utc>>,
}

impl BbStep {
    /// `run_id` is the pipeline UUID without braces. The log endpoint needs the pipeline and the
    /// step, so the job id carries both: `<pipeline uuid>:<step uuid>`.
    pub(super) fn into_model(self, run_id: &str, index: usize) -> WorkflowJob {
        let (status, conclusion) = run_state(self.state.as_ref());
        WorkflowJob {
            id: format!("{run_id}:{}", strip_braces(&self.uuid)),
            run_id: run_id.to_string(),
            name: non_empty(self.name).unwrap_or_else(|| format!("Step {}", index + 1)),
            status,
            conclusion,
            runner_name: None,
            url: None,
            started_at: self.started_on,
            completed_at: self.completed_on,
            steps: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct BbMergeTask {
    pub(super) task_status: Option<String>,
    /// Set once a merge queue holds the pull request.
    pub(super) queued_pullrequest: Option<serde_json::Value>,
}

#[derive(Deserialize)]
pub(super) struct BbLineRange {
    pub(super) start: Option<u64>,
}

#[derive(Deserialize)]
pub(super) struct BbCodeChunk {
    pub(super) source_code: Option<String>,
    pub(super) line_range: Option<BbLineRange>,
    pub(super) matched_line_numbers: Option<Vec<u64>>,
}

impl BbCodeChunk {
    /// First matched line, or the first line of the chunk when no whole word matched.
    pub(super) fn line(&self) -> Option<u64> {
        self.matched_line_numbers
            .as_ref()
            .and_then(|l| l.first().copied())
            .or_else(|| self.line_range.as_ref()?.start)
    }
}

#[derive(Deserialize)]
pub(super) struct BbCodeFile {
    pub(super) path: String,
    pub(super) name: Option<String>,
    pub(super) url: Option<String>,
    /// Commit hash the file was indexed at.
    pub(super) version: Option<String>,
    pub(super) branch_or_tag_name: Option<String>,
    pub(super) matched_chunks: Option<Vec<BbCodeChunk>>,
}

#[derive(Deserialize)]
pub(super) struct BbCodePagination {
    pub(super) next_cursor: Option<String>,
    #[serde(default)]
    pub(super) has_more: bool,
}

#[derive(Deserialize)]
pub(super) struct BbCodeSearch {
    pub(super) id: Option<String>,
    pub(super) matched_files: Option<Vec<BbCodeFile>>,
    pub(super) pagination: Option<BbCodePagination>,
}
