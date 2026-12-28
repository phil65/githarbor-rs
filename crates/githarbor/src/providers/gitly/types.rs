use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::model::*;

// ---------------------------------------------------------------------------
// Private minimal Gitly REST v1 DTOs (gitlylabs/gitly at the commit in .repodeck.toml)
// ---------------------------------------------------------------------------

pub(super) fn unix_to_datetime(ts: i64) -> Option<DateTime<Utc>> {
    (ts > 0).then(|| DateTime::from_timestamp(ts, 0)).flatten()
}

pub(super) fn user_from_username(username: String, web_base_url: &str) -> User {
    let url = (!username.is_empty()).then(|| format!("{web_base_url}/{username}"));
    User {
        username,
        name: None,
        email: None,
        avatar_url: None,
        bio: None,
        location: None,
        company: None,
        blog: None,
        url,
        is_admin: None,
        followers: None,
        following: None,
        public_repos: None,
        created_at: None,
    }
}

#[derive(Deserialize)]
pub(super) struct GitlyUser {
    pub(super) username: String,
    #[serde(default)]
    pub(super) full_name: String,
    #[serde(default)]
    pub(super) avatar: String,
}

impl GitlyUser {
    pub(super) fn into_model(self, web_base_url: &str) -> User {
        let url = (!self.username.is_empty()).then(|| format!("{web_base_url}/{}", self.username));
        let avatar_url = (!self.avatar.is_empty()).then(|| {
            if self.avatar.starts_with("http://") || self.avatar.starts_with("https://") {
                self.avatar
            } else {
                format!("{web_base_url}/{}", self.avatar.trim_start_matches('/'))
            }
        });
        User {
            username: self.username,
            name: (!self.full_name.is_empty()).then_some(self.full_name),
            email: None,
            avatar_url,
            bio: None,
            location: None,
            company: None,
            blog: None,
            url,
            is_admin: None,
            followers: None,
            following: None,
            public_repos: None,
            created_at: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GitlyRepo {
    pub(super) name: String,
    #[serde(default)]
    pub(super) full_name: String,
    #[serde(default)]
    pub(super) user_name: String,
    #[serde(default)]
    pub(super) description: String,
    #[serde(default)]
    pub(super) default_branch: Option<String>,
    #[serde(default)]
    pub(super) is_public: bool,
    #[serde(default)]
    pub(super) stars: u64,
    #[serde(default)]
    pub(super) open_issues: u64,
    #[serde(default)]
    pub(super) created_at: i64,
    #[serde(default)]
    pub(super) forked_from_id: i64,
    #[serde(default)]
    pub(super) forks_count: u64,
    #[serde(default)]
    pub(super) http_url: String,
}

impl GitlyRepo {
    pub(super) fn into_model(self, web_base_url: &str, fallback_owner: &str) -> RepoInfo {
        let owner = if self.user_name.is_empty() {
            fallback_owner.to_string()
        } else {
            self.user_name
        };
        let full_name = if self.full_name.is_empty() {
            format!("{owner}/{}", self.name)
        } else {
            self.full_name
        };
        let default_branch = self
            .default_branch
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "main".to_string());
        let html_url = format!("{web_base_url}/{full_name}");
        let clone_url = (!self.http_url.is_empty()).then_some(self.http_url);
        let edit_base_uri = format!("blob/{default_branch}/");
        RepoInfo {
            owner,
            name: self.name,
            full_name,
            description: (!self.description.is_empty()).then_some(self.description),
            default_branch,
            private: !self.is_public,
            archived: false,
            fork: self.forked_from_id > 0,
            stars: self.stars,
            forks: self.forks_count,
            open_issues_count: self.open_issues,
            language: None,
            topics: Vec::new(),
            license: None,
            html_url,
            clone_url,
            edit_base_uri,
            created_at: unix_to_datetime(self.created_at),
            updated_at: None,
            pushed_at: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GitlyBranch {
    pub(super) name: String,
    #[serde(default)]
    pub(super) hash: String,
    #[serde(default)]
    pub(super) author: String,
    #[serde(default)]
    pub(super) updated_at: i64,
    #[serde(default)]
    pub(super) is_default: bool,
    #[serde(default)]
    pub(super) is_protected: bool,
}

impl GitlyBranch {
    pub(super) fn into_model(self, web_base_url: &str) -> Branch {
        let last_commit_author =
            (!self.author.is_empty()).then(|| user_from_username(self.author, web_base_url));
        Branch {
            name: self.name,
            sha: self.hash,
            protected: self.is_protected,
            default: self.is_default,
            last_commit_date: unix_to_datetime(self.updated_at),
            last_commit_message: None,
            last_commit_author,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GitlyLabel {
    pub(super) id: u64,
    pub(super) name: String,
    #[serde(default)]
    pub(super) color: String,
}

impl GitlyLabel {
    pub(super) fn into_model(self) -> Label {
        Label {
            name: self.name,
            color: self.color.trim_start_matches('#').to_string(),
            description: String::new(),
            url: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GitlyIssue {
    pub(super) id: u64,
    #[serde(default)]
    pub(super) number: u64,
    pub(super) title: String,
    #[serde(default)]
    pub(super) body: String,
    #[serde(default)]
    pub(super) author: String,
    #[serde(default)]
    pub(super) status: String,
    #[serde(default)]
    pub(super) assignees: Vec<String>,
    #[serde(default)]
    pub(super) labels: Vec<String>,
    #[serde(default)]
    pub(super) comments_count: u64,
    #[serde(default)]
    pub(super) created_at: i64,
}

impl GitlyIssue {
    pub(super) fn into_model(self, web_base_url: &str, owner: &str, repo: &str) -> Issue {
        let number = if self.number > 0 {
            self.number
        } else {
            self.id
        };
        let state = if self.status.eq_ignore_ascii_case("closed") {
            IssueState::Closed
        } else {
            IssueState::Open
        };
        Issue {
            number,
            title: self.title,
            body: self.body,
            state,
            author: (!self.author.is_empty())
                .then(|| user_from_username(self.author, web_base_url)),
            assignees: self
                .assignees
                .into_iter()
                .filter(|u| !u.is_empty())
                .map(|u| user_from_username(u, web_base_url))
                .collect(),
            labels: self
                .labels
                .into_iter()
                .map(|name| Label {
                    name,
                    color: String::new(),
                    description: String::new(),
                    url: None,
                })
                .collect(),
            milestone: None,
            comments_count: self.comments_count,
            created_at: unix_to_datetime(self.created_at),
            updated_at: None,
            closed_at: None,
            url: Some(format!("{web_base_url}/{owner}/{repo}/issue/{number}")),
            visibility: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GitlyPull {
    pub(super) id: u64,
    pub(super) title: String,
    #[serde(default)]
    pub(super) description: String,
    #[serde(default)]
    pub(super) head_branch: String,
    #[serde(default)]
    pub(super) base_branch: String,
    #[serde(default)]
    pub(super) author: String,
    #[serde(default)]
    pub(super) status: String,
    #[serde(default)]
    pub(super) created_at: i64,
    #[serde(default)]
    pub(super) merged_at: i64,
}

impl GitlyPull {
    pub(super) fn into_model(self, web_base_url: &str, owner: &str, repo: &str) -> PullRequest {
        let state = match self.status.to_ascii_lowercase().as_str() {
            "merged" => PullRequestState::Merged,
            "closed" => PullRequestState::Closed,
            _ => PullRequestState::Open,
        };
        let merged_at = unix_to_datetime(self.merged_at);
        PullRequest {
            number: self.id,
            title: self.title,
            body: self.description,
            state,
            draft: false,
            source_branch: self.head_branch,
            target_branch: self.base_branch,
            head_sha: None,
            head_repo: None,
            from_fork: None,
            author: (!self.author.is_empty())
                .then(|| user_from_username(self.author, web_base_url)),
            assignees: Vec::new(),
            labels: Vec::new(),
            merged_by: None,
            mergeable: None,
            commits_count: None,
            review_comments_count: None,
            additions: None,
            deletions: None,
            changed_files: None,
            created_at: unix_to_datetime(self.created_at),
            updated_at: None,
            merged_at,
            closed_at: None,
            url: Some(format!("{web_base_url}/{owner}/{repo}/pull/{}", self.id)),
            visibility: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GitlyComment {
    pub(super) id: u64,
    #[serde(default)]
    pub(super) author: String,
    #[serde(default)]
    pub(super) text: String,
    #[serde(default)]
    pub(super) created_at: i64,
}

impl GitlyComment {
    pub(super) fn into_model(self, web_base_url: &str) -> Comment {
        Comment {
            id: self.id.to_string(),
            body: self.text,
            author: user_from_username(self.author, web_base_url),
            created_at: unix_to_datetime(self.created_at).unwrap_or_else(Utc::now),
            updated_at: None,
            reply_to: None,
            url: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GitlyMilestone {
    pub(super) id: u64,
    pub(super) title: String,
    #[serde(default)]
    pub(super) description: String,
    #[serde(default)]
    pub(super) due_date: i64,
    #[serde(default)]
    pub(super) is_closed: bool,
}

impl GitlyMilestone {
    pub(super) fn into_model(self, web_base_url: &str, owner: &str, repo: &str) -> Milestone {
        Milestone {
            number: self.id,
            title: self.title,
            description: self.description,
            state: if self.is_closed {
                "closed".to_string()
            } else {
                "open".to_string()
            },
            open_issues: None,
            closed_issues: None,
            due_on: unix_to_datetime(self.due_date),
            url: Some(format!(
                "{web_base_url}/{owner}/{repo}/milestone/{}",
                self.id
            )),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GitlyApproval {
    pub(super) user_id: u64,
    pub(super) username: String,
    #[serde(default)]
    pub(super) created_at: i64,
}

#[derive(Deserialize)]
pub(super) struct GitlyApprovalStatus {
    #[serde(default)]
    pub(super) approved_by: Vec<GitlyApproval>,
}
