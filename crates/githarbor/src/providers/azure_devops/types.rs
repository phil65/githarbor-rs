//! Azure DevOps REST 7.1 payloads (only the fields the provider reads) and pure conversions.
//!
//! Almost everything is optional on purpose: anonymous callers get `null` names and e-mails,
//! list endpoints leave fields out, and unknown enum values must not fail a whole page.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::model::{
    CommitStatusState, IssueState, Label, PullRequestState, StatusCheck, User, WorkflowJob,
    WorkflowStep,
};

/// Branch-policy types that are CI checks. The others wait for people or restrict pushes
/// (reviewers, linked work items, comment resolution, merge strategy).
const BUILD_POLICY_TYPE: &str = "0609b952-1397-4640-95ec-e00a01b2c241";
const STATUS_POLICY_TYPE: &str = "cbdc66da-9728-4af8-aada-9a5a32e4a226";

/// Timestamp, with or without offset (`annotatedtags` has none); anything else is `None`.
fn az_date<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<DateTime<Utc>>, D::Error> {
    let raw: Option<String> = Option::deserialize(deserializer)?;
    Ok(raw.as_deref().and_then(parse_date))
}

pub(super) fn parse_date(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .or_else(|_| raw.parse::<NaiveDateTime>().map(|d| d.and_utc()))
        .ok()
        // Azure DevOps writes "never" as 0001-01-01.
        .filter(|d| d.timestamp() > -62_000_000_000)
}

