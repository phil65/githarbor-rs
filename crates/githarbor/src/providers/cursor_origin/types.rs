use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

use crate::http::deserialize_opt_datetime;
use crate::model::{
    Branch, Comment, Commit, CommitStats, CommitStatusState, DiffFile, FileEntry, FileKind, Label,
    PullRequest, PullRequestState, RateLimit, Reaction, RepoInfo, StatusCheck, User,
    normalize_reaction_content,
};

pub(super) fn user_stub(username: impl Into<String>) -> User {
    User {
        username: username.into(),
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

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|v| !v.trim().is_empty())
}

/// Strip `refs/heads/`: Origin's `head.ref` / `base.ref` may be short or fully qualified.
pub(super) fn short_branch(name: &str) -> &str {
    name.strip_prefix("refs/heads/").unwrap_or(name)
}

/// Protobuf JSON encodes 64-bit integers as strings and 32-bit ones as numbers; accept both.
fn opt_u64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Number(i64),
        Text(String),
    }
    Ok(match Option::<Raw>::deserialize(deserializer)? {
        Some(Raw::Number(n)) => u64::try_from(n).ok(),
        Some(Raw::Text(s)) if s.is_empty() => None,
        Some(Raw::Text(s)) => Some(s.parse().map_err(serde::de::Error::custom)?),
        None => None,
    })
}

fn req_u64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    opt_u64(deserializer)?.ok_or_else(|| serde::de::Error::custom("expected an unsigned integer"))
}

// --- Pages ------------------------------------------------------------------

/// One page of a list endpoint: a resource-specific array plus `nextPageToken`.
pub(super) trait OriginPage: DeserializeOwned {
    type Item;

    fn into_parts(self) -> (Vec<Self::Item>, Option<String>);
}

macro_rules! origin_page {
    ($($name:ident { $field:literal: $item:ty })*) => {$(
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub(super) struct $name {
            #[serde(default, rename = $field)]
            items: Option<Vec<$item>>,
            #[serde(default)]
            next_page_token: Option<String>,
        }

        impl OriginPage for $name {
            type Item = $item;

            fn into_parts(self) -> (Vec<$item>, Option<String>) {
                (
                    self.items.unwrap_or_default(),
                    self.next_page_token.filter(|t| !t.is_empty()),
                )
            }
        }
    )*};
}

origin_page! {
    RepositoriesPage { "repositories": OriginRepo }
    NamespacesPage { "namespaces": OriginNamespace }
    BranchesPage { "branches": OriginBranch }
    CommitsPage { "commits": OriginCommit }
    FilesPage { "files": OriginFile }
    LabelsPage { "labels": OriginLabel }
    PullsPage { "pullRequests": OriginPull }
    CommentsPage { "comments": OriginComment }
    CheckRunsPage { "checkRuns": OriginCheckRun }
}

// --- Accounts ---------------------------------------------------------------

#[derive(Deserialize, Clone, Debug)]
pub(super) struct OriginOwner {
    pub(super) slug: String,
}

