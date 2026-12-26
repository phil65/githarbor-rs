use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::events::{EventKind, ForgeEvent};
use crate::model::*;

// ---------------------------------------------------------------------------
// Private minimal GitHub REST v3 DTOs
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct GhRepo {
    pub(super) name: String,
    pub(super) full_name: String,
    pub(super) owner: GhUserLite,
    pub(super) description: Option<String>,
    pub(super) default_branch: Option<String>,
    pub(super) private: Option<bool>,
    pub(super) archived: Option<bool>,
    pub(super) fork: Option<bool>,
    pub(super) stargazers_count: Option<u64>,
    pub(super) forks_count: Option<u64>,
    pub(super) open_issues_count: Option<u64>,
    pub(super) language: Option<String>,
    pub(super) topics: Option<Vec<String>>,
    pub(super) license: Option<GhLicense>,
    pub(super) html_url: String,
    pub(super) clone_url: Option<String>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) pushed_at: Option<DateTime<Utc>>,
}

impl GhRepo {
    pub(super) fn into_model(self) -> RepoInfo {
        let default_branch = self.default_branch.unwrap_or_else(|| "main".to_string());
        let edit_base_uri = format!("edit/{default_branch}/");
        RepoInfo {
            owner: self.owner.login,
            name: self.name,
            full_name: self.full_name,
            description: self.description,
            default_branch,
            private: self.private.unwrap_or(false),
            archived: self.archived.unwrap_or(false),
            fork: self.fork.unwrap_or(false),
            stars: self.stargazers_count.unwrap_or(0),
            forks: self.forks_count.unwrap_or(0),
            open_issues_count: self.open_issues_count.unwrap_or(0),
            language: self.language,
            topics: self.topics.unwrap_or_default(),
            license: self.license.and_then(|l| l.spdx_id.or(l.name)),
            html_url: self.html_url,
            clone_url: self.clone_url,
            edit_base_uri,
            created_at: self.created_at,
            updated_at: self.updated_at,
            pushed_at: self.pushed_at,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhLicense {
    pub(super) spdx_id: Option<String>,
    pub(super) name: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GhUserLite {
    pub(super) login: String,
    pub(super) avatar_url: Option<String>,
    pub(super) html_url: Option<String>,
    pub(super) site_admin: Option<bool>,
}

impl GhUserLite {
    pub(super) fn into_model(self) -> User {
        User {
            username: self.login,
            name: None,
            email: None,
            avatar_url: self.avatar_url,
            bio: None,
            location: None,
            company: None,
            blog: None,
            url: self.html_url,
            is_admin: self.site_admin,
            followers: None,
            following: None,
            public_repos: None,
            created_at: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhUser {
    pub(super) login: String,
    #[serde(rename = "type")]
    pub(super) kind: Option<String>,
    pub(super) name: Option<String>,
    pub(super) email: Option<String>,
    pub(super) avatar_url: Option<String>,
    pub(super) bio: Option<String>,
    pub(super) location: Option<String>,
    pub(super) company: Option<String>,
    pub(super) blog: Option<String>,
    pub(super) html_url: Option<String>,
    pub(super) site_admin: Option<bool>,
    pub(super) followers: Option<u64>,
    pub(super) following: Option<u64>,
    pub(super) public_repos: Option<u64>,
    pub(super) created_at: Option<DateTime<Utc>>,
}

impl GhUser {
    pub(super) fn into_model(self) -> User {
        User {
            username: self.login,
            name: self.name,
            email: self.email,
            avatar_url: self.avatar_url,
            bio: self.bio,
            location: self.location,
            company: self.company,
            blog: self.blog.filter(|b| !b.is_empty()),
            url: self.html_url,
            is_admin: self.site_admin,
            followers: self.followers,
            following: self.following,
            public_repos: self.public_repos,
            created_at: self.created_at,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhContributor {
    pub(super) login: String,
    pub(super) avatar_url: Option<String>,
    pub(super) html_url: Option<String>,
    pub(super) contributions: u64,
}

impl GhContributor {
    pub(super) fn into_model(self) -> User {
        User {
            username: self.login,
            name: None,
            email: None,
            avatar_url: self.avatar_url,
            bio: None,
            location: None,
            company: None,
            blog: None,
            url: self.html_url,
            is_admin: None,
            followers: None,
            following: None,
            public_repos: None,
            created_at: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhCombinedStatus {
    pub(super) sha: String,
    pub(super) state: String,
    pub(super) statuses: Vec<GhStatusEntry>,
}

#[derive(Deserialize)]
pub(super) struct GhStatusEntry {
    pub(super) context: String,
    pub(super) state: String,
    pub(super) description: Option<String>,
    pub(super) target_url: Option<String>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
pub(super) struct GhRateLimitResponse {
    pub(super) resources: GhRateLimitResources,
}

#[derive(Deserialize)]
pub(super) struct GhRateLimitResources {
    pub(super) core: GhRateLimitCore,
}

#[derive(Deserialize)]
pub(super) struct GhRateLimitCore {
    pub(super) limit: u64,
    pub(super) remaining: u64,
    pub(super) reset: i64,
}

#[derive(Deserialize)]
pub(super) struct GhBranchSummary {
    pub(super) name: String,
    pub(super) commit: GhShaRef,
    pub(super) protected: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct GhBranchDetail {
    pub(super) name: String,
    pub(super) commit: GhCommit,
    pub(super) protected: Option<bool>,
}

impl GhBranchDetail {
    pub(super) fn into_model(self, default: bool) -> Branch {
        let commit = self.commit.into_model();
        Branch {
            name: self.name,
            sha: commit.sha,
            protected: self.protected.unwrap_or(false),
            default,
            last_commit_date: commit.created_at,
            last_commit_message: Some(commit.message),
            last_commit_author: commit.author,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhShaRef {
    pub(super) sha: String,
    pub(super) url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GhTag {
    pub(super) name: String,
    pub(super) commit: GhShaRef,
}

#[derive(Deserialize)]
pub(super) struct GhCommit {
    /// Only in search results.
    pub(super) repository: Option<GhFoundIn>,
    pub(super) sha: String,
    pub(super) commit: GhCommitInner,
    pub(super) author: Option<GhUserLite>,
    pub(super) committer: Option<GhUserLite>,
    pub(super) parents: Option<Vec<GhShaRef>>,
    pub(super) html_url: Option<String>,
    pub(super) stats: Option<GhCommitStats>,
    pub(super) files: Option<Vec<GhFileRef>>,
}

#[derive(Deserialize)]
pub(super) struct GhCommitInner {
    pub(super) message: String,
    pub(super) author: Option<GhGitActor>,
    pub(super) committer: Option<GhGitActor>,
    pub(super) verification: Option<GhVerification>,
}

#[derive(Deserialize)]
pub(super) struct GhGitActor {
    pub(super) name: Option<String>,
    pub(super) email: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    pub(super) date: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
pub(super) struct GhVerification {
    pub(super) verified: bool,
}

/// A commit of the Git database API.
#[derive(Deserialize)]
pub(super) struct GhGitCommit {
    pub(super) sha: String,
    pub(super) tree: GhShaRef,
    pub(super) parents: Option<Vec<GhShaRef>>,
    pub(super) html_url: Option<String>,
    #[serde(flatten)]
    pub(super) commit: GhCommitInner,
}

impl GhGitCommit {
    pub(super) fn into_model(self) -> Commit {
        GhCommit {
            repository: None,
            sha: self.sha,
            commit: self.commit,
            author: None,
            committer: None,
            parents: self.parents,
            html_url: self.html_url,
            stats: None,
            files: None,
        }
        .into_model()
    }
}

/// A file of a tree to create.
#[derive(Serialize)]
pub(super) struct GhNewTreeEntry {
    pub(super) path: String,
    pub(super) mode: &'static str,
    pub(super) r#type: &'static str,
    #[serde(flatten)]
    pub(super) data: GhNewTreeData,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum GhNewTreeData {
    Content {
        content: String,
    },
    /// `null` deletes the file.
    Sha {
        sha: Option<String>,
    },
}

#[derive(Deserialize)]
pub(super) struct GhCommitStats {
    pub(super) additions: u64,
    pub(super) deletions: u64,
    pub(super) total: u64,
}

#[derive(Deserialize)]
pub(super) struct GhFileRef {
    pub(super) filename: String,
}

fn actor_to_user(user: Option<GhUserLite>, actor: Option<GhGitActor>) -> Option<User> {
    match (user, actor) {
        (Some(u), Some(a)) => {
            let mut m = u.into_model();
            m.name = a.name;
            m.email = a.email;
            Some(m)
        }
        (Some(u), None) => Some(u.into_model()),
        (None, Some(a)) => Some(User {
            username: a.name.clone().unwrap_or_default(),
            name: a.name,
            email: a.email,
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
        }),
        (None, None) => None,
    }
}

impl GhCommit {
    pub(super) fn into_model(self) -> Commit {
        let created_at = self
            .commit
            .author
            .as_ref()
            .and_then(|a| a.date)
            .or_else(|| self.commit.committer.as_ref().and_then(|c| c.date));
        let author = actor_to_user(self.author, self.commit.author);
        let committer = actor_to_user(self.committer, self.commit.committer);
        Commit {
            sha: self.sha,
            message: self.commit.message,
            author,
            committer,
            created_at,
            parents: self
                .parents
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.sha)
                .collect(),
            url: self.html_url,
            verified: self.commit.verification.is_some_and(|v| v.verified),
            stats: self.stats.map(|s| CommitStats {
                additions: s.additions,
                deletions: s.deletions,
                total: s.total,
            }),
            files_changed: self
                .files
                .unwrap_or_default()
                .into_iter()
                .map(|f| f.filename)
                .collect(),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhSearchCommitsResp {
    pub(super) items: Vec<GhCommit>,
}

#[derive(Deserialize)]
pub(super) struct GhCompare {
    pub(super) ahead_by: u64,
    pub(super) behind_by: u64,
    #[serde(default)]
    pub(super) total_commits: Option<u64>,
    pub(super) commits: Vec<GhCommit>,
    pub(super) files: Option<Vec<GhCompareFile>>,
}

#[derive(Deserialize)]
pub(super) struct GhCompareFile {
    pub(super) filename: String,
    pub(super) status: String,
    pub(super) additions: u64,
    pub(super) deletions: u64,
    pub(super) patch: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GhContentFile {
    #[serde(rename = "type")]
    pub(super) kind: Option<String>,
    pub(super) submodule_git_url: Option<String>,
    pub(super) path: String,
    pub(super) sha: String,
    pub(super) size: Option<u64>,
    pub(super) encoding: Option<String>,
    pub(super) content: Option<String>,
    pub(super) download_url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GhContentEntry {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) sha: String,
    pub(super) size: Option<u64>,
    #[serde(rename = "type")]
    pub(super) kind: String,
    /// `null` for a submodule on another host.
    pub(super) git_url: Option<String>,
    pub(super) download_url: Option<String>,
}

impl GhContentEntry {
    /// In a list, GitHub calls a submodule a file. It points to a tree and has nothing to download.
    pub(super) fn is_submodule(&self) -> bool {
        let points_to_blob = |url: &String| url.contains("/git/blobs/");
        self.kind == "submodule"
            || self.kind == "file"
                && self.size == Some(0)
                && self.download_url.is_none()
                && !self.git_url.as_ref().is_some_and(points_to_blob)
    }
}

#[derive(Deserialize)]
pub(super) struct GhGitTreeResp {
    #[serde(default)]
    pub(super) truncated: bool,
    pub(super) tree: Vec<GhGitTreeEntry>,
}

#[derive(Deserialize)]
pub(super) struct GhGitTreeEntry {
    pub(super) path: String,
    pub(super) sha: String,
    pub(super) mode: Option<String>,
    pub(super) size: Option<u64>,
    #[serde(rename = "type")]
    pub(super) kind: String,
}

#[derive(Deserialize)]
pub(super) struct GhLabel {
    pub(super) name: String,
    pub(super) color: Option<String>,
    pub(super) description: Option<String>,
    pub(super) url: Option<String>,
}

impl GhLabel {
    pub(super) fn into_model(self) -> Label {
        Label {
            name: self.name,
            color: self.color.unwrap_or_default(),
            description: self.description.unwrap_or_default(),
            url: self.url,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhMilestone {
    pub(super) title: String,
}

#[derive(Deserialize)]
pub(super) struct GhIssue {
    pub(super) repository_url: Option<String>,
    pub(super) number: u64,
    pub(super) title: String,
    pub(super) body: Option<String>,
    pub(super) state: String,
    pub(super) user: Option<GhUserLite>,
    pub(super) assignees: Option<Vec<GhUserLite>>,
    pub(super) labels: Option<Vec<GhLabel>>,
    pub(super) milestone: Option<GhMilestone>,
    pub(super) comments: Option<u64>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) closed_at: Option<DateTime<Utc>>,
    pub(super) html_url: Option<String>,
    pub(super) pull_request: Option<serde_json::Value>,
}

impl GhIssue {
    pub(super) fn into_model(self) -> Issue {
        let state = if self.state.eq_ignore_ascii_case("closed") {
            IssueState::Closed
        } else {
            IssueState::Open
        };
        Issue {
            number: self.number,
            title: self.title,
            body: self.body.unwrap_or_default(),
            state,
            author: self.user.map(GhUserLite::into_model),
            assignees: self
                .assignees
                .unwrap_or_default()
                .into_iter()
                .map(GhUserLite::into_model)
                .collect(),
            labels: self
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(GhLabel::into_model)
                .collect(),
            milestone: self.milestone.map(|m| m.title),
            comments_count: self.comments.unwrap_or(0),
            created_at: self.created_at,
            updated_at: self.updated_at,
            closed_at: self.closed_at,
            url: self.html_url,
            visibility: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhPrRepo {
    pub(super) full_name: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GhPrBranch {
    #[serde(rename = "ref")]
    pub(super) git_ref: String,
    pub(super) sha: Option<String>,
    /// `null` once the fork a pull request came from has been deleted.
    pub(super) repo: Option<GhPrRepo>,
}

impl GhPrBranch {
    pub(super) fn repo_name(&self) -> Option<&str> {
        self.repo.as_ref()?.full_name.as_deref()
    }
}

/// Whether `head` lives in another repository than `base`. A missing head repository next to a
/// known base repository is a deleted fork.
pub(super) fn is_from_fork(head: &GhPrBranch, base: &GhPrBranch) -> Option<bool> {
    let base = base.repo_name()?;
    Some(
        head.repo_name()
            .is_none_or(|head| !head.eq_ignore_ascii_case(base)),
    )
}

#[derive(Deserialize)]
pub(super) struct GhPullRequest {
    pub(super) number: u64,
    pub(super) title: String,
    pub(super) body: Option<String>,
    pub(super) state: String,
    pub(super) draft: Option<bool>,
    pub(super) head: GhPrBranch,
    pub(super) base: GhPrBranch,
    pub(super) user: Option<GhUserLite>,
    pub(super) assignees: Option<Vec<GhUserLite>>,
    pub(super) labels: Option<Vec<GhLabel>>,
    pub(super) merged_by: Option<GhUserLite>,
    pub(super) mergeable: Option<bool>,
    pub(super) commits: Option<u64>,
    pub(super) review_comments: Option<u64>,
    pub(super) additions: Option<u64>,
    pub(super) deletions: Option<u64>,
    pub(super) changed_files: Option<u64>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) merged_at: Option<DateTime<Utc>>,
    pub(super) closed_at: Option<DateTime<Utc>>,
    pub(super) html_url: Option<String>,
}

impl GhPullRequest {
    pub(super) fn into_model(self) -> PullRequest {
        let state = if self.merged_at.is_some() {
            PullRequestState::Merged
        } else if self.state.eq_ignore_ascii_case("closed") {
            PullRequestState::Closed
        } else {
            PullRequestState::Open
        };
        let from_fork = is_from_fork(&self.head, &self.base);
        PullRequest {
            number: self.number,
            title: self.title,
            body: self.body.unwrap_or_default(),
            state,
            draft: self.draft.unwrap_or(false),
            source_branch: self.head.git_ref,
            target_branch: self.base.git_ref,
            head_sha: self.head.sha,
            head_repo: self.head.repo.and_then(|r| r.full_name),
            from_fork,
            author: self.user.map(GhUserLite::into_model),
            assignees: self
                .assignees
                .unwrap_or_default()
                .into_iter()
                .map(GhUserLite::into_model)
                .collect(),
            labels: self
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(GhLabel::into_model)
                .collect(),
            merged_by: self.merged_by.map(GhUserLite::into_model),
            mergeable: self.mergeable,
            commits_count: self.commits,
            review_comments_count: self.review_comments,
            additions: self.additions,
            deletions: self.deletions,
            changed_files: self.changed_files,
            created_at: self.created_at,
            updated_at: self.updated_at,
            merged_at: self.merged_at,
            closed_at: self.closed_at,
            url: self.html_url,
            visibility: None,
        }
    }
}

pub(super) fn ghost_user() -> User {
    User {
        username: "ghost".to_string(),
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

#[derive(Deserialize)]
pub(super) struct GhComment {
    pub(super) id: u64,
    pub(super) body: Option<String>,
    pub(super) user: Option<GhUserLite>,
    pub(super) created_at: DateTime<Utc>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) in_reply_to_id: Option<u64>,
    pub(super) html_url: Option<String>,
}

impl GhComment {
    pub(super) fn into_model(self) -> Comment {
        Comment {
            id: self.id.to_string(),
            body: self.body.unwrap_or_default(),
            author: self
                .user
                .map(GhUserLite::into_model)
                .unwrap_or_else(ghost_user),
            created_at: self.created_at,
            updated_at: self.updated_at,
            reply_to: self.in_reply_to_id.map(|id| id.to_string()),
            url: self.html_url,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhReview {
    id: u64,
    state: String,
    body: Option<String>,
    user: Option<GhUserLite>,
    submitted_at: Option<DateTime<Utc>>,
    commit_id: Option<String>,
    html_url: Option<String>,
}

impl GhReview {
    pub(super) fn into_model(self) -> Review {
        Review {
            id: self.id.to_string(),
            state: self.state.to_lowercase(),
            body: self.body.unwrap_or_default(),
            author: self
                .user
                .map(GhUserLite::into_model)
                .unwrap_or_else(ghost_user),
            submitted_at: self.submitted_at,
            commit_sha: self.commit_id,
            url: self.html_url,
        }
    }
}

/// Change of a ref, from the repository activity.
#[derive(Deserialize)]
pub(super) struct GhActivity {
    id: u64,
    activity_type: String,
    #[serde(rename = "ref")]
    git_ref: String,
    before: Option<String>,
    after: Option<String>,
    pub(super) timestamp: DateTime<Utc>,
    actor: Option<GhUserLite>,
}

impl GhActivity {
    pub(super) fn into_event(self) -> Option<ForgeEvent> {
        if self.activity_type == "branch_deletion" {
            return None;
        }
        let branch = self.git_ref.strip_prefix("refs/heads/")?.to_string();
        // A new branch has zeros.
        let sha = |sha: Option<String>| sha.filter(|sha| sha.bytes().any(|b| b != b'0'));
        Some(ForgeEvent {
            push: Some(Push {
                branch: Some(branch),
                before: sha(self.before),
                after: sha(self.after),
                forced: Some(self.activity_type == "force_push"),
                author: self.actor.map(GhUserLite::into_model),
            }),
            ..ForgeEvent::new(
                format!("push:{}", self.id),
                EventKind::BranchPushed,
                self.timestamp,
            )
        })
    }
}

#[derive(Deserialize)]
pub(super) struct GhAsset {
    pub(super) name: String,
    pub(super) browser_download_url: String,
    pub(super) size: u64,
    pub(super) download_count: Option<u64>,
    pub(super) content_type: Option<String>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
}

impl GhAsset {
    pub(super) fn into_model(self) -> Asset {
        Asset {
            name: self.name,
            url: self.browser_download_url,
            size: self.size,
            download_count: self.download_count.unwrap_or(0),
            content_type: self.content_type,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhRelease {
    pub(super) id: Option<u64>,
    pub(super) upload_url: Option<String>,
    pub(super) tag_name: String,
    pub(super) name: Option<String>,
    pub(super) body: Option<String>,
    pub(super) draft: bool,
    pub(super) prerelease: bool,
    pub(super) target_commitish: Option<String>,
    pub(super) author: Option<GhUserLite>,
    pub(super) assets: Option<Vec<GhAsset>>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) published_at: Option<DateTime<Utc>>,
    pub(super) html_url: Option<String>,
}

impl GhRelease {
    pub(super) fn into_model(self) -> Release {
        let name = self.name.unwrap_or_else(|| self.tag_name.clone());
        Release {
            tag_name: self.tag_name,
            name,
            body: self.body.unwrap_or_default(),
            draft: self.draft,
            prerelease: self.prerelease,
            target_commitish: self.target_commitish,
            author: self.author.map(GhUserLite::into_model),
            assets: self
                .assets
                .unwrap_or_default()
                .into_iter()
                .map(GhAsset::into_model)
                .collect(),
            created_at: self.created_at,
            published_at: self.published_at,
            url: self.html_url,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhIssueSearchResp {
    pub(super) items: Vec<GhIssue>,
}

#[derive(Deserialize)]
pub(super) struct GhTextMatch {
    pub(super) fragment: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GhCodeSearchItem {
    pub(super) repository: Option<GhFoundIn>,
    pub(super) name: String,
    pub(super) path: String,
    pub(super) sha: Option<String>,
    pub(super) html_url: Option<String>,
    pub(super) text_matches: Option<Vec<GhTextMatch>>,
}

#[derive(Deserialize)]
pub(super) struct GhFoundIn {
    pub(super) full_name: String,
}

#[derive(Deserialize)]
pub(super) struct GhCodeSearchResp {
    pub(super) items: Vec<GhCodeSearchItem>,
}

#[derive(Deserialize)]
pub(super) struct GhWorkflowsResp {
    pub(super) workflows: Vec<GhWorkflow>,
}

#[derive(Deserialize)]
pub(super) struct GhWorkflow {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) path: String,
    pub(super) state: String,
    pub(super) badge_url: Option<String>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
}

impl GhWorkflow {
    pub(super) fn into_model(self) -> Workflow {
        Workflow {
            id: self.id.to_string(),
            name: self.name,
            path: self.path,
            state: self.state,
            badge_url: self.badge_url,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GhWorkflowRun {
    pub(super) id: u64,
    pub(super) workflow_id: u64,
    pub(super) name: Option<String>,
    pub(super) status: Option<String>,
    pub(super) conclusion: Option<String>,
    pub(super) head_branch: Option<String>,
    pub(super) head_sha: Option<String>,
    pub(super) run_number: Option<u64>,
    pub(super) html_url: Option<String>,
    pub(super) logs_url: Option<String>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) run_started_at: Option<DateTime<Utc>>,
}

impl GhWorkflowRun {
    pub(super) fn into_model(self) -> WorkflowRun {
        WorkflowRun {
            id: self.id.to_string(),
            workflow_id: self.workflow_id.to_string(),
            name: self.name.unwrap_or_default(),
            status: self.status.unwrap_or_default(),
            conclusion: self.conclusion,
            branch: self.head_branch,
            commit_sha: self.head_sha,
            run_number: self.run_number,
            url: self.html_url,
            logs_url: self.logs_url,
            created_at: self.created_at,
            updated_at: self.updated_at,
            started_at: self.run_started_at,
            completed_at: None,
        }
    }
}
