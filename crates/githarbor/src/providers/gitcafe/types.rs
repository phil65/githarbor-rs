use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::http::deserialize_opt_datetime;
use crate::model::*;

// ---------------------------------------------------------------------------
// Private minimal GitCafe REST DTOs (OpenAPI 3.1 `https://git.cafe/api/openapi/json`,
// downloaded 2026-12-25, `info.version` 0.0.0). All bodies are camelCase.
// ---------------------------------------------------------------------------

pub(super) fn unix_to_datetime(ts: i64) -> Option<DateTime<Utc>> {
    (ts > 0).then(|| DateTime::from_timestamp(ts, 0)).flatten()
}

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

/// Cursor page envelope shared by every paginated GitCafe list (`items` + `next` cursor).
#[derive(Deserialize)]
pub(super) struct Page<T> {
    pub(super) items: Vec<T>,
    #[serde(default)]
    pub(super) next: Option<String>,
    /// Only some pages (e.g. `IssuePage`) report a total count.
    #[serde(default)]
    pub(super) total: Option<u64>,
}

// --- Actors -----------------------------------------------------------------

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeLinkedProfile {
    #[serde(default)]
    pub(super) handle: Option<String>,
    #[serde(default)]
    pub(super) display_name: Option<String>,
    #[serde(default)]
    pub(super) avatar_url: Option<String>,
}

/// `Author` union (`kind`: `local` | `github` | `unavailable`) flattened into optional fields.
#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeAuthor {
    #[serde(default)]
    pub(super) kind: Option<String>,
    #[serde(default)]
    pub(super) actor_id: Option<String>,
    #[serde(default)]
    pub(super) handle: Option<String>,
    #[serde(default)]
    pub(super) display_name: Option<String>,
    #[serde(default)]
    pub(super) avatar_url: Option<String>,
    #[serde(default)]
    pub(super) login: Option<String>,
    #[serde(default)]
    pub(super) linked_profile: Option<CafeLinkedProfile>,
}

impl CafeAuthor {
    pub(super) fn into_model(self, web_base_url: &str) -> User {
        match self.kind.as_deref() {
            Some("github") => {
                let linked = self.linked_profile.unwrap_or_default();
                let (username, url) = match (linked.handle, self.login) {
                    (Some(handle), _) => {
                        let url = format!("{web_base_url}/{handle}");
                        (handle, Some(url))
                    }
                    (None, Some(login)) => {
                        let url = format!("https://github.com/{login}");
                        (login, Some(url))
                    }
                    (None, None) => (self.actor_id.unwrap_or_default(), None),
                };
                User {
                    name: linked.display_name,
                    avatar_url: self.avatar_url.or(linked.avatar_url),
                    url,
                    ..user_stub(username)
                }
            }
            _ => {
                let url = self.handle.as_ref().map(|h| format!("{web_base_url}/{h}"));
                let username = self.handle.or(self.actor_id).unwrap_or_default();
                User {
                    name: self.display_name,
                    avatar_url: self.avatar_url,
                    url,
                    ..user_stub(username)
                }
            }
        }
    }
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeAssignee {
    #[serde(default)]
    pub(super) actor: Option<CafeAuthor>,
    #[serde(default)]
    pub(super) handle: Option<String>,
    #[serde(default)]
    pub(super) display_name: Option<String>,
    #[serde(default)]
    pub(super) avatar_url: Option<String>,
}

impl CafeAssignee {
    pub(super) fn into_model(self, web_base_url: &str) -> User {
        match (self.handle, self.actor) {
            (Some(handle), _) => User {
                url: Some(format!("{web_base_url}/{handle}")),
                name: self.display_name,
                avatar_url: self.avatar_url,
                ..user_stub(handle)
            },
            (None, Some(actor)) => actor.into_model(web_base_url),
            (None, None) => user_stub(String::new()),
        }
    }
}

/// `PublicOwnerProfile` (`/explore/owners/{handle}`) and `PublicProfile` (`/users/{handle}`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeProfile {
    pub(super) actor_id: String,
    pub(super) handle: String,
    #[serde(default)]
    pub(super) display_name: Option<String>,
    #[serde(default)]
    pub(super) bio: Option<String>,
    #[serde(default)]
    pub(super) location: Option<String>,
    #[serde(default)]
    pub(super) company: Option<String>,
    #[serde(default)]
    pub(super) website_url: Option<String>,
    #[serde(default)]
    pub(super) avatar_url: Option<String>,
}

impl CafeProfile {
    pub(super) fn into_model(self, web_base_url: &str) -> User {
        User {
            url: Some(format!("{web_base_url}/{}", self.handle)),
            name: self.display_name,
            avatar_url: self.avatar_url,
            bio: self.bio,
            location: self.location,
            company: self.company,
            blog: self.website_url,
            ..user_stub(self.handle)
        }
    }
}

// --- Repositories -----------------------------------------------------------

/// `RepoDetail` (`GET /repos/{o}/{r}`) and `RepoCollectionPage` items (subset of fields).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeRepo {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) owner: String,
    #[serde(default)]
    pub(super) visibility: String,
    #[serde(default)]
    pub(super) description: Option<String>,
    #[serde(default)]
    pub(super) topics: Vec<String>,
    #[serde(default)]
    pub(super) default_branch: Option<String>,
    /// Repository configuration generation (`expectedVersion` for ref writes and deletion).
    #[serde(default)]
    pub(super) version: u64,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) archived_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub(super) parent: Option<serde_json::Value>,
}

