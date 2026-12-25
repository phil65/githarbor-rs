use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::events::{EventKind, ForgeEvent};
use crate::model::*;

// ---------------------------------------------------------------------------
// Private minimal GitLab REST v4 DTOs
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct GlNamespace {
    pub(super) full_path: String,
}

#[derive(Deserialize)]
pub(super) struct GlProject {
    pub(super) path_with_namespace: String,
    pub(super) namespace: Option<GlNamespace>,
    pub(super) description: Option<String>,
    pub(super) default_branch: Option<String>,
    pub(super) visibility: Option<String>,
    pub(super) archived: Option<bool>,
    pub(super) forked_from_project: Option<serde_json::Value>,
    pub(super) star_count: Option<u64>,
    pub(super) forks_count: Option<u64>,
    pub(super) open_issues_count: Option<u64>,
    pub(super) topics: Option<Vec<String>>,
    pub(super) web_url: String,
    pub(super) http_url_to_repo: Option<String>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) last_activity_at: Option<DateTime<Utc>>,
}

impl GlProject {
    pub(super) fn into_model(self) -> RepoInfo {
        let default_branch = self.default_branch.unwrap_or_else(|| "main".to_string());
        let owner = self.namespace.map(|n| n.full_path).unwrap_or_else(|| {
            self.path_with_namespace
                .rsplit_once('/')
                .map(|(o, _)| o.to_string())
                .unwrap_or_default()
        });
        // Not the `name` of the API: that is a display name, which no URL contains.
        let name = match self.path_with_namespace.rsplit_once('/') {
            Some((_, path)) => path.to_string(),
            None => self.path_with_namespace.clone(),
        };
        let edit_base_uri = format!("-/edit/{default_branch}/");
        RepoInfo {
            owner,
            name,
            full_name: self.path_with_namespace,
            description: self.description,
            default_branch,
            private: self.visibility.as_deref() == Some("private"),
            archived: self.archived.unwrap_or(false),
            fork: self.forked_from_project.is_some(),
            stars: self.star_count.unwrap_or(0),
            forks: self.forks_count.unwrap_or(0),
            open_issues_count: self.open_issues_count.unwrap_or(0),
            language: None,
            topics: self.topics.unwrap_or_default(),
            license: None,
            html_url: self.web_url,
            clone_url: self.http_url_to_repo,
            edit_base_uri,
            created_at: self.created_at,
            updated_at: self.last_activity_at,
            pushed_at: self.last_activity_at,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GlUser {
    pub(super) id: Option<u64>,
    pub(super) username: String,
    pub(super) name: Option<String>,
    pub(super) email: Option<String>,
    pub(super) avatar_url: Option<String>,
    pub(super) bio: Option<String>,
    pub(super) location: Option<String>,
    pub(super) organization: Option<String>,
    pub(super) website_url: Option<String>,
    pub(super) web_url: Option<String>,
    pub(super) is_admin: Option<bool>,
    pub(super) followers: Option<u64>,
    pub(super) following: Option<u64>,
    pub(super) created_at: Option<DateTime<Utc>>,
}

impl GlUser {
    pub(super) fn into_model(self) -> User {
        User {
            username: self.username,
            name: self.name,
            email: self.email,
            avatar_url: self.avatar_url,
            bio: self.bio,
            location: self.location,
            company: self.organization,
            blog: self.website_url.filter(|s| !s.is_empty()),
            url: self.web_url,
            is_admin: self.is_admin,
            followers: self.followers,
            following: self.following,
            public_repos: None,
            created_at: self.created_at,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GlGroup {
    pub(super) id: Option<u64>,
    pub(super) full_path: String,
    pub(super) name: Option<String>,
    pub(super) avatar_url: Option<String>,
    pub(super) description: Option<String>,
    pub(super) web_url: Option<String>,
    pub(super) created_at: Option<DateTime<Utc>>,
}

impl GlGroup {
    pub(super) fn into_user(self) -> User {
        User {
            username: self.full_path,
            name: self.name,
            email: None,
            avatar_url: self.avatar_url,
            bio: self.description,
            location: None,
            company: None,
            blog: None,
            url: self.web_url,
            is_admin: None,
            followers: None,
            following: None,
            public_repos: None,
            created_at: self.created_at,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GlContributor {
    pub(super) name: String,
    pub(super) email: Option<String>,
}

impl GlContributor {
    pub(super) fn into_model(self) -> User {
        User {
            username: self.name.clone(),
            name: Some(self.name),
            email: self.email,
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
}

#[derive(Deserialize)]
pub(super) struct GlCommitStats {
    pub(super) additions: u64,
    pub(super) deletions: u64,
    pub(super) total: u64,
}

#[derive(Deserialize)]
pub(super) struct GlCommit {
    pub(super) id: String,
    pub(super) message: Option<String>,
    pub(super) title: Option<String>,
    pub(super) author_name: Option<String>,
    pub(super) author_email: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    pub(super) authored_date: Option<DateTime<Utc>>,
    pub(super) committer_name: Option<String>,
    pub(super) committer_email: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) parent_ids: Option<Vec<String>>,
    pub(super) web_url: Option<String>,
    pub(super) stats: Option<GlCommitStats>,
}

impl GlCommit {
    pub(super) fn into_model(self) -> Commit {
        let author = self.author_name.map(|name| User {
            username: name.clone(),
            name: Some(name),
            email: self.author_email,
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
        let committer = self.committer_name.map(|name| User {
            username: name.clone(),
            name: Some(name),
            email: self.committer_email,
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
        Commit {
            sha: self.id,
            message: self.message.or(self.title).unwrap_or_default(),
            author,
            committer,
            created_at: self.authored_date.or(self.created_at),
            parents: self.parent_ids.unwrap_or_default(),
            url: self.web_url,
            verified: false,
            stats: self.stats.map(|s| CommitStats {
                additions: s.additions,
                deletions: s.deletions,
                total: s.total,
            }),
            files_changed: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GlBranch {
    pub(super) name: String,
    pub(super) protected: Option<bool>,
    pub(super) default: Option<bool>,
    pub(super) commit: GlCommit,
}

impl GlBranch {
    pub(super) fn into_model(self) -> Branch {
        let c = self.commit.into_model();
        Branch {
            name: self.name,
            sha: c.sha,
            protected: self.protected.unwrap_or(false),
            default: self.default.unwrap_or(false),
            last_commit_date: c.created_at,
            last_commit_message: Some(c.message),
            last_commit_author: c.author,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GlCompare {
    pub(super) commits: Vec<GlCommit>,
    pub(super) diffs: Vec<GlDiff>,
}

#[derive(Deserialize)]
pub(super) struct GlDiff {
    pub(super) old_path: Option<String>,
    pub(super) new_path: String,
    pub(super) diff: Option<String>,
    pub(super) new_file: Option<bool>,
    pub(super) deleted_file: Option<bool>,
    pub(super) renamed_file: Option<bool>,
    /// The diff is left out because of its size (since GitLab 18.4).
    pub(super) collapsed: Option<bool>,
    pub(super) too_large: Option<bool>,
}

impl GlDiff {
    /// Older versions do not say so, and only leave the diff empty.
    pub(super) fn is_left_out(&self) -> bool {
        if self.collapsed.is_some() || self.too_large.is_some() {
            return self.collapsed == Some(true) || self.too_large == Some(true);
        }
        self.renamed_file != Some(true) && self.diff.as_ref().is_some_and(String::is_empty)
    }

    pub(super) fn status(&self) -> &'static str {
        if self.new_file.unwrap_or(false) {
            "added"
        } else if self.deleted_file.unwrap_or(false) {
            "removed"
        } else if self.renamed_file.unwrap_or(false) {
            "renamed"
        } else {
            "modified"
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GlTag {
    pub(super) name: String,
    pub(super) message: Option<String>,
    pub(super) commit: GlCommit,
}

impl GlTag {
    pub(super) fn into_model(self) -> Tag {
        let c = self.commit.into_model();
        Tag {
            name: self.name,
            sha: c.sha,
            message: self.message,
            created_at: c.created_at,
            author: c.author,
            url: c.url,
            verified: false,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GlRepoFile {
    pub(super) file_path: String,
    pub(super) blob_id: Option<String>,
    pub(super) last_commit_id: Option<String>,
    pub(super) size: Option<u64>,
    pub(super) content: String,
}

#[derive(Deserialize)]
pub(super) struct GlTreeEntry {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) path: String,
    pub(super) mode: Option<String>,
    #[serde(rename = "type")]
    pub(super) kind: String,
}

#[derive(Deserialize)]
pub(super) struct GlMilestone {
    pub(super) title: String,
}

#[derive(Deserialize)]
pub(super) struct GlIssue {
    pub(super) iid: u64,
    pub(super) title: String,
    pub(super) description: Option<String>,
    pub(super) state: String,
    pub(super) author: Option<GlUser>,
    pub(super) assignees: Option<Vec<GlUser>>,
    pub(super) labels: Option<Vec<String>>,
    pub(super) milestone: Option<GlMilestone>,
    pub(super) user_notes_count: Option<u64>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) closed_at: Option<DateTime<Utc>>,
    pub(super) web_url: Option<String>,
    pub(super) confidential: Option<bool>,
}

/// GitLab shows a confidential issue only to its author, assignees, and project members.
pub(super) fn issue_visibility(confidential: Option<bool>) -> Option<Visibility> {
    confidential.map(|confidential| {
        if confidential {
            Visibility::Private
        } else {
            Visibility::Public
        }
    })
}

impl GlIssue {
    pub(super) fn into_model(self) -> Issue {
        let state = if self.state.eq_ignore_ascii_case("closed") {
            IssueState::Closed
        } else {
            IssueState::Open
        };
        Issue {
            number: self.iid,
            title: self.title,
            body: self.description.unwrap_or_default(),
            state,
            author: self.author.map(GlUser::into_model),
            assignees: self
                .assignees
                .unwrap_or_default()
                .into_iter()
                .map(GlUser::into_model)
                .collect(),
            labels: self
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(|name| Label {
                    name,
                    color: String::new(),
                    description: String::new(),
                    url: None,
                })
                .collect(),
            milestone: self.milestone.map(|m| m.title),
            comments_count: self.user_notes_count.unwrap_or(0),
            created_at: self.created_at,
            updated_at: self.updated_at,
            closed_at: self.closed_at,
            url: self.web_url,
            visibility: issue_visibility(self.confidential),
        }
    }
}

#[derive(Deserialize, Default)]
pub(super) struct GlDiffRefs {
    pub(super) base_sha: Option<String>,
    pub(super) start_sha: Option<String>,
    pub(super) head_sha: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GlMergeRequest {
    pub(super) iid: u64,
    pub(super) title: String,
    pub(super) description: Option<String>,
    pub(super) state: String,
    pub(super) draft: Option<bool>,
    pub(super) work_in_progress: Option<bool>,
    pub(super) source_branch: String,
    pub(super) target_branch: String,
    pub(super) sha: Option<String>,
    /// `null` once the source fork has been deleted.
    pub(super) source_project_id: Option<u64>,
    pub(super) target_project_id: Option<u64>,
    pub(super) author: Option<GlUser>,
    pub(super) assignees: Option<Vec<GlUser>>,
    pub(super) labels: Option<Vec<String>>,
    /// Who merged it, or who set it to merge automatically: the successor of `merged_by`.
    pub(super) merge_user: Option<GlUser>,
    /// Deprecated, for old servers.
    pub(super) merged_by: Option<GlUser>,
    pub(super) merge_status: Option<String>,
    pub(super) user_notes_count: Option<u64>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) merged_at: Option<DateTime<Utc>>,
    pub(super) closed_at: Option<DateTime<Utc>>,
    pub(super) web_url: Option<String>,
    pub(super) diff_refs: Option<GlDiffRefs>,
}

impl GlMergeRequest {
    /// Head commit of the diff, which may be older than `sha` right after a push.
    pub(super) fn diff_head(&self) -> Option<&str> {
        self.diff_refs.as_ref()?.head_sha.as_deref()
    }

    pub(super) fn into_model(self) -> PullRequest {
        let diff_head = self.diff_head().map(str::to_string);
        let state = match self.state.to_ascii_lowercase().as_str() {
            "merged" => PullRequestState::Merged,
            "closed" => PullRequestState::Closed,
            _ => PullRequestState::Open,
        };
        let mergeable = match self.merge_status.as_deref() {
            Some("can_be_merged") => Some(true),
            Some("cannot_be_merged" | "cannot_be_merged_recheck") => Some(false),
            _ => None,
        };
        PullRequest {
            number: self.iid,
            title: self.title,
            body: self.description.unwrap_or_default(),
            state,
            draft: self.draft.or(self.work_in_progress).unwrap_or(false),
            source_branch: self.source_branch,
            target_branch: self.target_branch,
            head_sha: diff_head.or(self.sha),
            // GitLab names the source project by id only.
            head_repo: None,
            from_fork: self
                .target_project_id
                .map(|target| self.source_project_id != Some(target)),
            author: self.author.map(GlUser::into_model),
            assignees: self
                .assignees
                .unwrap_or_default()
                .into_iter()
                .map(GlUser::into_model)
                .collect(),
            labels: self
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(|name| Label {
                    name,
                    color: String::new(),
                    description: String::new(),
                    url: None,
                })
                .collect(),
            merged_by: self
                .merge_user
                .or(self.merged_by)
                .filter(|_| state == PullRequestState::Merged)
                .map(GlUser::into_model),
            mergeable,
            commits_count: None,
            review_comments_count: self.user_notes_count,
            additions: None,
            deletions: None,
            changed_files: None,
            created_at: self.created_at,
            updated_at: self.updated_at,
            merged_at: self.merged_at,
            closed_at: self.closed_at,
            url: self.web_url,
            visibility: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GlNote {
    pub(super) id: u64,
    pub(super) body: String,
    /// Written by GitLab about a change, such as "added 3 commits".
    #[serde(default)]
    pub(super) system: bool,
    pub(super) author: GlUser,
    pub(super) created_at: DateTime<Utc>,
    pub(super) updated_at: Option<DateTime<Utc>>,
}

impl GlNote {
    pub(super) fn into_model(self) -> Comment {
        Comment {
            id: self.id.to_string(),
            body: self.body,
            author: self.author.into_model(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            reply_to: None,
            url: None,
        }
    }
}

/// Entry of the project's activity feed.
#[derive(Deserialize)]
pub(super) struct GlEvent {
    id: u64,
    pub(super) created_at: DateTime<Utc>,
    author: Option<GlUser>,
    note: Option<GlEventNote>,
    push_data: Option<GlPushData>,
}

#[derive(Deserialize)]
struct GlEventNote {
    noteable_type: Option<String>,
    noteable_iid: Option<u64>,
    #[serde(default)]
    system: bool,
    #[serde(flatten)]
    note: GlNote,
}

#[derive(Deserialize)]
struct GlPushData {
    action: Option<String>,
    ref_type: Option<String>,
    commit_from: Option<String>,
    commit_to: Option<String>,
    #[serde(rename = "ref")]
    git_ref: Option<String>,
}

impl GlEvent {
    /// A comment. Those on commits and snippets are none of an issue or merge request.
    pub(super) fn into_comment(self, project_url: &str) -> Option<ForgeEvent> {
        let note = self.note.filter(|note| !note.system)?;
        let number = note.noteable_iid?;
        let (on_merge_request, page) = match note.noteable_type.as_deref()? {
            "MergeRequest" => (true, "merge_requests"),
            "Issue" | "WorkItem" => (false, "issues"),
            _ => return None,
        };
        let mut comment = note.note.into_model();
        comment.url = Some(format!(
            "{project_url}/-/{page}/{number}#note_{}",
            comment.id
        ));
        let id = format!("comment:{}", comment.id);
        Some(ForgeEvent::comment(
            id,
            on_merge_request,
            number,
            self.created_at,
            comment,
        ))
    }

    pub(super) fn into_push(self) -> Option<ForgeEvent> {
        let push = self.push_data?;
        if push.ref_type.as_deref() != Some("branch") || push.action.as_deref() == Some("removed") {
            return None;
        }
        Some(ForgeEvent {
            push: Some(Push {
                branch: push.git_ref,
                before: push.commit_from,
                after: push.commit_to,
                forced: None,
                author: self.author.map(GlUser::into_model),
            }),
            ..ForgeEvent::new(
                format!("push:{}", self.id),
                EventKind::BranchPushed,
                self.created_at,
            )
        })
    }
}

#[derive(Deserialize)]
pub(super) struct GlReleaseAssets {
    pub(super) links: Option<Vec<GlReleaseLink>>,
}

#[derive(Deserialize)]
pub(super) struct GlReleaseLink {
    pub(super) name: String,
    pub(super) url: String,
    pub(super) direct_asset_url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GlUploadResp {
    pub(super) url: Option<String>,
    pub(super) full_path: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GlBlobSearchHit {
    pub(super) basename: Option<String>,
    pub(super) data: Option<String>,
    pub(super) path: Option<String>,
    pub(super) filename: Option<String>,
    pub(super) id: Option<String>,
    #[serde(rename = "ref")]
    pub(super) git_ref: Option<String>,
    pub(super) startline: Option<u64>,
}

#[derive(Deserialize)]
pub(super) struct GlReleaseLinks {
    #[serde(rename = "self")]
    pub(super) self_url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GlRelease {
    pub(super) tag_name: String,
    pub(super) name: Option<String>,
    pub(super) description: Option<String>,
    pub(super) upcoming_release: Option<bool>,
    pub(super) author: Option<GlUser>,
    pub(super) assets: Option<GlReleaseAssets>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) released_at: Option<DateTime<Utc>>,
    #[serde(rename = "_links")]
    pub(super) links: Option<GlReleaseLinks>,
}

impl GlRelease {
    pub(super) fn into_model(self) -> Release {
        let name = self.name.unwrap_or_else(|| self.tag_name.clone());
        let assets = self
            .assets
            .and_then(|a| a.links)
            .unwrap_or_default()
            .into_iter()
            .map(|l| Asset {
                name: l.name,
                url: l.url,
                size: 0,
                download_count: 0,
                content_type: None,
                created_at: None,
                updated_at: None,
            })
            .collect();
        Release {
            tag_name: self.tag_name,
            name,
            body: self.description.unwrap_or_default(),
            draft: false,
            prerelease: self.upcoming_release.unwrap_or(false),
            target_commitish: None,
            author: self.author.map(GlUser::into_model),
            assets,
            created_at: self.created_at,
            published_at: self.released_at,
            url: self.links.and_then(|l| l.self_url),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct GlPipelineSummary {
    pub(super) id: u64,
    pub(super) status: String,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
pub(super) struct GlPipeline {
    pub(super) id: u64,
    pub(super) status: String,
    #[serde(rename = "ref")]
    pub(super) git_ref: Option<String>,
    pub(super) sha: Option<String>,
    pub(super) web_url: Option<String>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) started_at: Option<DateTime<Utc>>,
    pub(super) finished_at: Option<DateTime<Utc>>,
}

impl GlPipeline {
    pub(super) fn into_workflow_run(self) -> WorkflowRun {
        let conclusion = match self.status.as_str() {
            "success" | "failed" | "canceled" | "skipped" => Some(self.status.clone()),
            _ => None,
        };
        WorkflowRun {
            id: self.id.to_string(),
            workflow_id: self.id.to_string(),
            name: format!("Pipeline #{}", self.id),
            status: self.status,
            conclusion,
            branch: self.git_ref,
            commit_sha: self.sha,
            run_number: Some(self.id),
            url: self.web_url,
            logs_url: None,
            created_at: self.created_at,
            updated_at: self.updated_at,
            started_at: self.started_at,
            completed_at: self.finished_at,
        }
    }
}