#[derive(Deserialize)]
pub(super) struct OriginNamespace {
    pub(super) namespace: OriginOwner,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct OriginUserActor {
    #[serde(default)]
    id: Option<String>,
    /// Empty unless the caller holds `repository:members:read`.
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    handle: Option<String>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct OriginBotActor {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
}

/// Exactly one variant is set; the whole actor is absent for a deleted account.
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginActor {
    #[serde(default)]
    user: Option<OriginUserActor>,
    #[serde(default)]
    app: Option<OriginBotActor>,
    #[serde(default)]
    service_account: Option<OriginBotActor>,
}

impl OriginActor {
    pub(super) fn into_model(self) -> Option<User> {
        if let Some(user) = self.user {
            let handle = non_empty(user.handle);
            let email = non_empty(user.email);
            let name = non_empty(user.display_name);
            let username = handle
                .clone()
                .or_else(|| email.clone())
                .or_else(|| name.clone())
                .or_else(|| non_empty(user.id))?;
            return Some(User {
                name,
                email,
                url: handle.map(|h| format!("https://cursor.com/@{h}")),
                ..user_stub(username)
            });
        }
        let bot = self.app.or(self.service_account)?;
        let name = non_empty(bot.display_name);
        let username = name.clone().or_else(|| non_empty(bot.id))?;
        Some(User {
            name,
            ..user_stub(username)
        })
    }
}

fn actor_or_ghost(actor: Option<OriginActor>) -> User {
    actor
        .and_then(OriginActor::into_model)
        .unwrap_or_else(|| user_stub("ghost"))
}

// --- Repositories -----------------------------------------------------------

#[derive(Deserialize, Debug)]
pub(super) struct OriginMirror {
    #[serde(default)]
    pub(super) status: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginRepo {
    pub(super) name: String,
    #[serde(default)]
    pub(super) owner: Option<OriginOwner>,
    #[serde(default)]
    pub(super) default_branch: Option<String>,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    clone_url: Option<String>,
    #[serde(default)]
    web_url: Option<String>,
    #[serde(default)]
    pub(super) mirror: Option<OriginMirror>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    updated_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pushed_at: Option<DateTime<Utc>>,
}

impl OriginRepo {
    /// Whether GitHub owns this repository. The CLI documents `outbound` as Origin-owned; the API
    /// only documents `inbound`.
    pub(super) fn is_github_owned(&self) -> bool {
        self.mirror
            .as_ref()
            .is_some_and(|m| m.status.as_deref() != Some("outbound"))
    }

    pub(super) fn into_model(self, web_base_url: &str, fallback_owner: &str) -> RepoInfo {
        let owner = self
            .owner
            .map(|o| o.slug)
            .unwrap_or_else(|| fallback_owner.to_string());
        let full_name = format!("{owner}/{}", self.name);
        let default_branch = non_empty(self.default_branch).unwrap_or_else(|| "main".to_string());
        RepoInfo {
            html_url: non_empty(self.web_url)
                .unwrap_or_else(|| format!("{web_base_url}/{full_name}")),
            edit_base_uri: format!("blob/{default_branch}/"),
            owner,
            name: self.name,
            full_name,
            description: None,
            default_branch,
            // Origin knows `internal` (the owner's team) and `private`; nothing is public.
            private: self.visibility.as_deref() != Some("public"),
            archived: false,
            fork: false,
            stars: 0,
            forks: 0,
            open_issues_count: 0,
            language: None,
            topics: Vec::new(),
            license: None,
            clone_url: non_empty(self.clone_url),
            created_at: self.created_at,
            updated_at: self.updated_at,
            pushed_at: self.pushed_at,
        }
    }
}

// --- Git data ---------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct OriginSha {
    pub(super) sha: String,
}

#[derive(Deserialize)]
pub(super) struct OriginBranch {
    name: String,
    commit: OriginSha,
}

impl OriginBranch {
    pub(super) fn into_model(self, default_branch: Option<&str>) -> Branch {
        branch_model(&self.name, self.commit.sha, default_branch)
    }
}

pub(super) fn branch_model(name: &str, sha: String, default_branch: Option<&str>) -> Branch {
    Branch {
        name: name.to_string(),
        sha,
        protected: false,
        default: default_branch == Some(name),
        last_commit_date: None,
        last_commit_message: None,
        last_commit_author: None,
    }
}

#[derive(Deserialize, Clone)]
pub(super) struct OriginObject {
    pub(super) sha: String,
    #[serde(default, rename = "type")]
    pub(super) kind: Option<String>,
}

#[derive(Deserialize, Clone)]
pub(super) struct OriginGitRef {
    #[serde(rename = "ref")]
    pub(super) name: String,
    pub(super) object: OriginObject,
}

/// `git/matching-refs`: the reference says the array is unwrapped, its schema and example wrap it
/// in `refs`. Accept both.
#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum OriginGitRefs {
    Array(Vec<OriginGitRef>),
    Wrapped {
        #[serde(default)]
        refs: Option<Vec<OriginGitRef>>,
    },
}

impl OriginGitRefs {
    pub(super) fn into_vec(self) -> Vec<OriginGitRef> {
        match self {
            Self::Array(refs) => refs,
            Self::Wrapped { refs } => refs.unwrap_or_default(),
        }
    }
}

#[derive(Deserialize, Clone)]
pub(super) struct OriginSignature {
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) email: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) date: Option<DateTime<Utc>>,
}