impl CafeRepo {
    pub(super) fn into_model(self, web_base_url: &str, open_issues_count: u64) -> RepoInfo {
        let default_branch = self.default_branch.unwrap_or_else(|| "main".to_string());
        let html_url = format!("{web_base_url}/{}/{}", self.owner, self.name);
        RepoInfo {
            full_name: format!("{}/{}", self.owner, self.name),
            clone_url: Some(format!("{html_url}.git")),
            edit_base_uri: format!("blob/{default_branch}/"),
            html_url,
            owner: self.owner,
            name: self.name,
            description: self.description.filter(|d| !d.is_empty()),
            default_branch,
            private: self.visibility == "private",
            archived: self.archived_at.is_some(),
            fork: self.parent.is_some_and(|p| !p.is_null()),
            stars: 0,
            forks: 0,
            open_issues_count,
            language: None,
            topics: self.topics,
            license: None,
            created_at: self.created_at,
            updated_at: self.updated_at,
            pushed_at: None,
        }
    }
}

/// Repository admission status (`POST /orgs/{slug}/repos`, `GET /orgs/{slug}/admissions/{id}`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeAdmission {
    pub(super) repo_id: String,
    pub(super) state: String,
    #[serde(default)]
    pub(super) last_error: Option<CafeAdmissionError>,
}

#[derive(Deserialize)]
pub(super) struct CafeAdmissionError {
    #[serde(default)]
    pub(super) code: String,
    #[serde(default)]
    pub(super) message: String,
}

// --- Refs, commits, compare -------------------------------------------------

#[derive(Deserialize)]
pub(super) struct CafeSignature {
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) email: String,
    #[serde(default)]
    pub(super) timestamp: i64,
}

impl CafeSignature {
    pub(super) fn into_user(self) -> User {
        User {
            name: (!self.name.is_empty()).then(|| self.name.clone()),
            email: (!self.email.is_empty()).then_some(self.email),
            ..user_stub(self.name)
        }
    }
}

#[derive(Deserialize)]
pub(super) struct CafeVerification {
    #[serde(default)]
    pub(super) verified: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeRefCommit {
    pub(super) oid: String,
    #[serde(default)]
    pub(super) summary: String,
    #[serde(default)]
    pub(super) committed_at: i64,
    #[serde(default)]
    pub(super) author: Option<CafeSignature>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeRef {
    pub(super) name: String,
    pub(super) oid: String,
    #[serde(default)]
    pub(super) is_head: bool,
    #[serde(default)]
    pub(super) target_commit: Option<CafeRefCommit>,
    #[serde(default)]
    pub(super) verification: Option<CafeVerification>,
}

impl CafeRef {
    pub(super) fn into_branch(self) -> Branch {
        let (sha, date, message, author) = match self.target_commit {
            Some(c) => (
                c.oid,
                unix_to_datetime(c.committed_at),
                (!c.summary.is_empty()).then_some(c.summary),
                c.author.map(CafeSignature::into_user),
            ),
            None => (self.oid, None, None, None),
        };
        Branch {
            name: self.name,
            sha,
            protected: false,
            default: self.is_head,
            last_commit_date: date,
            last_commit_message: message,
            last_commit_author: author,
        }
    }

    pub(super) fn into_tag(self, web_base_url: &str, owner: &str, repo: &str) -> Tag {
        let url = Some(format!("{web_base_url}/{owner}/{repo}/tree/{}", self.name));
        let verified = self.verification.is_some_and(|v| v.verified);
        let (sha, created_at, author) = match self.target_commit {
            Some(c) => (
                c.oid,
                unix_to_datetime(c.committed_at),
                c.author.map(CafeSignature::into_user),
            ),
            None => (self.oid, None, None),
        };
        Tag {
            name: self.name,
            sha,
            message: None,
            created_at,
            author,
            url,
            verified,
        }
    }
}

/// `SourceCommit`.
#[derive(Deserialize)]
pub(super) struct CafeCommit {
    pub(super) oid: String,
    #[serde(default)]
    pub(super) parents: Vec<String>,
    #[serde(default)]
    pub(super) message: String,
    #[serde(default)]
    pub(super) time: i64,
    #[serde(default)]
    pub(super) author: Option<CafeSignature>,
    #[serde(default)]
    pub(super) committer: Option<CafeSignature>,
    #[serde(default)]
    pub(super) verification: Option<CafeVerification>,
}

impl CafeCommit {
    pub(super) fn into_model(self, web_base_url: &str, owner: &str, repo: &str) -> Commit {
        let created_at = self
            .author
            .as_ref()
            .and_then(|a| unix_to_datetime(a.timestamp))
            .or_else(|| unix_to_datetime(self.time));
        Commit {
            url: Some(format!("{web_base_url}/{owner}/{repo}/commit/{}", self.oid)),
            sha: self.oid,
            message: self.message,
            author: self.author.map(CafeSignature::into_user),
            committer: self.committer.map(CafeSignature::into_user),
            created_at,
            parents: self.parents,
            verified: self.verification.is_some_and(|v| v.verified),
            stats: None,
            files_changed: Vec::new(),
        }
    }
}

/// Changed-file entry of `/compare` and `/pulls/{pr}/changes` pages.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeChangedFile {
    pub(super) path: String,
    #[serde(default)]
    pub(super) status: Option<String>,
    #[serde(default)]
    pub(super) binary: bool,
    #[serde(default)]
    pub(super) too_large: bool,
    #[serde(default)]
    pub(super) additions: Option<u64>,
    #[serde(default)]
    pub(super) deletions: Option<u64>,
}

impl CafeChangedFile {
    pub(super) fn into_model(self, patch: Option<String>) -> DiffFile {
        DiffFile {
            path: self.path,
            status: self.status.unwrap_or_else(|| "modified".to_string()),
            additions: self.additions.unwrap_or(0),
            deletions: self.deletions.unwrap_or(0),
            patch,
        }
    }
}

/// `GET /compare` page.
#[derive(Deserialize)]
pub(super) struct CafeComparePage {
    #[serde(default)]
    pub(super) next: Option<String>,
    pub(super) base: String,
    pub(super) head: String,
    #[serde(default)]
    pub(super) items: Vec<CafeChangedFile>,
}

/// `GET /pulls/{pr}/changes` page.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafePullChanges {
    pub(super) version: u64,
    #[serde(default)]
    pub(super) next: Option<String>,
    #[serde(default)]
    pub(super) items: Vec<CafeChangedFile>,
}

