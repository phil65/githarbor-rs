use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::model::*;

// ---------------------------------------------------------------------------
// Private minimal Gitea / Forgejo REST v1 DTOs
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct GtUser {
    pub(super) login: String,
    pub(super) full_name: Option<String>,
    pub(super) email: Option<String>,
    pub(super) avatar_url: Option<String>,
    pub(super) description: Option<String>,
    pub(super) location: Option<String>,
    pub(super) website: Option<String>,
    pub(super) html_url: Option<String>,
    pub(super) is_admin: Option<bool>,
    pub(super) followers_count: Option<u64>,
    pub(super) following_count: Option<u64>,
    pub(super) created: Option<DateTime<Utc>>,
}

impl GtUser {
    pub(super) fn into_model(self) -> User {
        User {
            username: self.login,
            name: self.full_name.filter(|s| !s.is_empty()),
            email: self.email.filter(|s| !s.is_empty()),
            avatar_url: self.avatar_url,
            bio: self.description.filter(|s| !s.is_empty()),
            location: self.location.filter(|s| !s.is_empty()),
            company: None,
            blog: self.website.filter(|s| !s.is_empty()),
            url: self.html_url,
            is_admin: self.is_admin,
            followers: self.followers_count,
            following: self.following_count,
            public_repos: None,
            created_at: self.created,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GtRepo {
    pub(super) name: String,
    pub(super) full_name: String,
    pub(super) owner: GtUser,
    pub(super) description: Option<String>,
    pub(super) default_branch: Option<String>,
    pub(super) private: Option<bool>,
    pub(super) archived: Option<bool>,
    pub(super) fork: Option<bool>,
    pub(super) stars_count: Option<u64>,
    pub(super) forks_count: Option<u64>,
    pub(super) open_issues_count: Option<u64>,
    pub(super) open_pr_counter: Option<u64>,
    pub(super) language: Option<String>,
    pub(super) html_url: String,
    pub(super) clone_url: Option<String>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
}

impl GtRepo {
    pub(super) fn into_model(self) -> RepoInfo {
        let default_branch = self.default_branch.unwrap_or_else(|| "main".to_string());
        let edit_base_uri = format!("_edit/{default_branch}/");
        RepoInfo {
            owner: self.owner.login,
            name: self.name,
            full_name: self.full_name,
            description: self.description.filter(|s| !s.is_empty()),
            default_branch,
            private: self.private.unwrap_or(false),
            archived: self.archived.unwrap_or(false),
            fork: self.fork.unwrap_or(false),
            stars: self.stars_count.unwrap_or(0),
            forks: self.forks_count.unwrap_or(0),
            open_issues_count: self.open_issues_count.unwrap_or(0),
            language: self.language.filter(|s| !s.is_empty()),
            topics: Vec::new(),
            license: None,
            html_url: self.html_url,
            clone_url: self.clone_url,
            edit_base_uri,
            created_at: self.created_at,
            updated_at: self.updated_at,
            pushed_at: self.updated_at,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GtPayloadCommit {
    pub(super) id: String,
    pub(super) message: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    pub(super) timestamp: Option<DateTime<Utc>>,
    pub(super) author: Option<GtGitActor>,
}

#[derive(Deserialize)]
pub(super) struct GtBranch {
    pub(super) name: String,
    pub(super) protected: Option<bool>,
    pub(super) commit: GtPayloadCommit,
}

impl GtBranch {
    pub(super) fn into_model(self, default: bool) -> Branch {
        let author = self.commit.author.map(|a| User {
            username: a
                .username
                .unwrap_or_else(|| a.name.clone().unwrap_or_default()),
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
        });
        Branch {
            name: self.name,
            sha: self.commit.id,
            protected: self.protected.unwrap_or(false),
            default,
            last_commit_date: self.commit.timestamp,
            last_commit_message: self.commit.message,
            last_commit_author: author,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GtGitActor {
    pub(super) name: Option<String>,
    pub(super) email: Option<String>,
    pub(super) username: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    pub(super) date: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
pub(super) struct GtCommitInner {
    pub(super) message: String,
    pub(super) author: Option<GtGitActor>,
    pub(super) committer: Option<GtGitActor>,
}

#[derive(Deserialize)]
pub(super) struct GtShaRef {
    pub(super) sha: String,
}

#[derive(Deserialize)]
pub(super) struct GtCommitStats {
    pub(super) additions: u64,
    pub(super) deletions: u64,
    pub(super) total: u64,
}

#[derive(Deserialize)]
pub(super) struct GtCommitFile {
    pub(super) filename: String,
    pub(super) status: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GtCommit {
    pub(super) sha: String,
    pub(super) commit: GtCommitInner,
    pub(super) author: Option<GtUser>,
    pub(super) committer: Option<GtUser>,
    pub(super) parents: Option<Vec<GtShaRef>>,
    pub(super) html_url: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    pub(super) created: Option<DateTime<Utc>>,
    pub(super) stats: Option<GtCommitStats>,
    pub(super) files: Option<Vec<GtCommitFile>>,
}

impl GtCommit {
    pub(super) fn into_model(self) -> Commit {
        let created_at = self
            .created
            .or_else(|| self.commit.author.as_ref().and_then(|a| a.date));
        let author = self.author.map(GtUser::into_model).or_else(|| {
            self.commit.author.map(|a| User {
                username: a
                    .username
                    .unwrap_or_else(|| a.name.clone().unwrap_or_default()),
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
            })
        });
        let committer = self.committer.map(GtUser::into_model).or_else(|| {
            self.commit.committer.map(|a| User {
                username: a
                    .username
                    .unwrap_or_else(|| a.name.clone().unwrap_or_default()),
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
            })
        });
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
            verified: false,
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
pub(super) struct GtCompare {
    pub(super) total_commits: Option<u64>,
    pub(super) commits: Option<Vec<GtCommit>>,
    pub(super) files: Option<Vec<GtCompareFile>>,
}

#[derive(Deserialize)]
pub(super) struct GtCompareFile {
    pub(super) filename: String,
    pub(super) status: Option<String>,
    pub(super) additions: Option<u64>,
    pub(super) deletions: Option<u64>,
    pub(super) patch: Option<String>,
}

impl GtCompareFile {
    pub(super) fn into_model(self) -> DiffFile {
        DiffFile {
            path: self.filename,
            status: self.status.unwrap_or_else(|| "modified".to_string()),
            additions: self.additions.unwrap_or(0),
            deletions: self.deletions.unwrap_or(0),
            patch: self.patch,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GtTagCommit {
    pub(super) sha: String,
    pub(super) created: Option<DateTime<Utc>>,
    pub(super) url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GtTag {
    pub(super) name: String,
    pub(super) message: Option<String>,
    pub(super) commit: GtTagCommit,
}

impl GtTag {
    pub(super) fn into_model(self) -> Tag {
        Tag {
            name: self.name,
            sha: self.commit.sha,
            message: self.message.filter(|s| !s.is_empty()),
            created_at: self.commit.created,
            author: None,
            url: self.commit.url,
            verified: false,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GtContentFile {
    pub(super) path: String,
    pub(super) sha: String,
    pub(super) size: Option<u64>,
    pub(super) encoding: Option<String>,
    pub(super) content: Option<String>,
    pub(super) download_url: Option<String>,
}

/// What is at a path.
#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum GtContents {
    File(GtShaRef),
    Directory(#[allow(dead_code)] Vec<serde::de::IgnoredAny>),
}

/// Answer to a change of several files.
#[derive(Deserialize)]
pub(super) struct GtFilesResponse {
    pub(super) commit: GtFileCommit,
}

#[derive(Deserialize)]
pub(super) struct GtFileCommit {
    pub(super) sha: String,
    pub(super) parents: Option<Vec<GtShaRef>>,
    pub(super) html_url: Option<String>,
    #[serde(flatten)]
    pub(super) commit: GtCommitInner,
}

impl GtFileCommit {
    pub(super) fn into_model(self) -> Commit {
        GtCommit {
            sha: self.sha,
            commit: self.commit,
            author: None,
            committer: None,
            parents: self.parents,
            html_url: self.html_url,
            created: None,
            stats: None,
            files: None,
        }
        .into_model()
    }
}

#[derive(Deserialize)]
pub(super) struct GtContentEntry {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) sha: String,
    pub(super) size: Option<u64>,
    #[serde(rename = "type")]
    pub(super) kind: String,
    pub(super) download_url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GtGitTreeResp {
    pub(super) tree: Option<Vec<GtGitTreeEntry>>,
    #[serde(default)]
    pub(super) truncated: bool,
    pub(super) total_count: Option<usize>,
}

#[derive(Deserialize)]
pub(super) struct GtGitTreeEntry {
    pub(super) path: String,
    pub(super) sha: String,
    pub(super) mode: Option<String>,
    pub(super) size: Option<u64>,
    #[serde(rename = "type")]
    pub(super) kind: String,
}

#[derive(Deserialize)]
pub(super) struct GtLabel {
    #[serde(default)]
    pub(super) id: Option<u64>,
    pub(super) name: String,
    pub(super) color: Option<String>,
    pub(super) description: Option<String>,
    pub(super) url: Option<String>,
}

impl GtLabel {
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
pub(super) struct GtMilestone {
    pub(super) title: String,
}

#[derive(Deserialize)]
pub(super) struct GtIssue {
    pub(super) number: u64,
    pub(super) title: String,
    pub(super) body: Option<String>,
    pub(super) state: String,
    pub(super) user: Option<GtUser>,
    pub(super) assignees: Option<Vec<GtUser>>,
    pub(super) labels: Option<Vec<GtLabel>>,
    pub(super) milestone: Option<GtMilestone>,
    pub(super) comments: Option<u64>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) closed_at: Option<DateTime<Utc>>,
    pub(super) html_url: Option<String>,
}

impl GtIssue {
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
            author: self.user.map(GtUser::into_model),
            assignees: self
                .assignees
                .unwrap_or_default()
                .into_iter()
                .map(GtUser::into_model)
                .collect(),
            labels: self
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(GtLabel::into_model)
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
pub(super) struct GtPrRepo {
    pub(super) full_name: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GtPrBranch {
    #[serde(rename = "ref")]
    pub(super) git_ref: String,
    pub(super) sha: Option<String>,
    /// `null` once the fork a pull request came from has been deleted.
    pub(super) repo: Option<GtPrRepo>,
}

#[derive(Deserialize)]
pub(super) struct GtPullRequest {
    pub(super) number: u64,
    pub(super) title: String,
    pub(super) body: Option<String>,
    pub(super) state: String,
    pub(super) draft: Option<bool>,
    pub(super) head: GtPrBranch,
    pub(super) base: GtPrBranch,
    pub(super) user: Option<GtUser>,
    pub(super) assignees: Option<Vec<GtUser>>,
    pub(super) labels: Option<Vec<GtLabel>>,
    pub(super) merged_by: Option<GtUser>,
    pub(super) mergeable: Option<bool>,
    pub(super) merged: Option<bool>,
    pub(super) comments: Option<u64>,
    pub(super) additions: Option<u64>,
    pub(super) deletions: Option<u64>,
    pub(super) changed_files: Option<u64>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) merged_at: Option<DateTime<Utc>>,
    pub(super) closed_at: Option<DateTime<Utc>>,
    pub(super) html_url: Option<String>,
}

impl GtPullRequest {
    pub(super) fn into_model(self) -> PullRequest {
        let state = if self.merged.unwrap_or(false) || self.merged_at.is_some() {
            PullRequestState::Merged
        } else if self.state.eq_ignore_ascii_case("closed") {
            PullRequestState::Closed
        } else {
            PullRequestState::Open
        };
        let head_repo = self.head.repo.and_then(|r| r.full_name);
        // A missing head repository next to a known base repository is a deleted fork.
        let from_fork = self.base.repo.and_then(|r| r.full_name).map(|base| {
            head_repo
                .as_deref()
                .is_none_or(|head| !head.eq_ignore_ascii_case(&base))
        });
        PullRequest {
            number: self.number,
            title: self.title,
            body: self.body.unwrap_or_default(),
            state,
            draft: self.draft.unwrap_or(false),
            source_branch: self.head.git_ref,
            target_branch: self.base.git_ref,
            head_sha: self.head.sha.filter(|s| !s.is_empty()),
            head_repo,
            from_fork,
            author: self.user.map(GtUser::into_model),
            assignees: self
                .assignees
                .unwrap_or_default()
                .into_iter()
                .map(GtUser::into_model)
                .collect(),
            labels: self
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(GtLabel::into_model)
                .collect(),
            merged_by: self.merged_by.map(GtUser::into_model),
            mergeable: self.mergeable,
            commits_count: None,
            review_comments_count: self.comments,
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
pub(super) struct GtOrg {
    pub(super) username: Option<String>,
    pub(super) name: Option<String>,
    pub(super) full_name: Option<String>,
    pub(super) email: Option<String>,
    pub(super) avatar_url: Option<String>,
    pub(super) description: Option<String>,
    pub(super) location: Option<String>,
    pub(super) website: Option<String>,
}

impl GtOrg {
    pub(super) fn into_user(self, fallback_name: &str) -> User {
        User {
            username: self
                .username
                .or(self.name)
                .unwrap_or_else(|| fallback_name.to_string()),
            name: self.full_name.filter(|s| !s.is_empty()),
            email: self.email.filter(|s| !s.is_empty()),
            avatar_url: self.avatar_url.filter(|s| !s.is_empty()),
            bio: self.description.filter(|s| !s.is_empty()),
            location: self.location.filter(|s| !s.is_empty()),
            company: None,
            blog: self.website.filter(|s| !s.is_empty()),
            url: None,
            is_admin: None,
            followers: None,
            following: None,
            public_repos: None,
            created_at: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GtComment {
    pub(super) id: u64,
    pub(super) body: Option<String>,
    pub(super) user: Option<GtUser>,
    pub(super) created_at: DateTime<Utc>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) html_url: Option<String>,
}

impl GtComment {
    pub(super) fn into_model(self) -> Comment {
        Comment {
            id: self.id.to_string(),
            body: self.body.unwrap_or_default(),
            author: self.user.map(GtUser::into_model).unwrap_or_else(ghost_user),
            created_at: self.created_at,
            updated_at: self.updated_at,
            reply_to: None,
            url: self.html_url,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GtReview {
    id: u64,
    state: String,
    body: Option<String>,
    user: Option<GtUser>,
    #[serde(default)]
    dismissed: bool,
    submitted_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    commit_id: Option<String>,
    html_url: Option<String>,
}

impl GtReview {
    /// `None` for what is no submitted review: a draft, or somebody was asked for one. Dismissing
    /// moves the time that says when it was submitted, so dismissed ones are left out too.
    pub(super) fn into_model(self) -> Option<Review> {
        let state = match self.state.as_str() {
            "APPROVED" => "approved",
            "REQUEST_CHANGES" => "changes_requested",
            "COMMENT" => "commented",
            _ => return None,
        };
        (!self.dismissed).then(|| Review {
            id: self.id.to_string(),
            state: state.to_string(),
            body: self.body.unwrap_or_default(),
            author: self.user.map(GtUser::into_model).unwrap_or_else(ghost_user),
            // `submitted_at` is when it was started.
            submitted_at: self.submitted_at.max(self.updated_at),
            commit_sha: self.commit_id.filter(|sha| !sha.is_empty()),
            url: self.html_url,
        })
    }
}

#[derive(Deserialize)]
pub(super) struct GtAsset {
    pub(super) name: String,
    pub(super) browser_download_url: String,
    pub(super) size: u64,
    pub(super) download_count: Option<u64>,
    pub(super) created_at: Option<DateTime<Utc>>,
}

impl GtAsset {
    pub(super) fn into_model(self) -> Asset {
        Asset {
            name: self.name,
            url: self.browser_download_url,
            size: self.size,
            download_count: self.download_count.unwrap_or(0),
            content_type: None,
            created_at: self.created_at,
            updated_at: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GtRelease {
    pub(super) id: Option<u64>,
    pub(super) tag_name: String,
    pub(super) name: Option<String>,
    pub(super) body: Option<String>,
    pub(super) draft: bool,
    pub(super) prerelease: bool,
    pub(super) target_commitish: Option<String>,
    pub(super) author: Option<GtUser>,
    pub(super) assets: Option<Vec<GtAsset>>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) published_at: Option<DateTime<Utc>>,
    pub(super) html_url: Option<String>,
}

impl GtRelease {
    pub(super) fn into_model(self) -> Release {
        let name = self.name.unwrap_or_else(|| self.tag_name.clone());
        Release {
            tag_name: self.tag_name,
            name,
            body: self.body.unwrap_or_default(),
            draft: self.draft,
            prerelease: self.prerelease,
            target_commitish: self.target_commitish,
            author: self.author.map(GtUser::into_model),
            assets: self
                .assets
                .unwrap_or_default()
                .into_iter()
                .map(GtAsset::into_model)
                .collect(),
            created_at: self.created_at,
            published_at: self.published_at,
            url: self.html_url,
        }
    }
}

/// A page of runs or tasks.
#[derive(Deserialize)]
pub(super) struct GtActions<T> {
    pub(super) total_count: Option<usize>,
    pub(super) workflow_runs: Option<Vec<T>>,
}

/// A job taken by a runner. Each attempt is a new one.
#[derive(Deserialize)]
pub(super) struct GtTask {
    pub(super) run_number: Option<u64>,
    /// Web page of the run.
    #[serde(default)]
    pub(super) url: String,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
}

/// A CI run. Gitea copies GitHub's names, Forgejo has its own (the aliases).
#[derive(Deserialize)]
pub(super) struct GtWorkflowRun {
    id: u64,
    /// Gitea: `ci.yml@refs/heads/main`.
    path: Option<String>,
    /// Forgejo: `ci.yml`.
    workflow_id: Option<String>,
    #[serde(alias = "title")]
    display_title: Option<String>,
    #[serde(default)]
    status: String,
    conclusion: Option<String>,
    #[serde(alias = "prettyref")]
    head_branch: Option<String>,
    #[serde(alias = "commit_sha")]
    head_sha: Option<String>,
    #[serde(alias = "index_in_repo")]
    run_number: Option<u64>,
    html_url: Option<String>,
    #[serde(
        default,
        alias = "created",
        deserialize_with = "crate::http::deserialize_opt_datetime"
    )]
    created_at: Option<DateTime<Utc>>,
    #[serde(
        default,
        alias = "updated",
        deserialize_with = "crate::http::deserialize_opt_datetime"
    )]
    updated_at: Option<DateTime<Utc>>,
    #[serde(
        default,
        alias = "started",
        deserialize_with = "crate::http::deserialize_opt_datetime"
    )]
    started_at: Option<DateTime<Utc>>,
    #[serde(
        default,
        alias = "stopped",
        deserialize_with = "crate::http::deserialize_opt_datetime"
    )]
    completed_at: Option<DateTime<Utc>>,
}

impl GtWorkflowRun {
    pub(super) fn into_model(self) -> WorkflowRun {
        // "Not yet" is year 1 or 1970.
        let real = |at: Option<DateTime<Utc>>| at.filter(|at| at.timestamp() > 86_400);
        let workflow_id = self
            .workflow_id
            .or_else(|| {
                let path = self.path?;
                Some(path.split('@').next().unwrap_or_default().to_string())
            })
            .unwrap_or_default();
        let mut run = WorkflowRun {
            id: self.id.to_string(),
            name: self
                .display_title
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| workflow_id.clone()),
            workflow_id,
            status: self.status,
            conclusion: self.conclusion.filter(|c| !c.is_empty()),
            branch: self.head_branch,
            commit_sha: self.head_sha,
            run_number: self.run_number,
            url: self.html_url,
            logs_url: None,
            created_at: real(self.created_at),
            updated_at: real(self.updated_at),
            started_at: real(self.started_at),
            completed_at: real(self.completed_at),
        };
        // Forgejo has the outcome in the status.
        if run.conclusion.is_none() && run.is_finished() && run.status != "completed" {
            run.conclusion = Some(run.status.clone());
        }
        run
    }
}