impl OriginSignature {
    /// Git identity; Origin does not link it to an account.
    pub(super) fn into_model(self) -> Option<User> {
        let name = non_empty(self.name);
        let email = non_empty(self.email);
        let username = name.clone().or_else(|| email.clone())?;
        Some(User {
            name,
            email,
            ..user_stub(username)
        })
    }

    pub(super) fn matches(&self, needle: &str) -> bool {
        [&self.name, &self.email]
            .into_iter()
            .flatten()
            .any(|v| v.to_lowercase().contains(needle))
    }
}

/// Annotated tag object.
#[derive(Deserialize)]
pub(super) struct OriginTag {
    #[serde(default)]
    pub(super) message: Option<String>,
    #[serde(default)]
    pub(super) tagger: Option<OriginSignature>,
    pub(super) object: OriginObject,
}

#[derive(Deserialize)]
pub(super) struct OriginCommitDetail {
    #[serde(default)]
    pub(super) author: Option<OriginSignature>,
    #[serde(default)]
    committer: Option<OriginSignature>,
    #[serde(default)]
    pub(super) message: Option<String>,
}

#[derive(Deserialize)]
struct OriginCommitStats {
    #[serde(default, deserialize_with = "opt_u64")]
    additions: Option<u64>,
    #[serde(default, deserialize_with = "opt_u64")]
    deletions: Option<u64>,
    #[serde(default, deserialize_with = "opt_u64")]
    total: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginCommit {
    pub(super) sha: String,
    pub(super) commit: OriginCommitDetail,
    #[serde(default)]
    parents: Option<Vec<OriginSha>>,
    #[serde(default)]
    stats: Option<OriginCommitStats>,
    #[serde(default)]
    web_url: Option<String>,
}

impl OriginCommit {
    pub(super) fn into_model(self) -> Commit {
        let detail = self.commit;
        let created_at = detail
            .author
            .as_ref()
            .and_then(|a| a.date)
            .or_else(|| detail.committer.as_ref().and_then(|c| c.date));
        Commit {
            sha: self.sha,
            message: detail.message.unwrap_or_default(),
            author: detail.author.and_then(OriginSignature::into_model),
            committer: detail.committer.and_then(OriginSignature::into_model),
            created_at,
            parents: self
                .parents
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.sha)
                .collect(),
            url: non_empty(self.web_url),
            verified: false,
            stats: self.stats.map(|s| {
                let additions = s.additions.unwrap_or(0);
                let deletions = s.deletions.unwrap_or(0);
                CommitStats {
                    additions,
                    deletions,
                    total: s.total.unwrap_or(additions + deletions),
                }
            }),
            files_changed: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginComparison {
    #[serde(default)]
    status: Option<String>,
    #[serde(default, deserialize_with = "opt_u64")]
    ahead_by: Option<u64>,
    #[serde(default, deserialize_with = "opt_u64")]
    behind_by: Option<u64>,
    #[serde(default)]
    pub(super) base_commit: Option<OriginSha>,
    #[serde(default)]
    pub(super) head_commit: Option<OriginSha>,
}

impl OriginComparison {
    /// Protobuf JSON may leave out a zero count; `status` says when a missing one means zero.
    fn count(&self, count: Option<u64>, zero_when: &str) -> Option<u64> {
        count.or_else(|| {
            let status = self.status.as_deref()?;
            (status == "identical" || status == zero_when).then_some(0)
        })
    }

    pub(super) fn ahead_by(&self) -> Option<u64> {
        self.count(self.ahead_by, "behind")
    }

    pub(super) fn behind_by(&self) -> Option<u64> {
        self.count(self.behind_by, "ahead")
    }
}

/// Changed file of a commit, comparison or pull request (`CommitFile` / `PullRequestFile`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginFile {
    pub(super) filename: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, deserialize_with = "opt_u64")]
    additions: Option<u64>,
    #[serde(default, deserialize_with = "opt_u64")]
    deletions: Option<u64>,
    /// Hunks only, without file headers. Empty for binary files.
    #[serde(default)]
    patch: Option<String>,
    #[serde(default)]
    previous_filename: Option<String>,
    #[serde(default)]
    patch_too_large: Option<bool>,
}