#[derive(Deserialize)]
pub(super) struct CafeDiffLine {
    pub(super) origin: String,
    #[serde(default)]
    pub(super) content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeHunk {
    pub(super) old_start: u64,
    pub(super) old_lines: u64,
    pub(super) new_start: u64,
    pub(super) new_lines: u64,
    #[serde(default)]
    pub(super) lines: Vec<CafeDiffLine>,
}

/// File with hunks (`POST /compare/files`, `POST /pulls/{pr}/diff-files`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafePatchedFile {
    pub(super) path: String,
    #[serde(default)]
    pub(super) old_path: Option<String>,
    #[serde(default)]
    pub(super) status: Option<String>,
    #[serde(default)]
    pub(super) binary: bool,
    #[serde(default)]
    pub(super) too_large: bool,
    /// The file's hunks were left out, e.g. because the answer would have been too long.
    #[serde(default)]
    pub(super) hunks_omitted: bool,
    #[serde(default)]
    pub(super) hunks: Vec<CafeHunk>,
}

impl CafePatchedFile {
    /// Render the hunks as the body of a unified diff (`@@` headers + prefixed lines).
    pub(super) fn patch_body(&self) -> Option<String> {
        if self.hunks.is_empty() {
            return None;
        }
        let mut out = String::new();
        for h in &self.hunks {
            out.push_str(&format!(
                "@@ -{},{} +{},{} @@\n",
                h.old_start, h.old_lines, h.new_start, h.new_lines
            ));
            for line in &h.lines {
                out.push_str(&line.origin);
                out.push_str(line.content.strip_suffix('\n').unwrap_or(&line.content));
                out.push('\n');
            }
        }
        Some(out)
    }

    /// Render a full `diff --git` section for this file.
    pub(super) fn unified_diff(&self) -> String {
        let old = self.old_path.as_deref().unwrap_or(&self.path);
        let status = self.status.as_deref().unwrap_or("modified");
        let mut out = format!("diff --git a/{old} b/{}\n", self.path);
        if self.binary {
            out.push_str(&format!(
                "Binary files a/{old} and b/{} differ\n",
                self.path
            ));
            return out;
        }
        let (from, to) = match status {
            "added" => ("/dev/null".to_string(), format!("b/{}", self.path)),
            "deleted" => (format!("a/{old}"), "/dev/null".to_string()),
            _ => (format!("a/{old}"), format!("b/{}", self.path)),
        };
        if let Some(body) = self.patch_body() {
            out.push_str(&format!("--- {from}\n+++ {to}\n"));
            out.push_str(&body);
        }
        if self.too_large || self.hunks_omitted {
            out.push_str("# changes left out by GitCafe\n");
        }
        out
    }
}

#[derive(Deserialize)]
pub(super) struct CafePatchedFiles {
    #[serde(default)]
    pub(super) items: Vec<CafePatchedFile>,
}

// --- Files ------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct CafeTreeEntry {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) oid: String,
    pub(super) kind: String,
}

impl CafeTreeEntry {
    pub(super) fn into_model(self) -> FileEntry {
        let kind = match self.kind.as_str() {
            "tree" => FileKind::Dir,
            "commit" => FileKind::Submodule,
            "symlink" => FileKind::Symlink,
            _ => FileKind::File,
        };
        FileEntry {
            path: self.path,
            name: self.name,
            kind,
            sha: Some(self.oid),
            size: None,
            download_url: None,
        }
    }
}