/// `null` as the type's default.
fn nullable<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// `{ "count": n, "value": [...] }` envelope of every list.
#[derive(Debug, Deserialize)]
pub(super) struct AzList<T> {
    #[serde(default = "Vec::new")]
    pub value: Vec<T>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct AzHref {
    pub href: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(super) struct AzLinks {
    pub avatar: Option<AzHref>,
    pub web: Option<AzHref>,
    pub badge: Option<AzHref>,
}

pub(super) fn href(link: Option<AzHref>) -> Option<String> {
    link.and_then(|l| l.href).filter(|h| !h.is_empty())
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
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

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AzIdentity {
    pub id: Option<String>,
    pub display_name: Option<String>,
    pub unique_name: Option<String>,
    pub image_url: Option<String>,
    #[serde(rename = "_links")]
    pub links: Option<AzLinks>,
}

impl AzIdentity {
    /// The account name (`uniqueName`) is hidden from anonymous callers: use the display name then.
    pub fn into_user(self) -> User {
        let unique = non_empty(self.unique_name);
        let name = non_empty(self.display_name);
        let username = unique
            .clone()
            .or_else(|| name.clone())
            .or(self.id)
            .unwrap_or_default();
        User {
            name,
            email: unique.filter(|u| u.contains('@')),
            avatar_url: href(self.links.and_then(|l| l.avatar)).or(non_empty(self.image_url)),
            ..plain_user(username)
        }
    }
}

/// Author / committer of a Git commit.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(super) struct AzGitUser {
    pub name: Option<String>,
    pub email: Option<String>,
    #[serde(deserialize_with = "az_date")]
    pub date: Option<DateTime<Utc>>,
    #[serde(rename = "imageUrl")]
    pub image_url: Option<String>,
}

impl AzGitUser {
    pub fn into_user(self) -> Option<User> {
        let name = non_empty(self.name);
        let email = non_empty(self.email);
        let username = name.clone().or_else(|| email.clone())?;
        Some(User {
            name,
            email,
            avatar_url: non_empty(self.image_url),
            ..plain_user(username)
        })
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(super) struct AzProject {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub visibility: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AzRepo {
    pub id: String,
    pub name: String,
    pub project: Option<AzProject>,
    pub default_branch: Option<String>,
    pub remote_url: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub is_disabled: bool,
    #[serde(deserialize_with = "nullable")]
    pub is_fork: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzRef {
    pub name: String,
    pub object_id: String,
    /// Commit of an annotated tag (with `peelTags=true`).
    pub peeled_object_id: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub is_locked: bool,
}

impl AzRef {
    pub fn commit(&self) -> &str {
        self.peeled_object_id.as_deref().unwrap_or(&self.object_id)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzRefUpdate {
    #[serde(default, deserialize_with = "nullable")]
    pub success: bool,
    pub update_status: Option<String>,
    pub custom_message: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzAnnotatedTag {
    pub tagged_by: Option<AzGitUser>,
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AzBranchStats {
    pub commit: AzCommit,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzCommit {
    pub commit_id: String,
    pub comment: Option<String>,
    /// Lists cut the message after its first paragraph and set this flag.
    #[serde(default, deserialize_with = "nullable")]
    pub comment_truncated: bool,
    pub author: Option<AzGitUser>,
    pub committer: Option<AzGitUser>,
    #[serde(default, deserialize_with = "nullable")]
    pub parents: Vec<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub changes: Vec<AzChange>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzCommitRef {
    pub commit_id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AzItem {
    pub object_id: Option<String>,
    pub original_object_id: Option<String>,
    pub git_object_type: Option<String>,
    pub path: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub is_folder: bool,
    #[serde(deserialize_with = "nullable", rename = "isSymLink")]
    pub is_sym_link: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzChange {
    #[serde(default, deserialize_with = "nullable")]
    pub item: AzItem,
    /// Old path of a rename.
    pub source_server_item: Option<String>,
    /// Comma-separated flags, e.g. `edit, rename`.
    #[serde(default, deserialize_with = "nullable")]
    pub change_type: String,
    /// Only on iteration changes.
    pub change_tracking_id: Option<u64>,
}

impl AzChange {
    fn has(&self, flag: &str) -> bool {
        self.change_type
            .split(',')
            .any(|f| f.trim().eq_ignore_ascii_case(flag))
    }

    /// The changed file with its status, or `None` for a folder and for the deleted half of a
    /// rename (the `rename` entry names both paths).
    pub fn file(&self) -> Option<ChangedFile> {
        if self.item.is_folder
            || self.item.git_object_type.as_deref() == Some("tree")
            || self.has("sourceRename")
        {
            return None;
        }
        let path = trim_slash(self.item.path.as_deref()?).to_string();
        let old_path = self
            .source_server_item
            .as_deref()
            .map(|p| trim_slash(p).to_string())
            .filter(|_| self.has("rename") || self.has("targetRename"));
        let status = if self.has("delete") {
            "removed"
        } else if old_path.is_some() {
            "renamed"
        } else if self.has("add") || self.has("undelete") {
            "added"
        } else {
            "modified"
        };
        let blob = |id: &Option<String>| id.clone().filter(|id| !id.is_empty());
        Some(ChangedFile {
            path,
            old_path,
            status,
            old_blob: blob(&self.item.original_object_id).filter(|_| status != "added"),
            new_blob: blob(&self.item.object_id).filter(|_| status != "removed"),
            submodule: self.item.git_object_type.as_deref() == Some("commit"),
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct ChangedFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: &'static str,
    pub old_blob: Option<String>,
    pub new_blob: Option<String>,
    pub submodule: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzCommitDiffs {
    #[serde(default, deserialize_with = "nullable")]
    pub all_changes_included: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub changes: Vec<AzChange>,
    pub ahead_count: Option<u64>,
    pub behind_count: Option<u64>,
}

pub(super) fn trim_slash(path: &str) -> &str {
    path.trim_start_matches('/')
}

pub(super) fn short_ref(name: &str) -> &str {
    name.strip_prefix("refs/heads/")
        .or_else(|| name.strip_prefix("refs/tags/"))
        .unwrap_or(name)
}

// --- Pull requests -------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub(super) struct AzForkRef {
    pub repository: Option<AzRepo>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct AzPrLabel {
    pub name: String,
    pub active: Option<bool>,
}

impl AzPrLabel {
    pub fn into_label(self) -> Option<Label> {
        (self.active != Some(false)).then(|| tag_label(self.name))
    }
}

/// Azure DevOps tags have neither a colour nor a description.
pub(super) fn tag_label(name: String) -> Label {
    Label {
        name,
        color: String::new(),
        description: String::new(),
        url: None,
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzPullRequest {
    pub pull_request_id: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub title: String,
    pub description: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub status: String,
    #[serde(default, deserialize_with = "nullable")]
    pub is_draft: bool,
    pub created_by: Option<AzIdentity>,
    pub closed_by: Option<AzIdentity>,
    #[serde(default, deserialize_with = "az_date")]
    pub creation_date: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "az_date")]
    pub closed_date: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "nullable")]
    pub source_ref_name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub target_ref_name: String,
    pub merge_status: Option<String>,
    pub merge_failure_message: Option<String>,
    pub last_merge_source_commit: Option<AzCommitRef>,
    pub last_merge_target_commit: Option<AzCommitRef>,
    /// Absent (not empty) when the endpoint does not report labels.
    pub labels: Option<Vec<AzPrLabel>>,
    /// Present when the source branch lives in a fork.
    pub fork_source: Option<AzForkRef>,
}

impl AzPullRequest {
    pub fn state(&self) -> PullRequestState {
        match self.status.as_str() {
            "completed" => PullRequestState::Merged,
            "abandoned" => PullRequestState::Closed,
            _ => PullRequestState::Open,
        }
    }

    pub fn head_sha(&self) -> Option<&str> {
        self.last_merge_source_commit
            .as_ref()
            .map(|c| c.commit_id.as_str())
    }

    /// A push or a target change queues a new trial merge; until it ran,
    /// `lastMergeSourceCommit` is still the previous head.
    pub fn head_is_stale(&self) -> bool {
        self.state() == PullRequestState::Open
            && (self.last_merge_source_commit.is_none()
                || matches!(
                    self.merge_status.as_deref(),
                    None | Some("queued" | "notSet")
                ))
    }

    /// The merge commit is on the target branch. `completed` alone does not say so: the merge is a
    /// queued job, and `mergeStatus` may still be the one of the trial merge, so the close date
    /// has to be there as well.
    pub fn is_merged(&self) -> bool {
        self.status == "completed"
            && self.merge_status.as_deref() == Some("succeeded")
            && self.closed_date.is_some()
    }

    pub fn merge_failed(&self) -> bool {
        matches!(
            self.merge_status.as_deref(),
            Some("conflicts" | "failure" | "rejectedByPolicy")
        )
    }

    pub fn mergeable(&self) -> Option<bool> {
        if self.state() != PullRequestState::Open {
            return None;
        }
        if self.merge_failed() {
            return Some(false);
        }
        (self.merge_status.as_deref() == Some("succeeded")).then_some(true)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzIteration {
    pub id: u64,
    pub source_ref_commit: Option<AzCommitRef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzIterationChanges {
    #[serde(default, deserialize_with = "nullable")]
    pub change_entries: Vec<AzChange>,
    /// `0` or absent on the last page.
    pub next_skip: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzComment {
    pub id: u64,
    pub parent_comment_id: Option<u64>,
    pub author: Option<AzIdentity>,
    pub content: Option<String>,
    #[serde(default, deserialize_with = "az_date")]
    pub published_date: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "az_date")]
    pub last_content_updated_date: Option<DateTime<Utc>>,
    pub comment_type: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub is_deleted: bool,
}

impl AzComment {
    /// Written by somebody, as opposed to the "X voted 10" / "X pushed" events.
    pub fn is_visible(&self) -> bool {
        !self.is_deleted && self.comment_type.as_deref() != Some("system")
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct AzPosition {
    pub line: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzThreadContext {
    pub file_path: Option<String>,
    pub left_file_start: Option<AzPosition>,
    pub right_file_start: Option<AzPosition>,
}

impl AzThreadContext {
    pub fn line(&self) -> Option<u64> {
        self.right_file_start
            .as_ref()
            .or(self.left_file_start.as_ref())
            .and_then(|p| p.line)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzThread {
    pub id: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub comments: Vec<AzComment>,
    pub status: Option<String>,
    pub thread_context: Option<AzThreadContext>,
    #[serde(default, deserialize_with = "nullable")]
    pub is_deleted: bool,
}

impl AzThread {
    pub fn file_path(&self) -> Option<&str> {
        self.thread_context
            .as_ref()
            .and_then(|c| c.file_path.as_deref())
    }

    /// `active`, `pending` and unknown values stay unresolved.
    pub fn is_resolved(&self) -> bool {
        matches!(
            self.status.as_deref(),
            Some("fixed" | "wontFix" | "closed" | "byDesign")
        )
    }
}

// --- Statuses and policies -----------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub(super) struct AzStatusContext {
    pub name: Option<String>,
    pub genre: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzStatus {
    #[serde(default, deserialize_with = "nullable")]
    pub id: u64,
    pub state: Option<String>,
    pub description: Option<String>,
    pub context: Option<AzStatusContext>,
    pub target_url: Option<String>,
    #[serde(default, deserialize_with = "az_date")]
    pub creation_date: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "az_date")]
    pub updated_date: Option<DateTime<Utc>>,
    /// Only on pull request statuses: the iteration (push) the status was posted for.
    pub iteration_id: Option<u64>,
}

impl AzStatus {
    pub fn context_name(&self) -> String {
        let part = |v: Option<&String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let context = self.context.as_ref();
        let name = part(context.and_then(|c| c.name.as_ref())).unwrap_or_default();
        match part(context.and_then(|c| c.genre.as_ref())) {
            Some(genre) => format!("{genre}/{name}"),
            None => name,
        }
    }

    /// `None` for `notApplicable`. `notSet` and unknown values (also `partiallySucceeded`) are
    /// `Unknown`, so they never turn a commit green.
    pub fn into_check(self, project_url: &str) -> Option<StatusCheck> {
        let state = match self.state.as_deref().unwrap_or_default() {
            "succeeded" => CommitStatusState::Success,
            "pending" => CommitStatusState::Pending,
            "failed" => CommitStatusState::Failure,
            "error" => CommitStatusState::Error,
            "notApplicable" => return None,
            _ => CommitStatusState::Unknown,
        };
        Some(StatusCheck {
            context: self.context_name(),
            state,
            description: non_empty(self.description),
            target_url: self.target_url.map(|url| {
                // Azure Pipelines links its own runs by artifact URI.
                match url.strip_prefix("vstfs:///Build/Build/") {
                    Some(id) => build_url(project_url, id),
                    None => url,
                }
            }),
            created_at: self.creation_date,
            updated_at: self.updated_date,
        })
    }
}

pub(super) fn build_url(project_url: &str, id: &str) -> String {
    format!("{project_url}/_build/results?buildId={id}")
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzPolicyType {
    #[serde(default, deserialize_with = "nullable")]
    pub id: String,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AzPolicyScope {
    pub repository_id: Option<String>,
    pub ref_name: Option<String>,
    pub match_kind: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AzPolicySettings {
    pub display_name: Option<String>,
    pub default_display_name: Option<String>,
    pub status_name: Option<String>,
    pub status_genre: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub manual_queue_only: bool,
    #[serde(deserialize_with = "nullable")]
    pub scope: Vec<AzPolicyScope>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzPolicyConfiguration {
    #[serde(rename = "type")]
    pub kind: Option<AzPolicyType>,
    pub is_enabled: Option<bool>,
    #[serde(default, deserialize_with = "nullable")]
    pub is_blocking: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub is_deleted: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub settings: AzPolicySettings,
}

impl AzPolicyConfiguration {
    fn is_active(&self) -> bool {
        self.is_enabled != Some(false) && !self.is_deleted
    }

    /// Whether this is a required policy for `refs/heads/...` `branch_ref` of `repository_id`.
    pub fn protects(&self, repository_id: &str, branch_ref: &str, is_default: bool) -> bool {
        self.is_active()
            && self.is_blocking
            && self.settings.scope.iter().any(|s| {
                if s.repository_id
                    .as_deref()
                    .is_some_and(|id| !id.eq_ignore_ascii_case(repository_id))
                {
                    return false;
                }
                let kind = s.match_kind.as_deref().unwrap_or("exact");
                if kind.eq_ignore_ascii_case("defaultBranch") {
                    return is_default;
                }
                let Some(name) = s.ref_name.as_deref() else {
                    // A repository-wide policy (path length, file size, ...) protects no branch.
                    return false;
                };
                if kind.eq_ignore_ascii_case("prefix") {
                    let prefix = name.trim_end_matches('/');
                    branch_ref
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                } else {
                    branch_ref == name
                }
            })
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AzPolicyContext {
    pub build_id: Option<u64>,
    pub build_definition_name: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub is_expired: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzPolicyEvaluation {
    pub configuration: AzPolicyConfiguration,
    pub status: Option<String>,
    pub context: Option<AzPolicyContext>,
    #[serde(default, deserialize_with = "az_date")]
    pub started_date: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "az_date")]
    pub completed_date: Option<DateTime<Utc>>,
}

impl AzPolicyEvaluation {
    /// A build-validation or required-status policy as a check; `None` for every other policy,
    /// for policies that do not apply and for optional builds that will not start on their own. A
    /// required one of those is pending and says what it waits for. The cases follow t3code (MIT),
    /// except that a draft's required builds are not left out.
    pub fn into_check(self, project_url: &str, is_draft: bool) -> Option<StatusCheck> {
        let config = self.configuration;
        let kind = config.kind.as_ref()?;
        let is_build = kind.id.eq_ignore_ascii_case(BUILD_POLICY_TYPE);
        if !config.is_active() || !(is_build || kind.id.eq_ignore_ascii_case(STATUS_POLICY_TYPE)) {
            return None;
        }
        let context = self.context.unwrap_or_default();
        let mut description = None;
        let state = match self.status.as_deref().unwrap_or_default() {
            "approved" => CommitStatusState::Success,
            "rejected" => CommitStatusState::Failure,
            "broken" => CommitStatusState::Error,
            "running" => CommitStatusState::Pending,
            "notApplicable" => return None,
            "queued" => {
                // Reported as `queued` too: builds that do not start on their own.
                let waits_for = if context.is_expired {
                    Some("expired: the build has to be queued again")
                } else if config.settings.manual_queue_only {
                    Some("the build has to be queued manually")
                } else if is_draft && is_build && context.build_id.is_none() {
                    Some("held back while the pull request is a draft")
                } else {
                    None
                };
                if waits_for.is_some() && !config.is_blocking {
                    return None;
                }
                description = waits_for.map(str::to_string);
                CommitStatusState::Pending
            }
            _ => CommitStatusState::Unknown,
        };
        let settings = config.settings;
        let status_context =
            non_empty(settings.status_name).map(|name| match non_empty(settings.status_genre) {
                Some(genre) => format!("{genre}/{name}"),
                None => name,
            });
        let name = non_empty(settings.display_name)
            .or(non_empty(settings.default_display_name))
            .or(non_empty(context.build_definition_name))
            .or(status_context)
            .or_else(|| non_empty(kind.display_name.clone()))
            .unwrap_or_else(|| "policy".to_string());
        Some(StatusCheck {
            context: format!("policy/{name}"),
            state,
            description,
            target_url: context
                .build_id
                .map(|id| build_url(project_url, &id.to_string())),
            created_at: self.started_date,
            updated_at: self.completed_date,
        })
    }
}

/// Worst state wins; a commit is green only if every check is.
pub(super) fn aggregate_status(checks: &[StatusCheck]) -> CommitStatusState {
    use CommitStatusState::{Error, Failure, Pending, Success, Unknown};
    let any = |states: &[CommitStatusState]| checks.iter().any(|c| states.contains(&c.state));
    if any(&[Failure, Error]) {
        Failure
    } else if any(&[Pending]) {
        Pending
    } else if checks.is_empty() || any(&[Unknown]) {
        Unknown
    } else {
        Success
    }
}

// --- Pipelines -----------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AzProcess {
    pub yaml_filename: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzDefinition {
    pub id: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub name: String,
    pub process: Option<AzProcess>,
    pub queue_status: Option<String>,
    #[serde(default, deserialize_with = "az_date")]
    pub created_date: Option<DateTime<Utc>>,
    #[serde(rename = "_links")]
    pub links: Option<AzLinks>,
}

impl AzDefinition {
    pub fn badge_url(&self) -> Option<String> {
        href(self.links.clone().and_then(|l| l.badge))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzBuild {
    pub id: u64,
    pub build_number_revision: Option<u64>,
    pub status: Option<String>,
    pub result: Option<String>,
    #[serde(default, deserialize_with = "az_date")]
    pub queue_time: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "az_date")]
    pub start_time: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "az_date")]
    pub finish_time: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "az_date")]
    pub last_changed_date: Option<DateTime<Utc>>,
    pub definition: Option<AzDefinition>,
    pub source_branch: Option<String>,
    pub source_version: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub trigger_info: BTreeMap<String, Value>,
}

/// `(status, conclusion)` in GitHub's vocabulary, which the CI triage and the other providers use.
/// `partially_succeeded` has no counterpart and stays distinct.
pub(super) fn run_state(status: Option<&str>, result: Option<&str>) -> (String, Option<String>) {
    let status = match status.unwrap_or_default() {
        "completed" => "completed",
        "inProgress" | "cancelling" => "in_progress",
        "notStarted" | "postponed" | "pending" => "queued",
        "" | "none" => "unknown",
        other => other,
    };
    let conclusion = result.filter(|r| *r != "none").map(|r| {
        match r {
            "succeeded" | "succeededWithIssues" => "success",
            "partiallySucceeded" => "partially_succeeded",
            "failed" => "failure",
            "canceled" | "abandoned" => "cancelled",
            other => other,
        }
        .to_string()
    });
    (status.to_string(), conclusion)
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct AzLogRef {
    pub id: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzTimelineRecord {
    pub id: String,
    pub parent_id: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub name: String,
    pub ref_name: Option<String>,
    #[serde(default, deserialize_with = "az_date")]
    pub start_time: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "az_date")]
    pub finish_time: Option<DateTime<Utc>>,
    pub state: Option<String>,
    pub result: Option<String>,
    pub worker_name: Option<String>,
    pub order: Option<u64>,
    pub log: Option<AzLogRef>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(super) struct AzTimeline {
    #[serde(deserialize_with = "nullable")]
    pub records: Vec<AzTimelineRecord>,
}

impl AzTimeline {
    fn is(record: &AzTimelineRecord, kind: &str) -> bool {
        record.kind.as_deref() == Some(kind)
    }

    /// Name of the stage a record belongs to; `None` for a pipeline without explicit stages.
    fn stage_of<'a>(&'a self, record: &'a AzTimelineRecord) -> Option<&'a AzTimelineRecord> {
        let mut current = record;
        // The tree is stage > phase > job > task; the bound only guards against a parent cycle.
        for _ in 0..8 {
            let parent = current.parent_id.as_deref()?;
            current = self.records.iter().find(|r| r.id == parent)?;
            if Self::is(current, "Stage") {
                return (current.ref_name.as_deref() != Some("__default")).then_some(current);
            }
        }
        None
    }

    /// Jobs with their steps. A phase (a `job:` in YAML) that has no job record yet, or never gets
    /// one because it was skipped, is listed itself.
    pub fn into_jobs(self, run_id: &str, project_url: &str) -> Vec<WorkflowJob> {
        let mut jobs: Vec<(u64, u64, WorkflowJob)> = Vec::new();
        for record in &self.records {
            let is_phase = Self::is(record, "Phase")
                && !self.records.iter().any(|r| {
                    Self::is(r, "Job") && r.parent_id.as_deref() == Some(record.id.as_str())
                });
            if !Self::is(record, "Job") && !is_phase {
                continue;
            }
            let mut steps: Vec<&AzTimelineRecord> = self
                .records
                .iter()
                .filter(|r| {
                    Self::is(r, "Task") && r.parent_id.as_deref() == Some(record.id.as_str())
                })
                .collect();
            steps.sort_by_key(|r| r.order.unwrap_or(u64::MAX));
            let (status, conclusion) = run_state(record.state.as_deref(), record.result.as_deref());
            let stage = self.stage_of(record);
            let job = WorkflowJob {
                id: format!("{run_id}:{}", record.id),
                run_id: run_id.to_string(),
                name: match stage {
                    Some(s) => format!("{} / {}", s.name, record.name),
                    None => record.name.clone(),
                },
                status,
                conclusion,
                runner_name: non_empty(record.worker_name.clone()),
                url: Some(format!(
                    "{}&view=logs&j={}",
                    build_url(project_url, run_id),
                    record.id
                )),
                started_at: record.start_time,
                completed_at: record.finish_time,
                steps: steps
                    .into_iter()
                    .map(|s| {
                        let (status, conclusion) =
                            run_state(s.state.as_deref(), s.result.as_deref());
                        WorkflowStep {
                            name: s.name.clone(),
                            status,
                            conclusion,
                            number: s.order,
                            started_at: s.start_time,
                            completed_at: s.finish_time,
                        }
                    })
                    .collect(),
            };
            let phase_order = if is_phase {
                record.order
            } else {
                self.records
                    .iter()
                    .find(|r| Some(r.id.as_str()) == record.parent_id.as_deref())
                    .and_then(|p| p.order)
            };
            let stage_order = stage.and_then(|s| s.order);
            jobs.push((stage_order.unwrap_or(0), phase_order.unwrap_or(0), job));
        }
        jobs.sort_by_key(|(stage, phase, _)| (*stage, *phase));
        jobs.into_iter().map(|(_, _, job)| job).collect()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AzArtifactResource {
    pub properties: Option<BTreeMap<String, Value>>,
    pub download_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct AzArtifact {
    pub name: String,
    pub resource: Option<AzArtifactResource>,
}

impl AzArtifact {
    /// `artifactsize` is a string property of both pipeline and container artifacts.
    pub fn size(&self) -> Option<u64> {
        let value = self
            .resource
            .as_ref()?
            .properties
            .as_ref()?
            .get("artifactsize")?;
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
    }
}

// --- Work items ----------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub(super) struct AzWorkItemState {
    pub name: String,
    pub category: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzFieldRef {
    pub reference_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzWorkItemType {
    pub name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub fields: Vec<AzFieldRef>,
    #[serde(default, deserialize_with = "nullable")]
    pub is_disabled: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub states: Vec<AzWorkItemState>,
}

impl AzWorkItemType {
    /// Names of the states whose category is `Completed` or `Removed`. `Resolved` (implemented,
    /// not yet verified) stays open, as on the backlog of the web UI.
    pub fn closed_states(&self) -> Vec<String> {
        self.states
            .iter()
            .filter(|s| matches!(s.category.as_deref(), Some("Completed" | "Removed")))
            .map(|s| s.name.clone())
            .collect()
    }

    pub fn state_of(&self, name: &str) -> IssueState {
        if self
            .closed_states()
            .iter()
            .any(|s| s.eq_ignore_ascii_case(name))
        {
            IssueState::Closed
        } else {
            IssueState::Open
        }
    }

    /// First state to move an item to when closing or reopening it.
    pub fn target_state(&self, state: IssueState) -> Option<&str> {
        let categories: &[&str] = match state {
            IssueState::Closed => &["Completed"],
            IssueState::Open => &["Proposed", "InProgress"],
        };
        categories.iter().find_map(|category| {
            self.states
                .iter()
                .find(|s| s.category.as_deref() == Some(category))
                .map(|s| s.name.as_str())
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzWorkItem {
    pub id: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub fields: BTreeMap<String, Value>,
}

impl AzWorkItem {
    pub fn text(&self, field: &str) -> Option<&str> {
        self.fields
            .get(field)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    }

    pub fn date(&self, field: &str) -> Option<DateTime<Utc>> {
        self.text(field).and_then(parse_date)
    }

    /// Identity fields are objects, or a plain `Name <email>` string.
    pub fn user(&self, field: &str) -> Option<User> {
        match self.fields.get(field)? {
            Value::String(raw) if !raw.trim().is_empty() => {
                let (name, email) = match raw
                    .trim()
                    .strip_suffix('>')
                    .and_then(|r| r.rsplit_once('<'))
                {
                    Some((name, email)) => (name.trim(), Some(email.trim().to_string())),
                    None => (raw.trim(), None),
                };
                Some(User {
                    name: Some(name.to_string()),
                    email: email.clone(),
                    ..plain_user(email.unwrap_or_else(|| name.to_string()))
                })
            }
            value @ Value::Object(_) => serde_json::from_value::<AzIdentity>(value.clone())
                .ok()
                .map(AzIdentity::into_user),
            _ => None,
        }
    }

    pub fn tags(&self) -> Vec<String> {
        split_tags(self.text("System.Tags").unwrap_or_default())
    }

    /// The field holding the item's text: bugs use "Repro Steps" unless their description is set.
    pub fn body_field(&self) -> &'static str {
        let is_bug = self
            .text("System.WorkItemType")
            .is_some_and(|t| t.eq_ignore_ascii_case("bug"));
        if self.text(DESCRIPTION).is_none() && (is_bug || self.text(REPRO_STEPS).is_some()) {
            REPRO_STEPS
        } else {
            DESCRIPTION
        }
    }
}

pub(super) const DESCRIPTION: &str = "System.Description";
pub(super) const REPRO_STEPS: &str = "Microsoft.VSTS.TCM.ReproSteps";

/// Tags are one `; `-separated string.
pub(super) fn split_tags(raw: &str) -> Vec<String> {
    raw.split(';')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzWiqlResult {
    #[serde(default, deserialize_with = "nullable")]
    pub work_items: Vec<AzWorkItemRef>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AzWorkItemRef {
    pub id: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzWorkItemComment {
    /// The service sends `id`; the documentation samples call it `commentId`.
    id: Option<u64>,
    comment_id: Option<u64>,
    pub text: Option<String>,
    pub created_by: Option<AzIdentity>,
    #[serde(default, deserialize_with = "az_date")]
    pub created_date: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "az_date")]
    pub modified_date: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "nullable")]
    pub is_deleted: bool,
}

impl AzWorkItemComment {
    pub fn id(&self) -> Option<u64> {
        self.id.or(self.comment_id)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzWorkItemComments {
    #[serde(default, deserialize_with = "nullable")]
    pub comments: Vec<AzWorkItemComment>,
    pub continuation_token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AzReactionCount {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub count: u64,
}

/// Canonical reaction names and the six work item comment reactions of Azure DevOps.
const REACTIONS: [(&str, &str); 6] = [
    ("+1", "like"),
    ("-1", "dislike"),
    ("heart", "heart"),
    ("hooray", "hooray"),
    ("laugh", "smile"),
    ("confused", "confused"),
];

pub(super) fn reaction_to_azure(content: &str) -> Option<&'static str> {
    REACTIONS.iter().find(|(c, _)| *c == content).map(|r| r.1)
}

pub(super) fn reaction_from_azure(kind: &str) -> String {
    REACTIONS
        .iter()
        .find(|(_, k)| k.eq_ignore_ascii_case(kind))
        .map_or_else(|| kind.to_string(), |r| r.0.to_string())
}

/// Iteration of the project: a node of the iteration tree.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzIterationNode {
    pub id: u64,
    pub name: String,
    pub attributes: Option<AzIterationDates>,
    #[serde(default, deserialize_with = "nullable")]
    pub children: Vec<AzIterationNode>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AzIterationDates {
    #[serde(deserialize_with = "az_date")]
    pub finish_date: Option<DateTime<Utc>>,
}

// --- Other ---------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzConnectionData {
    pub authenticated_user: Option<AzConnectedUser>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzConnectedUser {
    pub id: String,
    pub provider_display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzLanguageMetrics {
    #[serde(default, deserialize_with = "nullable")]
    pub repository_language_analytics: Vec<AzRepoLanguages>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzRepoLanguages {
    #[serde(default, deserialize_with = "nullable")]
    pub id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub language_breakdown: Vec<AzLanguage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzLanguage {
    pub name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub bytes: f64,
    /// Absent for files whose type is not a programming language (the name is then an extension).
    pub language_percentage: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzCodeSearch {
    /// Files matched in total, not on this page.
    pub count: Option<usize>,
    #[serde(default, deserialize_with = "nullable")]
    pub results: Vec<AzCodeResult>,
    pub info_code: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzCodeResult {
    pub file_name: Option<String>,
    pub path: String,
    #[serde(default, deserialize_with = "nullable")]
    pub matches: BTreeMap<String, Value>,
    #[serde(default, deserialize_with = "nullable")]
    pub versions: Vec<AzCodeVersion>,
    /// Blob id of the matched file.
    pub content_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AzCodeVersion {
    pub branch_name: Option<String>,
}