impl OriginFile {
    pub(super) fn into_model(self) -> DiffFile {
        DiffFile {
            path: self.filename,
            status: self.status.unwrap_or_else(|| "modified".to_string()),
            additions: self.additions.unwrap_or(0),
            deletions: self.deletions.unwrap_or(0),
            patch: non_empty(self.patch),
        }
    }

    /// Render a `diff --git` section. Origin reports no file modes, so none are written.
    pub(super) fn unified_diff(&self) -> String {
        let status = self.status.as_deref().unwrap_or("modified");
        let old = self
            .previous_filename
            .as_deref()
            .filter(|p| !p.is_empty())
            .unwrap_or(&self.filename);
        let before = quote_path("a/", old);
        let after = quote_path("b/", &self.filename);
        let mut out = format!("diff --git {before} {after}\n");
        if old != self.filename {
            let verb = if status == "copied" { "copy" } else { "rename" };
            out.push_str(&format!(
                "{verb} from {}\n{verb} to {}\n",
                quote_path("", old),
                quote_path("", &self.filename)
            ));
        }
        match self.patch.as_deref().filter(|p| !p.is_empty()) {
            Some(patch) => {
                let from = if status == "added" {
                    "/dev/null"
                } else {
                    &before
                };
                let to = if status == "removed" {
                    "/dev/null"
                } else {
                    &after
                };
                out.push_str(&format!("--- {from}\n+++ {to}\n{patch}"));
                if !patch.ends_with('\n') {
                    out.push('\n');
                }
            }
            None if self.patch_too_large == Some(true) => {
                out.push_str("# patch larger than 1 MiB, not served by Cursor Origin\n");
            }
            None => {}
        }
        out
    }
}

/// Quote a path the way Git does (`core.quotePath`) when it holds control characters, quotes,
/// backslashes or non-ASCII bytes.
fn quote_path(prefix: &str, path: &str) -> String {
    if path
        .bytes()
        .all(|b| (0x20..0x7f).contains(&b) && b != b'"' && b != b'\\')
    {
        return format!("{prefix}{path}");
    }
    let mut out = format!("\"{prefix}");
    for b in path.bytes() {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\t' => out.push_str("\\t"),
            b'\r' => out.push_str("\\r"),
            0x20..0x7f => out.push(char::from(b)),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out.push('"');
    out
}

// --- Files ------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct OriginContent {
    #[serde(default, rename = "type")]
    pub(super) kind: Option<String>,
    #[serde(default)]
    pub(super) sha: Option<String>,
    /// Omitted for an empty file.
    #[serde(default)]
    pub(super) content: Option<String>,
}

#[derive(Deserialize, Clone)]
pub(super) struct OriginTreeEntry {
    /// Relative to the requested tree.
    pub(super) path: String,
    #[serde(default)]
    pub(super) mode: Option<String>,
    #[serde(default, rename = "type")]
    pub(super) kind: Option<String>,
    pub(super) sha: String,
    #[serde(default, deserialize_with = "opt_u64")]
    pub(super) size: Option<u64>,
}

impl OriginTreeEntry {
    pub(super) fn file_kind(&self) -> FileKind {
        match (self.kind.as_deref(), self.mode.as_deref()) {
            (Some("tree"), _) => FileKind::Dir,
            (Some("commit"), _) => FileKind::Submodule,
            (_, Some("120000")) => FileKind::Symlink,
            _ => FileKind::File,
        }
    }