/// `GET /tree` page: `oid` is the resolved commit the listing was read from.
#[derive(Deserialize)]
pub(super) struct CafeTreePage {
    pub(super) oid: String,
    #[serde(default)]
    pub(super) items: Vec<CafeTreeEntry>,
    #[serde(default)]
    pub(super) next: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct CafeBlob {
    pub(super) oid: String,
    pub(super) path: String,
    #[serde(default)]
    pub(super) size: u64,
    #[serde(default)]
    pub(super) binary: bool,
    #[serde(default)]
    pub(super) content: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeSearchMatch {
    pub(super) line_number: u64,
    #[serde(default)]
    pub(super) line: String,
    pub(super) path: String,
}

#[derive(Deserialize)]
pub(super) struct CafeSearch {
    #[serde(default)]
    pub(super) commit: Option<String>,
    #[serde(default)]
    pub(super) matches: Vec<CafeSearchMatch>,
}

// --- Checks -----------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeCheck {
    pub(super) name: String,
    #[serde(default)]
    pub(super) status: String,
    #[serde(default)]
    pub(super) conclusion: Option<String>,
    #[serde(default)]
    pub(super) details_url: Option<String>,
    #[serde(default)]
    pub(super) summary: Option<String>,
}

impl CafeCheck {
    pub(super) fn into_model(self) -> StatusCheck {
        let state = if self.status != "completed" {
            CommitStatusState::Pending
        } else {
            match self.conclusion.as_deref() {
                Some("success" | "skipped" | "neutral") => CommitStatusState::Success,
                Some("failure" | "timed_out" | "startup_failure" | "action_required") => {
                    CommitStatusState::Failure
                }
                Some(other) => CommitStatusState::parse_loose(other),
                None => CommitStatusState::Unknown,
            }
        };
        StatusCheck {
            context: self.name,
            state,
            description: self.summary,
            target_url: self.details_url,
            created_at: None,
            updated_at: None,
        }
    }

    /// An entry of `unstarted`: a GitHub Actions run without a job, so without a check. Until
    /// someone approves it, its conclusion is `action_required`.
    pub(super) fn into_unstarted_model(self) -> StatusCheck {
        let waits = matches!(self.conclusion.as_deref(), None | Some("action_required"));
        let description = match self.conclusion.as_deref() {
            Some("action_required") => "waiting for approval".to_string(),
            Some(other) => other.to_string(),
            None => "not started".to_string(),
        };
        let mut check = self.into_model();
        if waits {
            check.state = CommitStatusState::Pending;
        }
        check.description = Some(description);
        check
    }
}

#[derive(Deserialize)]
pub(super) struct CafeChecksSummary {
    pub(super) state: String,
}

#[derive(Deserialize)]
pub(super) struct CafeChecksPage {
    #[serde(default)]
    pub(super) items: Vec<CafeCheck>,
    /// Not part of `summary`.
    #[serde(default)]
    pub(super) unstarted: Vec<CafeCheck>,
    #[serde(default)]
    pub(super) next: Option<String>,
    #[serde(default)]
    pub(super) summary: Option<CafeChecksSummary>,
}

// --- Labels & milestones ----------------------------------------------------

#[derive(Deserialize, Clone)]
pub(super) struct CafeLabelRef {
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) color: String,
    #[serde(default)]
    pub(super) description: Option<String>,
}

impl CafeLabelRef {
    pub(super) fn into_model(self) -> Label {
        Label {
            name: self.name,
            color: self.color.trim_start_matches('#').to_string(),
            description: self.description.unwrap_or_default(),
            url: None,
        }
    }
}

#[derive(Deserialize, Clone)]
pub(super) struct CafeLabel {
    pub(super) id: String,
    pub(super) name: String,
    #[serde(default)]
    pub(super) color: String,
    #[serde(default)]
    pub(super) description: Option<String>,
    #[serde(default)]
    pub(super) version: u64,
}

impl CafeLabel {
    pub(super) fn into_model(self) -> Label {
        CafeLabelRef {
            name: self.name,
            color: self.color,
            description: self.description,
        }
        .into_model()
    }
}

/// `{version, items}` receipt of `PUT /issues/{n}/labels` and `PUT /pulls/{n}/labels`.
#[derive(Deserialize)]
pub(super) struct CafeVersionReceipt {
    pub(super) version: u64,
}

#[derive(Deserialize)]
pub(super) struct CafeMilestoneRef {
    #[serde(default)]
    pub(super) title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeMilestoneProgress {
    #[serde(default)]
    pub(super) open_count: u64,
    #[serde(default)]
    pub(super) closed_count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeMilestone {
    pub(super) number: u64,
    pub(super) title: String,
    #[serde(default)]
    pub(super) description: Option<String>,
    #[serde(default)]
    pub(super) state: String,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) due_date: Option<DateTime<Utc>>,
    #[serde(default)]
    pub(super) progress: Option<CafeMilestoneProgress>,
}

impl CafeMilestone {
    pub(super) fn into_model(self) -> Milestone {
        Milestone {
            // GitCafe has no verified per-milestone web route.
            url: None,
            number: self.number,
            title: self.title,
            description: self.description.unwrap_or_default(),
            state: self.state,
            open_issues: self.progress.as_ref().map(|p| p.open_count),
            closed_issues: self.progress.as_ref().map(|p| p.closed_count),
            due_on: self.due_date,
        }
    }
}

// --- Issues -----------------------------------------------------------------

/// `Issue` / `IssueDetail` / `IssuePage` item.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeIssue {
    pub(super) id: String,
    pub(super) number: u64,
    pub(super) title: String,
    #[serde(default)]
    pub(super) description: Option<String>,
    #[serde(default)]
    pub(super) version: u64,
    #[serde(default)]
    pub(super) state_type: String,
    #[serde(default)]
    pub(super) author: Option<CafeAuthor>,
    #[serde(default)]
    pub(super) labels: Vec<CafeLabelRef>,
    #[serde(default)]
    pub(super) assignees: Vec<CafeAssignee>,
    #[serde(default)]
    pub(super) milestone: Option<CafeMilestoneRef>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) closed_at: Option<DateTime<Utc>>,
}