    pub(super) fn into_model(self, dir: &str) -> FileEntry {
        let path = if dir.is_empty() {
            self.path.clone()
        } else {
            format!("{dir}/{}", self.path)
        };
        FileEntry {
            name: path.rsplit('/').next().unwrap_or(&path).to_string(),
            kind: self.file_kind(),
            path,
            sha: Some(self.sha),
            size: self.size,
            download_url: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct OriginTree {
    #[serde(default)]
    pub(super) tree: Option<Vec<OriginTreeEntry>>,
    #[serde(default)]
    pub(super) truncated: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginGrepMatch {
    pub(super) path: String,
    #[serde(default, deserialize_with = "opt_u64")]
    pub(super) line_number: Option<u64>,
    #[serde(default)]
    pub(super) line: Option<String>,
    #[serde(default)]
    pub(super) kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginGrep {
    #[serde(default)]
    pub(super) matches: Option<Vec<OriginGrepMatch>>,
    #[serde(default)]
    pub(super) limit_hit: Option<bool>,
}

// --- Labels -----------------------------------------------------------------

#[derive(Deserialize, Clone)]
pub(super) struct OriginLabel {
    name: String,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

impl OriginLabel {
    pub(super) fn into_model(self) -> Label {
        Label {
            name: self.name,
            color: self
                .color
                .unwrap_or_default()
                .trim_start_matches('#')
                .to_string(),
            description: self.description.unwrap_or_default(),
            url: None,
        }
    }
}

// --- Checks -----------------------------------------------------------------

#[derive(Deserialize)]
struct OriginCheckOutput {
    #[serde(default)]
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginCheckRun {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    details_url: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    started_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    output: Option<OriginCheckOutput>,
}

impl OriginCheckRun {
    fn state(&self) -> CommitStatusState {
        match self.status.as_deref() {
            // `rerequested` keeps the superseded `conclusion`; the run is pending again.
            Some("queued" | "in_progress" | "rerequested") => CommitStatusState::Pending,
            // Still running, but its app already knows it will not pass.
            Some("failing") => CommitStatusState::Failure,
            Some("completed") => match self.conclusion.as_deref() {
                Some("success" | "neutral" | "skipped") => CommitStatusState::Success,
                Some("failure" | "timed_out" | "action_required") => CommitStatusState::Failure,
                Some("cancelled" | "stale") => CommitStatusState::Error,
                _ => CommitStatusState::Unknown,
            },
            _ => CommitStatusState::Unknown,
        }
    }

    pub(super) fn into_model(self) -> StatusCheck {
        let state = self.state();
        let verdict = match self.status.as_deref() {
            Some("completed") => self.conclusion,
            _ => self.status,
        };
        StatusCheck {
            context: non_empty(self.name).or(self.key).unwrap_or_default(),
            state,
            description: self.output.and_then(|o| non_empty(o.title)).or(verdict),
            target_url: non_empty(self.details_url),
            created_at: self.started_at,
            updated_at: self.completed_at,
        }
    }
}

/// Combine check states. A state this client does not know never counts as success.
pub(super) fn combined_state(checks: &[StatusCheck]) -> CommitStatusState {
    [
        CommitStatusState::Failure,
        CommitStatusState::Error,
        CommitStatusState::Pending,
        CommitStatusState::Unknown,
        CommitStatusState::Success,
    ]
    .into_iter()
    .find(|state| checks.iter().any(|c| c.state == *state))
    .unwrap_or(CommitStatusState::Unknown)
}

// --- Pull requests ----------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct OriginPullRef {
    #[serde(default, rename = "ref")]
    name: Option<String>,
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginTestMerge {
    #[serde(default)]
    pub(super) state: Option<String>,
    #[serde(default)]
    pub(super) base_sha: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginPullVersion {
    #[serde(default, deserialize_with = "opt_u64")]
    pub(super) number: Option<u64>,
    #[serde(default)]
    pub(super) head_sha: Option<String>,
    #[serde(default)]
    pub(super) potential_merge_commit: Option<OriginTestMerge>,
}

#[derive(Deserialize)]
pub(super) struct OriginPullReference {
    #[serde(deserialize_with = "req_u64")]
    pub(super) number: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginStack {
    #[serde(default)]
    pub(super) parent_pull_request: Option<OriginPullReference>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginPull {
    #[serde(deserialize_with = "req_u64")]
    pub(super) number: u64,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    pub(super) draft: Option<bool>,
    #[serde(default)]
    merged: Option<bool>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    head: Option<OriginPullRef>,
    #[serde(default)]
    base: Option<OriginPullRef>,
    #[serde(default)]
    author: Option<OriginActor>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    updated_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    closed_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    merged_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "opt_u64")]
    additions: Option<u64>,
    #[serde(default, deserialize_with = "opt_u64")]
    deletions: Option<u64>,
    #[serde(default, deserialize_with = "opt_u64")]
    changed_files: Option<u64>,
    #[serde(default)]
    labels: Option<Vec<OriginLabel>>,
    #[serde(default)]
    web_url: Option<String>,
    #[serde(default)]
    pub(super) stack: Option<OriginStack>,
    #[serde(default)]
    pub(super) version: Option<OriginPullVersion>,
}

impl OriginPull {
    pub(super) fn model_state(&self) -> PullRequestState {
        // Merged pull requests have `state: "closed"` and `merged: true`.
        if self.merged == Some(true) || self.merged_at.is_some() {
            PullRequestState::Merged
        } else if self.state.as_deref() == Some("closed") {
            PullRequestState::Closed
        } else {
            PullRequestState::Open
        }
    }

    pub(super) fn head_sha(&self) -> Option<&str> {
        let from_head = self.head.as_ref().and_then(|h| h.sha.as_deref());
        let from_version = self.version.as_ref().and_then(|v| v.head_sha.as_deref());
        from_head
            .filter(|s| !s.is_empty())
            .or(from_version.filter(|s| !s.is_empty()))
    }

    /// Number of the latest version, if `commit` is its head.
    pub(super) fn version_at(&self, commit: &str) -> Option<u64> {
        let version = self.version.as_ref()?;
        let head = version.head_sha.as_deref()?;
        version.number.filter(|_| head.eq_ignore_ascii_case(commit))
    }

    pub(super) fn head_branch(&self) -> &str {
        Self::ref_name(self.head.as_ref())
    }

    pub(super) fn base_branch(&self) -> &str {
        Self::ref_name(self.base.as_ref())
    }

    fn ref_name(side: Option<&OriginPullRef>) -> &str {
        side.and_then(|r| r.name.as_deref())
            .map_or("", short_branch)
    }

    /// `repo` is the full name of the repository the pull request was read from: Origin has no
    /// forks, the head branch always lives in the same repository.
    pub(super) fn into_model(
        self,
        web_base_url: &str,
        repo: &str,
        mergeable: Option<bool>,
    ) -> PullRequest {
        PullRequest {
            number: self.number,
            state: self.model_state(),
            source_branch: self.head_branch().to_string(),
            target_branch: self.base_branch().to_string(),
            head_sha: self.head_sha().map(str::to_string),
            head_repo: Some(repo.to_string()),
            from_fork: Some(false),
            title: self.title.unwrap_or_default(),
            body: self.body.unwrap_or_default(),
            draft: self.draft.unwrap_or(false),
            author: self.author.and_then(OriginActor::into_model),
            assignees: Vec::new(),
            labels: self
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(OriginLabel::into_model)
                .collect(),
            merged_by: None,
            mergeable,
            commits_count: None,
            review_comments_count: None,
            additions: self.additions,
            deletions: self.deletions,
            changed_files: self.changed_files,
            created_at: self.created_at,
            updated_at: self.updated_at,
            merged_at: self.merged_at,
            closed_at: self.closed_at,
            url: Some(
                non_empty(self.web_url)
                    .unwrap_or_else(|| format!("{web_base_url}/{repo}/pull/{}", self.number)),
            ),
            visibility: None,
        }
    }
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginVersionReference {
    #[serde(default)]
    pub(super) head_sha: Option<String>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginThread {
    pub(super) id: String,
    #[serde(default)]
    pub(super) version: Option<OriginVersionReference>,
    /// Empty for general-discussion threads.
    #[serde(default)]
    path: Option<String>,
    /// `0` for file-level threads.
    #[serde(default, deserialize_with = "opt_u64")]
    start_line: Option<u64>,
    /// `0` for single-line anchors.
    #[serde(default, deserialize_with = "opt_u64")]
    end_line: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) resolved_at: Option<DateTime<Utc>>,
}

impl OriginThread {
    pub(super) fn path(&self) -> Option<&str> {
        self.path.as_deref().filter(|p| !p.is_empty())
    }

    pub(super) fn line(&self) -> Option<u64> {
        self.end_line
            .filter(|l| *l > 0)
            .or(self.start_line.filter(|l| *l > 0))
    }
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginComment {
    pub(super) id: String,
    #[serde(default)]
    pub(super) thread: Option<OriginThread>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    author: Option<OriginActor>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub(super) reactions: Option<Vec<OriginReaction>>,
}

impl OriginComment {
    pub(super) fn is_inline(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| t.path().is_some())
    }

    pub(super) fn into_model(self, url: Option<String>, reply_to: Option<String>) -> Comment {
        Comment {
            id: self.id,
            body: self.body.unwrap_or_default(),
            author: actor_or_ghost(self.author),
            created_at: self.created_at.unwrap_or_default(),
            updated_at: self.updated_at,
            reply_to,
            url,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OriginReview {
    id: String,
    #[serde(default)]
    author: Option<OriginActor>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    submitted_at: Option<DateTime<Utc>>,
}

impl OriginReview {
    pub(super) fn into_model(self, url: String) -> Comment {
        Comment {
            id: self.id,
            body: self.body.unwrap_or_default(),
            author: actor_or_ghost(self.author),
            created_at: self.submitted_at.unwrap_or_else(Utc::now),
            updated_at: None,
            reply_to: None,
            url: Some(url),
        }
    }
}

// --- Reactions --------------------------------------------------------------

/// Origin's named reactions: canonical shortcode, API `content` name, emoji.
const REACTIONS: [(&str, &str, &str); 8] = [
    ("+1", "thumbs_up", "\u{1F44D}"),
    ("-1", "thumbs_down", "\u{1F44E}"),
    ("laugh", "laugh", "\u{1F604}"),
    ("hooray", "hooray", "\u{1F389}"),
    ("confused", "confused", "\u{1F615}"),
    ("heart", "heart", "\u{2764}\u{FE0F}"),
    ("rocket", "rocket", "\u{1F680}"),
    ("eyes", "eyes", "\u{1F440}"),
];

/// Canonical shortcode for a reaction given as an alias, a shortcode or one of the named emoji;
/// any other emoji stays as it is.
pub(super) fn canonical_reaction(raw: &str) -> String {
    let content = normalize_reaction_content(raw);
    let bare = content.trim_end_matches('\u{FE0F}');
    REACTIONS
        .iter()
        .find(|(_, name, emoji)| content == *name || bare == emoji.trim_end_matches('\u{FE0F}'))
        .map_or_else(|| content.clone(), |(code, _, _)| (*code).to_string())
}

/// Emoji for a canonical shortcode; `None` when the input is not one of the named reactions.
pub(super) fn reaction_emoji(shortcode: &str) -> Option<&'static str> {
    REACTIONS
        .iter()
        .find(|(code, _, _)| *code == shortcode)
        .map(|(_, _, emoji)| *emoji)
}

#[derive(Deserialize, Clone)]
pub(super) struct OriginReaction {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    pub(super) emoji: Option<String>,
    #[serde(default)]
    reactor: Option<OriginActor>,
}

impl OriginReaction {
    /// Canonical shortcode for the eight named reactions, the emoji itself for any other.
    pub(super) fn shortcode(&self) -> String {
        match self.content.as_deref() {
            Some(name) if REACTIONS.iter().any(|(_, n, _)| *n == name) => canonical_reaction(name),
            _ => canonical_reaction(self.emoji.as_deref().unwrap_or_default()),
        }
    }

    pub(super) fn into_model(self) -> Reaction {
        Reaction {
            id: None,
            content: self.shortcode(),
            user: self.reactor.and_then(OriginActor::into_model),
            created_at: None,
        }
    }
}

// --- Rate limit -------------------------------------------------------------

#[derive(Deserialize)]
struct OriginRateLimitResource {
    #[serde(default, deserialize_with = "opt_u64")]
    limit: Option<u64>,
    #[serde(default, deserialize_with = "opt_u64")]
    remaining: Option<u64>,
    #[serde(default, deserialize_with = "opt_u64")]
    reset: Option<u64>,
}

#[derive(Deserialize)]
struct OriginRateLimitResources {
    #[serde(default)]
    core: Option<OriginRateLimitResource>,
}

#[derive(Deserialize)]
pub(super) struct OriginRateLimit {
    #[serde(default)]
    resources: Option<OriginRateLimitResources>,
}

impl OriginRateLimit {
    pub(super) fn into_model(self) -> Option<RateLimit> {
        let core = self.resources?.core?;
        Some(RateLimit {
            limit: core.limit?,
            // Protobuf JSON may leave out a zero.
            remaining: core.remaining.unwrap_or(0),
            reset_at: core
                .reset
                .and_then(|ts| DateTime::from_timestamp(i64::try_from(ts).ok()?, 0)),
        })
    }
}