/// GitCafe issues carry a workflow `stateType`; `completed` / `canceled` are closed.
pub(super) fn issue_state(state_type: &str) -> IssueState {
    match state_type {
        "completed" | "canceled" => IssueState::Closed,
        _ => IssueState::Open,
    }
}

impl CafeIssue {
    pub(super) fn into_model(self, web_base_url: &str, owner: &str, repo: &str) -> Issue {
        Issue {
            url: Some(format!(
                "{web_base_url}/{owner}/{repo}/issues/{}",
                self.number
            )),
            number: self.number,
            title: self.title,
            body: self.description.unwrap_or_default(),
            state: issue_state(&self.state_type),
            author: self.author.map(|a| a.into_model(web_base_url)),
            assignees: self
                .assignees
                .into_iter()
                .map(|a| a.into_model(web_base_url))
                .collect(),
            labels: self
                .labels
                .into_iter()
                .map(CafeLabelRef::into_model)
                .collect(),
            milestone: self.milestone.map(|m| m.title),
            comments_count: 0,
            created_at: self.created_at,
            updated_at: self.updated_at,
            closed_at: self.closed_at,
            visibility: None,
        }
    }
}

/// `IssueCommentRead`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeIssueComment {
    pub(super) id: String,
    #[serde(default)]
    pub(super) body: String,
    #[serde(default)]
    pub(super) version: u64,
    #[serde(default)]
    pub(super) author: Option<CafeAuthor>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_at: Option<DateTime<Utc>>,
}

impl CafeIssueComment {
    pub(super) fn into_model(self, web_base_url: &str, issue_url: &str) -> Comment {
        Comment {
            url: Some(format!("{issue_url}#comment-{}", self.id)),
            id: self.id,
            body: self.body,
            author: self
                .author
                .map(|a| a.into_model(web_base_url))
                .unwrap_or_else(|| user_stub(String::new())),
            created_at: self.created_at.unwrap_or_else(Utc::now),
            updated_at: self.updated_at,
            reply_to: None,
        }
    }
}

/// `CommentRead` / `CommentDetail` (pull request comments, general and inline).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafePullComment {
    pub(super) id: String,
    #[serde(default)]
    pub(super) thread_id: Option<String>,
    #[serde(default)]
    pub(super) body: Option<String>,
    #[serde(default)]
    pub(super) version: u64,
    #[serde(default)]
    pub(super) author: Option<CafeAuthor>,
    #[serde(default)]
    pub(super) path: Option<String>,
    #[serde(default)]
    pub(super) line: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) resolved_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) deleted_at: Option<DateTime<Utc>>,
}

impl CafePullComment {
    pub(super) fn into_model(self, web_base_url: &str, pr_url: &str) -> Comment {
        let reply_to = self.thread_id.filter(|t| *t != self.id);
        Comment {
            url: Some(format!("{pr_url}#comment-{}", self.id)),
            id: self.id,
            body: self.body.unwrap_or_default(),
            author: self
                .author
                .map(|a| a.into_model(web_base_url))
                .unwrap_or_else(|| user_stub(String::new())),
            created_at: self.created_at.unwrap_or_else(Utc::now),
            updated_at: self.updated_at,
            reply_to,
        }
    }
}

// --- Reactions --------------------------------------------------------------

#[derive(Deserialize, Clone)]
pub(super) struct CafeSubject {
    pub(super) kind: String,
    pub(super) id: String,
}

#[derive(Deserialize, Clone)]
pub(super) struct CafeEmoji {
    #[serde(default)]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) value: Option<String>,
    #[serde(default)]
    pub(super) id: Option<String>,
}

impl CafeEmoji {
    /// Canonical reaction shortcode for this emoji (`+1`, `heart`, ...), else the raw value.
    pub(super) fn content(&self) -> String {
        match self.value.as_deref() {
            Some(v) if self.kind != "custom" => unicode_to_reaction(v),
            _ => self.id.clone().unwrap_or_default(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeReactionGroup {
    pub(super) subject: CafeSubject,
    pub(super) emoji: CafeEmoji,
    #[serde(default)]
    pub(super) viewer_reaction_id: Option<String>,
    #[serde(default)]
    pub(super) reactors: Vec<CafeAuthor>,
}

impl CafeReactionGroup {
    /// Expand a grouped reaction into one [`Reaction`] per reactor. The viewer's own reaction
    /// carries its removable id.
    pub(super) fn into_models(self, web_base_url: &str) -> Vec<Reaction> {
        let content = self.emoji.content();
        if self.reactors.is_empty() {
            return vec![Reaction {
                id: self.viewer_reaction_id,
                content,
                user: None,
                created_at: None,
            }];
        }
        let mut viewer_id = self.viewer_reaction_id;
        let count = self.reactors.len();
        self.reactors
            .into_iter()
            .enumerate()
            .map(|(i, r)| Reaction {
                // The API does not say which reactor is the viewer; attach the viewer's id to a
                // single-reactor group only, where it is unambiguous.
                id: if count == 1 && i == 0 {
                    viewer_id.take()
                } else {
                    None
                },
                content: content.clone(),
                user: Some(r.into_model(web_base_url)),
                created_at: None,
            })
            .collect()
    }
}

/// `Reaction` write receipt.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeReaction {
    pub(super) id: String,
    pub(super) emoji: CafeEmoji,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
}

const REACTIONS: &[(&str, &str)] = &[
    ("+1", "\u{1F44D}"),
    ("-1", "\u{1F44E}"),
    ("laugh", "\u{1F604}"),
    ("hooray", "\u{1F389}"),
    ("confused", "\u{1F615}"),
    ("heart", "\u{2764}\u{FE0F}"),
    ("rocket", "\u{1F680}"),
    ("eyes", "\u{1F440}"),
];

/// Map a canonical reaction shortcode to the unicode emoji GitCafe stores.
pub(super) fn reaction_to_unicode(content: &str) -> String {
    let canonical = normalize_reaction_content(content);
    REACTIONS
        .iter()
        .find(|(name, _)| *name == canonical)
        .map_or(canonical.clone(), |(_, emoji)| (*emoji).to_string())
}

/// Map a unicode emoji back to the canonical shortcode when it is one of the common set.
pub(super) fn unicode_to_reaction(value: &str) -> String {
    let bare = value.trim_end_matches('\u{FE0F}');
    REACTIONS
        .iter()
        .find(|(_, emoji)| emoji.trim_end_matches('\u{FE0F}') == bare)
        .map_or_else(|| value.to_string(), |(name, _)| (*name).to_string())
}

// --- Pull requests ----------------------------------------------------------

/// `PullRead` / `PullListItem`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafePull {
    pub(super) id: String,
    pub(super) number: u64,
    pub(super) title: String,
    #[serde(default)]
    pub(super) state: String,
    #[serde(default)]
    pub(super) draft: bool,
    #[serde(default)]
    pub(super) description: Option<String>,
    #[serde(default)]
    pub(super) author: Option<CafeAuthor>,
    #[serde(default)]
    pub(super) source_branch: String,
    #[serde(default)]
    pub(super) target_branch: String,
    #[serde(default)]
    pub(super) head_oid: Option<String>,
    #[serde(default)]
    pub(super) version: u64,
    #[serde(default)]
    pub(super) additions: Option<u64>,
    #[serde(default)]
    pub(super) deletions: Option<u64>,
    #[serde(default)]
    pub(super) changed_files: Option<u64>,
    #[serde(default)]
    pub(super) labels: Vec<CafeLabelRef>,
    #[serde(default)]
    pub(super) assignees: Vec<CafeAssignee>,
    #[serde(default)]
    pub(super) merge_route: Option<String>,
    #[serde(default)]
    pub(super) observed_base_oid: Option<String>,
    #[serde(default)]
    pub(super) is_cross_fork: bool,
    /// Source repository of a cross-fork pull request (`{owner, name}`), null otherwise.
    #[serde(default)]
    pub(super) source_repo: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) merged_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) closed_at: Option<DateTime<Utc>>,
}

impl CafePull {
    pub(super) fn to_model(&self, web_base_url: &str, owner: &str, repo: &str) -> PullRequest {
        let state = match self.state.as_str() {
            "merged" => PullRequestState::Merged,
            "closed" => PullRequestState::Closed,
            _ => PullRequestState::Open,
        };
        PullRequest {
            number: self.number,
            title: self.title.clone(),
            body: self.description.clone().unwrap_or_default(),
            state,
            draft: self.draft,
            source_branch: self.source_branch.clone(),
            target_branch: self.target_branch.clone(),
            head_sha: self.head_oid.clone(),
            head_repo: match &self.source_repo {
                Some(source) if !source.is_null() => source
                    .get("owner")
                    .and_then(|v| v.as_str())
                    .zip(source.get("name").and_then(|v| v.as_str()))
                    .map(|(owner, name)| format!("{owner}/{name}")),
                _ => (!self.is_cross_fork).then(|| format!("{owner}/{repo}")),
            },
            from_fork: Some(
                self.is_cross_fork || self.source_repo.as_ref().is_some_and(|v| !v.is_null()),
            ),
            author: self.author.clone().map(|a| a.into_model(web_base_url)),
            assignees: self
                .assignees
                .iter()
                .cloned()
                .map(|a| a.into_model(web_base_url))
                .collect(),
            labels: self
                .labels
                .iter()
                .cloned()
                .map(CafeLabelRef::into_model)
                .collect(),
            merged_by: None,
            mergeable: None,
            commits_count: None,
            review_comments_count: None,
            additions: self.additions,
            deletions: self.deletions,
            changed_files: self.changed_files,
            created_at: self.created_at,
            updated_at: self.updated_at,
            merged_at: self.merged_at,
            closed_at: self.closed_at,
            url: Some(format!(
                "{web_base_url}/{owner}/{repo}/pull/{}",
                self.number
            )),
            visibility: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct CafeProviderMessage {
    #[serde(default)]
    pub(super) code: Option<String>,
    #[serde(default)]
    pub(super) message: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct CafeMergeWaiting {
    #[serde(default)]
    pub(super) reason: String,
}

/// `MergeOutcome` (`POST /pulls/{pr}/merge`, `GET /pulls/{pr}/merge/{operation}`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeMergeOutcome {
    pub(super) id: String,
    pub(super) state: String,
    #[serde(default)]
    pub(super) reason: Option<String>,
    #[serde(default)]
    pub(super) failure: Option<String>,
    /// What an `accepted` merge waits for on GitHub's side.
    #[serde(default)]
    pub(super) waiting: Option<CafeMergeWaiting>,
    #[serde(default)]
    pub(super) provider_refusal: Option<CafeProviderMessage>,
    #[serde(default)]
    pub(super) provider_failure: Option<CafeProviderMessage>,
}

impl CafeMergeOutcome {
    pub(super) fn failure_message(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(r) = &self.reason {
            parts.push(r.clone());
        }
        if let Some(f) = &self.failure {
            parts.push(f.clone());
        }
        for p in [&self.provider_refusal, &self.provider_failure]
            .into_iter()
            .flatten()
        {
            if let Some(m) = p.message.as_ref().or(p.code.as_ref()) {
                parts.push(m.clone());
            }
        }
        if parts.is_empty() {
            "merge failed".to_string()
        } else {
            parts.join(": ")
        }
    }
}

/// Review submission receipt.
#[derive(Deserialize)]
pub(super) struct CafeReviewReceipt {
    pub(super) id: String,
    #[serde(default)]
    pub(super) author: Option<CafeAuthor>,
}

/// Both commits of the diff that `/changes` shows; only the base is of interest.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafePullBase {
    pub(super) base_oid: String,
}

/// A review draft as later requests name it: every change makes a new version.
#[derive(serde::Serialize, Deserialize)]
pub(super) struct CafeDraftVersion {
    pub(super) id: String,
    pub(super) version: u64,
}

#[derive(Deserialize)]
pub(super) struct CafeDraft {
    pub(super) draft: Option<CafeDraftVersion>,
}

#[derive(Deserialize)]
pub(super) struct CafeDraftComment {
    pub(super) draft: CafeDraftVersion,
    pub(super) comment: CafeId,
}

#[derive(Deserialize)]
pub(super) struct CafeId {
    pub(super) id: String,
}

// --- Releases ---------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeAsset {
    pub(super) id: String,
    pub(super) release_id: String,
    pub(super) name: String,
    #[serde(default)]
    pub(super) content_type: Option<String>,
    #[serde(default)]
    pub(super) size: u64,
    #[serde(default)]
    pub(super) download_count: u64,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_at: Option<DateTime<Utc>>,
}

impl CafeAsset {
    pub(super) fn into_model(self, repo_api_base: &str) -> Asset {
        Asset {
            url: format!(
                "{repo_api_base}/releases/{}/assets/{}/download",
                self.release_id, self.id
            ),
            name: self.name,
            size: self.size,
            download_count: self.download_count,
            content_type: self.content_type,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// A file of a release that is synced from GitHub, which stays there.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeGithubAsset {
    pub(super) name: String,
    #[serde(default)]
    pub(super) content_type: Option<String>,
    #[serde(default)]
    pub(super) size: u64,
    pub(super) download_url: String,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) updated_at: Option<DateTime<Utc>>,
}

impl CafeGithubAsset {
    pub(super) fn into_model(self) -> Asset {
        Asset {
            url: self.download_url,
            name: self.name,
            size: self.size,
            download_count: 0,
            content_type: self.content_type,
            created_at: None,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeRelease {
    pub(super) id: String,
    pub(super) tag_name: String,
    #[serde(default)]
    pub(super) target_commitish: Option<String>,
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) body: Option<String>,
    #[serde(default)]
    pub(super) draft: bool,
    #[serde(default)]
    pub(super) prerelease: bool,
    #[serde(default)]
    pub(super) author: Option<CafeAuthor>,
    #[serde(default)]
    pub(super) assets: Vec<CafeAsset>,
    #[serde(default)]
    pub(super) github_assets: Vec<CafeGithubAsset>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) published_at: Option<DateTime<Utc>>,
}

impl CafeRelease {
    pub(super) fn into_model(
        self,
        web_base_url: &str,
        repo_api_base: &str,
        owner: &str,
        repo: &str,
    ) -> Release {
        Release {
            // No verified per-release web route: link the repository's release list.
            url: Some(format!("{web_base_url}/{owner}/{repo}/releases")),
            name: self
                .name
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| self.tag_name.clone()),
            tag_name: self.tag_name,
            body: self.body.unwrap_or_default(),
            draft: self.draft,
            prerelease: self.prerelease,
            target_commitish: self.target_commitish,
            author: self.author.map(|a| a.into_model(web_base_url)),
            assets: self
                .assets
                .into_iter()
                .map(|a| a.into_model(repo_api_base))
                .chain(
                    self.github_assets
                        .into_iter()
                        .map(CafeGithubAsset::into_model),
                )
                .collect(),
            created_at: self.created_at,
            published_at: self.published_at,
        }
    }
}

// --- Actions ----------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeRun {
    pub(super) id: String,
    #[serde(default)]
    pub(super) run_number: Option<u64>,
    #[serde(default)]
    pub(super) workflow_path: String,
    #[serde(default)]
    pub(super) workflow_name: String,
    #[serde(default, rename = "ref")]
    pub(super) git_ref: String,
    #[serde(default)]
    pub(super) head_oid: Option<String>,
    #[serde(default)]
    pub(super) status: String,
    #[serde(default)]
    pub(super) conclusion: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) started_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) completed_at: Option<DateTime<Utc>>,
}

/// Strip `refs/heads/` / `refs/tags/` from a ref for display as a branch name.
pub(super) fn short_ref(r: &str) -> String {
    r.strip_prefix("refs/heads/")
        .or_else(|| r.strip_prefix("refs/tags/"))
        .unwrap_or(r)
        .to_string()
}

impl CafeRun {
    pub(super) fn into_model(self, web_base_url: &str, owner: &str, repo: &str) -> WorkflowRun {
        let url = format!("{web_base_url}/{owner}/{repo}/actions/runs/{}", self.id);
        WorkflowRun {
            workflow_id: self.workflow_path,
            name: self.workflow_name,
            status: self.status,
            conclusion: self.conclusion,
            branch: (!self.git_ref.is_empty()).then(|| short_ref(&self.git_ref)),
            commit_sha: self.head_oid,
            run_number: self.run_number,
            url: Some(url),
            logs_url: None,
            updated_at: self.completed_at.or(self.started_at).or(self.created_at),
            created_at: self.created_at,
            started_at: self.started_at,
            completed_at: self.completed_at,
            id: self.id,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct CafeJobStepDef {
    pub(super) id: String,
    #[serde(default)]
    pub(super) name: String,
}

#[derive(Deserialize)]
pub(super) struct CafeJobStepState {
    pub(super) id: String,
    #[serde(default)]
    pub(super) status: String,
    #[serde(default)]
    pub(super) conclusion: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeJobAttempt {
    #[serde(default)]
    pub(super) runner_name: Option<String>,
    #[serde(default)]
    pub(super) steps: Vec<CafeJobStepState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeJob {
    pub(super) id: String,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) status: String,
    #[serde(default)]
    pub(super) conclusion: Option<String>,
    #[serde(default)]
    pub(super) steps: Vec<CafeJobStepDef>,
    #[serde(default)]
    pub(super) latest_attempt: Option<CafeJobAttempt>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) started_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_opt_datetime")]
    pub(super) completed_at: Option<DateTime<Utc>>,
}

impl CafeJob {
    pub(super) fn into_model(self, run_id: &str, run_url: &str) -> WorkflowJob {
        let attempt = self.latest_attempt;
        let runner_name = attempt
            .as_ref()
            .and_then(|a| a.runner_name.clone())
            .filter(|n| !n.is_empty());
        let states = attempt.map(|a| a.steps).unwrap_or_default();
        let steps = self
            .steps
            .into_iter()
            .enumerate()
            .map(|(i, def)| {
                let state = states.iter().find(|s| s.id == def.id);
                WorkflowStep {
                    name: if def.name.is_empty() {
                        def.id.clone()
                    } else {
                        def.name
                    },
                    status: state.map_or_else(|| "pending".to_string(), |s| s.status.clone()),
                    conclusion: state.and_then(|s| s.conclusion.clone()),
                    number: Some(i as u64 + 1),
                    started_at: None,
                    completed_at: None,
                }
            })
            .collect();
        WorkflowJob {
            id: self.id,
            run_id: run_id.to_string(),
            name: self.name,
            status: self.status,
            conclusion: self.conclusion,
            runner_name,
            url: Some(run_url.to_string()),
            started_at: self.started_at,
            completed_at: self.completed_at,
            steps,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct CafeRunDetail {
    pub(super) run: CafeRun,
    #[serde(default)]
    pub(super) jobs: Vec<CafeJob>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeLogChunk {
    pub(super) sequence: u64,
    #[serde(default)]
    pub(super) starts_line: bool,
    #[serde(default)]
    pub(super) text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeLogPage {
    #[serde(default)]
    pub(super) chunks: Vec<CafeLogChunk>,
    /// Older records exist before the first returned chunk.
    #[serde(default)]
    pub(super) earlier: bool,
}

// --- Asynchronous push jobs -------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafeRefUpdate {
    #[serde(default)]
    pub(super) after_oid: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CafePushReceipt {
    #[serde(default)]
    pub(super) ref_updates: Vec<CafeRefUpdate>,
}

#[derive(Deserialize)]
pub(super) struct CafeNativeFailure {
    #[serde(default)]
    pub(super) code: String,
}

#[derive(Deserialize)]
pub(super) struct CafeNativeSummary {
    #[serde(default)]
    pub(super) state: String,
    #[serde(default)]
    pub(super) message: Option<String>,
    #[serde(default)]
    pub(super) failure: Option<CafeNativeFailure>,
}

/// `GitPushStatus`: durable receipt of ref creation / deletion and changeset jobs.
#[derive(Deserialize)]
pub(super) struct CafePushStatus {
    pub(super) id: String,
    pub(super) state: String,
    #[serde(default)]
    pub(super) accounted: bool,
    #[serde(default)]
    pub(super) native: Option<CafeNativeSummary>,
    #[serde(default)]
    pub(super) receipt: Option<CafePushReceipt>,
}

impl CafePushStatus {
    pub(super) fn after_oid(&self) -> Option<String> {
        self.receipt
            .as_ref()?
            .ref_updates
            .first()?
            .after_oid
            .clone()
    }

    pub(super) fn failure_message(&self) -> String {
        let mut msg = format!("push job {} {}", self.id, self.state);
        if let Some(native) = &self.native {
            msg.push_str(&format!(" (native: {}", native.state));
            if let Some(f) = &native.failure {
                msg.push_str(&format!(", {}", f.code));
            }
            if let Some(m) = &native.message {
                msg.push_str(&format!(", {m}"));
            }
            msg.push(')');
        }
        msg
    }
}
