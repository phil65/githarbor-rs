use std::collections::BTreeMap;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use reqwest::header::HeaderMap;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

use crate::commit_files::confirm_branch;
use crate::commit_search;
use crate::concurrent::map_concurrent;
use crate::draft;
use crate::error::{Error, Result};
use crate::events::{Changes, EventLog, EventSources, ForgeEvent, LogPage, MAX_ITEMS};
use crate::head::{confirm_if_expected, explain_refusal};
use crate::http::{
    AuthScheme, HttpClient, attribute_graphql_errors, encode_file_path, encode_gitlab_segment,
    encode_segment as encode_id, graphql_errors, resolve_token,
};
use crate::model::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitFiles,
    CommitStatus, CommitStatusState, CompareResult, ContributorSort, CreateIssue, CreateLabel,
    CreateMilestone, CreatePullRequest, CreatePullRequestReviewComment, CreateRelease,
    CreateRepoRequest, DiffFile, DispatchWorkflow, DispatchedRun, FileChange, FileContent,
    FileEntry, FileKind, ForgeKind, GetLatestReleaseOpts, Issue, IssueState, IssueStateFilter,
    Label, LanguageStats, LanguageUnit, ListCommitsOpts, ListContributorsOpts, ListIssuesOpts,
    ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod,
    MergePullRequest, Milestone, PullRequest, PullRequestStateFilter, RateLimit, Reaction, Release,
    RepoInfo, ReviewEvent, ReviewThread, SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts,
    StatusCheck, SubmitReview, Tag, UpdateIssue, UpdatePullRequest, UploadReleaseAsset, User,
    Workflow, WorkflowArtifact, WorkflowJob, WorkflowRun, normalize_reaction_content,
};
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};
use diffs::FileDiff;
use types::*;

/// How GitLab refuses to merge or approve another head than `sha`.
const SHA_MISMATCH: &str = "sha does not match head";

enum GitLabPipelineStatusFilter {
    /// Any finished pipeline status (`success`, `failed`, `canceled`, `skipped`, ...), filtered
    /// client-side because GitLab has no single `completed` query value.
    Completed,
    /// A single GitLab pipeline status value sent via `?status=...`.
    Exact(String),
}

fn normalize_gitlab_pipeline_status(raw: &str) -> Option<GitLabPipelineStatusFilter> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    Some(match lower.as_str() {
        "completed" => GitLabPipelineStatusFilter::Completed,
        "failure" | "failed" => GitLabPipelineStatusFilter::Exact("failed".to_string()),
        "in_progress" | "running" => GitLabPipelineStatusFilter::Exact("running".to_string()),
        "cancelled" | "canceled" => GitLabPipelineStatusFilter::Exact("canceled".to_string()),
        "queued" | "pending" => GitLabPipelineStatusFilter::Exact("pending".to_string()),
        other => GitLabPipelineStatusFilter::Exact(other.to_string()),
    })
}

/// GitLab & self-hosted GitLab REST v4 repository provider.
pub struct GitLabRepository {
    http: HttpClient,
    repo_ref: RepoRef,
    project_id: String,
}

impl GitLabRepository {
    pub fn new(repo_ref: RepoRef, opts: &ClientOptions) -> Result<Self> {
        let token = resolve_token(
            ForgeKind::GitLab,
            &repo_ref.host,
            repo_ref.is_default_host,
            opts,
        );
        let http = HttpClient::new(
            &repo_ref.api_base_url,
            AuthScheme::PrivateToken,
            token,
            HeaderMap::new(),
            opts,
        )?;
        let full = format!("{}/{}", repo_ref.owner, repo_ref.name);
        let project_id = encode_gitlab_segment(&full);
        Ok(Self {
            http,
            repo_ref,
            project_id,
        })
    }

    pub(crate) fn from_http(http: HttpClient, repo_ref: RepoRef) -> Self {
        let full = format!("{}/{}", repo_ref.owner, repo_ref.name);
        let project_id = encode_gitlab_segment(&full);
        Self {
            http,
            repo_ref,
            project_id,
        }
    }

    fn project_path(&self, suffix: &str) -> String {
        format!("/projects/{}{suffix}", self.project_id)
    }

    /// The comments among the notes of an issue or merge request, the oldest first.
    async fn list_comments(&self, notes: &str) -> Result<Vec<Comment>> {
        let query = [("sort", "asc".to_string())];
        let raw: Vec<GlNote> = self
            .http
            .paginate_next_page_filtered(&self.project_path(notes), &query, None, |n: &GlNote| {
                !n.system
            })
            .await?;
        Ok(raw.into_iter().map(GlNote::into_model).collect())
    }

    async fn resolve_user_ids(&self, usernames: &[String]) -> Result<Vec<u64>> {
        let mut ids = Vec::with_capacity(usernames.len());
        for username in usernames {
            let trimmed = username.trim();
            if trimmed.is_empty() {
                continue;
            }
            let users: Vec<GlUser> = self
                .http
                .get_json("/users", &[("username", trimmed.to_string())])
                .await?;
            let id = users
                .into_iter()
                .find(|u| u.username.eq_ignore_ascii_case(trimmed))
                .and_then(|u| u.id)
                .ok_or_else(|| Error::Validation(format!("GitLab user not found: '{trimmed}'")))?;
            ids.push(id);
        }
        Ok(ids)
    }

    /// GitLab's search has no filter for paths.
    async fn search_listed_commits(
        &self,
        query: &str,
        path: &str,
        opts: &SearchCommitsOpts,
    ) -> Result<Vec<Commit>> {
        if opts.limit == Some(0) {
            return Ok(Vec::new());
        }
        let mut params = vec![("per_page", "100".to_string()), ("path", path.to_string())];
        if let Some(ref branch) = opts.branch {
            params.push(("ref_name", branch.clone()));
        }
        let mut matching = 0;
        let matches = |c: &&GlCommit| {
            let message = c.message.as_deref().or(c.title.as_deref());
            commit_search::matches(message.unwrap_or_default(), query)
        };
        let (read, beyond) = self
            .http
            .paginate_numbered_while(
                &self.project_path("/repository/commits"),
                &params,
                commit_search::MAX_COMMITS,
                |page: &[GlCommit], _| {
                    matching += page.iter().filter(matches).count();
                    opts.limit.is_none_or(|limit| matching < limit)
                },
            )
            .await?;
        let read = read.into_iter().map(GlCommit::into_model).collect();
        commit_search::found(read, query, opts.limit, beyond)
    }

    async fn resolve_default_branch(&self) -> Result<String> {
        Ok(self.get_info().await?.default_branch)
    }

    fn to_gitlab_emoji(content: &str) -> String {
        match normalize_reaction_content(content).as_str() {
            "+1" => "thumbsup".to_string(),
            "-1" => "thumbsdown".to_string(),
            "laugh" => "laughing".to_string(),
            "hooray" => "tada".to_string(),
            other => other.to_string(),
        }
    }

    async fn list_award_emoji(&self, kind: &str, number: u64) -> Result<Vec<Reaction>> {
        #[derive(Deserialize)]
        struct GlAward {
            id: u64,
            name: String,
            user: Option<GlUser>,
            created_at: Option<DateTime<Utc>>,
        }
        let path = self.project_path(&format!("/{kind}/{number}/award_emoji"));
        let raw: Vec<GlAward> = self.http.paginate_next_page(&path, &[], None).await?;
        Ok(raw
            .into_iter()
            .map(|a| Reaction {
                id: Some(a.id.to_string()),
                content: normalize_reaction_content(&a.name),
                user: a.user.map(GlUser::into_model),
                created_at: a.created_at,
            })
            .collect())
    }

    async fn add_award_emoji(&self, kind: &str, number: u64, content: &str) -> Result<Reaction> {
        #[derive(Serialize)]
        struct Body {
            name: String,
        }
        #[derive(Deserialize)]
        struct GlAward {
            id: u64,
            name: String,
            user: Option<GlUser>,
            created_at: Option<DateTime<Utc>>,
        }
        let path = self.project_path(&format!("/{kind}/{number}/award_emoji"));
        let raw: GlAward = self
            .http
            .post_json(
                &path,
                &Body {
                    name: Self::to_gitlab_emoji(content),
                },
            )
            .await?;
        Ok(Reaction {
            id: Some(raw.id.to_string()),
            content: normalize_reaction_content(&raw.name),
            user: raw.user.map(GlUser::into_model),
            created_at: raw.created_at,
        })
    }

    /// Id of the caller's own reaction with this name: others may have the same one, and an
    /// administrator can delete those, too.
    async fn own_reaction(
        &self,
        mut reactions: Vec<Reaction>,
        name: &str,
        on: &str,
    ) -> Result<String> {
        let content = normalize_reaction_content(name);
        reactions.retain(|r| r.content == content);
        let missing =
            || Error::NotFound(format!("no '{name}' reaction by the current user on {on}"));
        if reactions.is_empty() {
            return Err(missing());
        }
        let me: GlUser = self.http.get_json("/user", &[]).await?;
        let mine = reactions.into_iter().find(|r| {
            let user = r.user.as_ref();
            user.is_some_and(|user| user.username.eq_ignore_ascii_case(&me.username))
        });
        mine.and_then(|r| r.id).ok_or_else(missing)
    }

    async fn remove_award_emoji(&self, kind: &str, number: u64, reaction: &str) -> Result<()> {
        let trimmed = reaction.trim();
        let award_id = if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
            trimmed.to_string()
        } else {
            let awards = self.list_award_emoji(kind, number).await?;
            self.own_reaction(awards, trimmed, &format!("#{number}"))
                .await?
        };
        let path = self.project_path(&format!(
            "/{kind}/{number}/award_emoji/{}",
            encode_id(&award_id)
        ));
        self.http.delete(&path).await
    }
}

/// What makes a merge request a draft at the start of its title, in any case.
const DRAFT_PREFIXES: &[&str] = &["Draft:", "[Draft]", "(Draft)"];

/// The note that a review leaves. A user who cannot request changes (it takes a license) still says
/// so in the text.
fn review_text(req: &SubmitReview) -> String {
    let asks = matches!(req.event, ReviewEvent::RequestChanges);
    if !asks || req.body.starts_with("Changes requested:") {
        req.body.clone()
    } else if req.body.trim().is_empty() {
        "Changes requested".to_string()
    } else {
        format!("Changes requested: {}", req.body)
    }
}

/// What to return for a review that has no comment of its own. The id is not a comment id.
fn review_record(id: String, body: &str) -> Comment {
    Comment {
        id,
        body: body.to_string(),
        author: User {
            username: String::new(),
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
        },
        created_at: Utc::now(),
        updated_at: None,
        reply_to: None,
        url: None,
    }
}

/// Newest change first, only those at or after `since`.
fn changes_query(since: Option<DateTime<Utc>>) -> Vec<(&'static str, String)> {
    let mut query = vec![
        ("order_by", "updated_at".to_string()),
        ("sort", "desc".to_string()),
    ];
    if let Some(since) = since {
        let since = since.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        query.push(("updated_after", since));
    }
    query
}

#[async_trait]
impl ForgeRepository for GitLabRepository {
    fn forge(&self) -> ForgeKind {
        ForgeKind::GitLab
    }

    fn owner(&self) -> &str {
        &self.repo_ref.owner
    }

    fn name(&self) -> &str {
        &self.repo_ref.name
    }

    fn web_base_url(&self) -> &str {
        &self.repo_ref.web_base_url
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            workflows: true,
            commit_search: true,
            code_search: true,
            review_comments: true,
            releases: true,
            languages: true,
            diff_to_pr: cfg!(feature = "diff"),
        }
    }

    async fn get_info(&self) -> Result<RepoInfo> {
        let raw: GlProject = self.http.get_json(&self.project_path(""), &[]).await?;
        Ok(raw.into_model())
    }

    async fn get_owner_user(&self) -> Result<User> {
        let owner_name = &self.repo_ref.owner;
        if !owner_name.contains('/') {
            let users: Vec<GlUser> = self
                .http
                .get_json("/users", &[("username", owner_name.clone())])
                .await?;
            if let Some(u) = users.into_iter().next() {
                return Ok(u.into_model());
            }
        }
        let group_path = format!("/groups/{}", encode_id(owner_name));
        let group: GlGroup = self.http.get_json(&group_path, &[]).await?;
        Ok(group.into_user())
    }

    async fn get_languages(&self) -> Result<LanguageStats> {
        let raw: BTreeMap<String, f64> = self
            .http
            .get_json(&self.project_path("/languages"), &[])
            .await?;
        Ok(LanguageStats {
            unit: LanguageUnit::Percent,
            languages: raw,
        })
    }

    async fn get_contributors(&self, opts: &ListContributorsOpts) -> Result<Vec<User>> {
        let (order, sort) = match opts.sort_by {
            ContributorSort::Commits => ("commits", "desc"),
            ContributorSort::Name => ("name", "asc"),
        };
        let query = vec![("order_by", order.to_string()), ("sort", sort.to_string())];
        let mut raw: Vec<GlContributor> = self
            .http
            .paginate_next_page(
                &self.project_path("/repository/contributors"),
                &query,
                opts.limit,
            )
            .await?;
        if matches!(opts.sort_by, ContributorSort::Name) {
            raw.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            });
        }
        Ok(raw.into_iter().map(GlContributor::into_model).collect())
    }

    async fn get_rate_limit(&self) -> Result<Option<RateLimit>> {
        Ok(self.http.last_rate_limit())
    }

    async fn get_commit_status(&self, git_ref: &str) -> Result<CommitStatus> {
        #[derive(Deserialize)]
        struct GlStatus {
            name: String,
            status: String,
            allow_failure: Option<bool>,
            description: Option<String>,
            target_url: Option<String>,
            created_at: Option<DateTime<Utc>>,
            finished_at: Option<DateTime<Utc>>,
            sha: Option<String>,
        }
        let path = self.project_path(&format!(
            "/repository/commits/{}/statuses",
            encode_id(git_ref)
        ));
        let raw: Vec<GlStatus> = self.http.paginate_next_page(&path, &[], None).await?;
        let sha = match raw.first().and_then(|s| s.sha.clone()) {
            Some(sha) => sha,
            None if matches!(git_ref.len(), 40 | 64)
                && git_ref.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                git_ref.to_ascii_lowercase()
            }
            None => self.get_commit(git_ref).await?.sha,
        };
        // What each check means for the commit, by the rules GitLab has for the status of a pipeline.
        let mut effects = Vec::with_capacity(raw.len());
        let mut checks = Vec::with_capacity(raw.len());
        for s in raw {
            let allow_failure = s.allow_failure.unwrap_or(false);
            let state = match s.status.as_str() {
                "skipped" => CommitStatusState::Success,
                "scheduled" => CommitStatusState::Pending,
                // The pipeline waits for somebody to start it.
                "manual" if !allow_failure => CommitStatusState::Pending,
                other => CommitStatusState::parse_loose(other),
            };
            effects.push(match s.status.as_str() {
                "failed" | "canceled" | "manual" if allow_failure => CommitStatusState::Success,
                _ => state,
            });
            checks.push(StatusCheck {
                context: s.name,
                state,
                description: s.description,
                target_url: s.target_url,
                created_at: s.created_at,
                updated_at: s.finished_at,
            });
        }
        let state = aggregate_status(&effects);
        Ok(CommitStatus { sha, state, checks })
    }

    async fn get_branch(&self, name: &str) -> Result<Branch> {
        let path = self.project_path(&format!("/repository/branches/{}", encode_id(name)));
        let raw: GlBranch = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_branches(&self) -> Result<Vec<Branch>> {
        let raw: Vec<GlBranch> = self
            .http
            .paginate_next_page(&self.project_path("/repository/branches"), &[], None)
            .await?;
        Ok(raw.into_iter().map(GlBranch::into_model).collect())
    }

    async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch> {
        #[derive(Serialize)]
        struct Body<'a> {
            branch: &'a str,
            r#ref: &'a str,
        }
        let body = Body {
            branch: name,
            r#ref: base_commit,
        };
        let raw: GlBranch = self
            .http
            .post_json(&self.project_path("/repository/branches"), &body)
            .await?;
        Ok(raw.into_model())
    }

    async fn compare_branches(&self, base: &str, head: &str) -> Result<CompareResult> {
        let query = vec![("from", base.to_string()), ("to", head.to_string())];
        let raw: GlCompare = self
            .http
            .get_json(&self.project_path("/repository/compare"), &query)
            .await?;
        let commits: Vec<Commit> = raw.commits.into_iter().map(GlCommit::into_model).collect();
        let ahead_by = Some(commits.len() as u64);
        let mut total_additions = 0u64;
        let mut total_deletions = 0u64;
        let files = raw
            .diffs
            .into_iter()
            .map(|d| {
                let (adds, dels) = count_diff_lines(d.diff.as_deref().unwrap_or(""));
                total_additions += adds;
                total_deletions += dels;
                DiffFile {
                    status: d.status().to_string(),
                    additions: adds,
                    deletions: dels,
                    // There is no other source, unlike for merge requests.
                    patch: if d.is_left_out() { None } else { d.diff },
                    path: d.new_path,
                }
            })
            .collect();

        Ok(CompareResult {
            base: base.to_string(),
            head: head.to_string(),
            ahead_by,
            behind_by: None,
            commits,
            files,
            total_additions,
            total_deletions,
        })
    }

    async fn get_tag(&self, name: &str) -> Result<Tag> {
        let path = self.project_path(&format!("/repository/tags/{}", encode_id(name)));
        let raw: GlTag = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_tags(&self) -> Result<Vec<Tag>> {
        let raw: Vec<GlTag> = self
            .http
            .paginate_next_page(&self.project_path("/repository/tags"), &[], None)
            .await?;
        Ok(raw.into_iter().map(GlTag::into_model).collect())
    }

    async fn get_commit(&self, sha: &str) -> Result<Commit> {
        let path = self.project_path(&format!("/repository/commits/{}", encode_id(sha)));
        let raw: GlCommit = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_commits(&self, opts: &ListCommitsOpts) -> Result<Vec<Commit>> {
        let mut query = vec![("with_stats", "true".to_string())];
        if let Some(ref branch) = opts.branch {
            query.push(("ref_name", branch.clone()));
        }
        if let Some(since) = opts.since {
            query.push(("since", since.to_rfc3339()));
        }
        if let Some(until) = opts.until {
            query.push(("until", until.to_rfc3339()));
        }
        if let Some(ref author) = opts.author {
            query.push(("author", author.clone()));
        }
        if let Some(ref path) = opts.path {
            query.push(("path", path.clone()));
        }

        let raw: Vec<GlCommit> = self
            .http
            .paginate_next_page(
                &self.project_path("/repository/commits"),
                &query,
                opts.limit,
            )
            .await?;
        Ok(raw.into_iter().map(GlCommit::into_model).collect())
    }

    async fn search_commits(
        &self,
        query_str: &str,
        opts: &SearchCommitsOpts,
    ) -> Result<Vec<Commit>> {
        if let Some(path) = opts.path.as_deref().filter(|path| !path.is_empty()) {
            return self.search_listed_commits(query_str, path, opts).await;
        }
        let mut query = vec![
            ("scope", "commits".to_string()),
            ("search", query_str.to_string()),
        ];
        if let Some(ref branch) = opts.branch {
            query.push(("ref", branch.clone()));
        }
        let raw: Vec<GlCommit> = self
            .http
            .paginate_next_page(&self.project_path("/search"), &query, opts.limit)
            .await?;
        Ok(raw.into_iter().map(GlCommit::into_model).collect())
    }

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        let target_ref = match git_ref {
            Some(r) => r.to_string(),
            None => self.resolve_default_branch().await?,
        };
        let api_path = self.project_path(&format!(
            "/repository/files/{}",
            encode_id(path.trim_matches('/'))
        ));
        let raw: GlRepoFile = self
            .http
            .get_json(&api_path, &[("ref", target_ref)])
            .await?;
        let cleaned: String = raw.content.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = BASE64.decode(cleaned).map_err(|e| Error::Decode {
            context: format!("base64 content for '{path}'"),
            message: e.to_string(),
        })?;
        Ok(FileContent {
            path: raw.file_path,
            sha: raw.blob_id.or(raw.last_commit_id),
            size: raw.size.unwrap_or(bytes.len() as u64),
            bytes,
        })
    }

    async fn list_tree(
        &self,
        path: &str,
        git_ref: Option<&str>,
        recursive: bool,
    ) -> Result<Vec<FileEntry>> {
        let mut query = Vec::new();
        let trimmed = path.trim_matches('/');
        if !trimmed.is_empty() {
            query.push(("path", trimmed.to_string()));
        }
        if let Some(r) = git_ref {
            query.push(("ref", r.to_string()));
        }
        if recursive {
            query.push(("recursive", "true".to_string()));
        }
        let raw: Vec<GlTreeEntry> = self
            .http
            .paginate_next_page(&self.project_path("/repository/tree"), &query, None)
            .await?;
        Ok(raw
            .into_iter()
            .map(|e| {
                let kind = match (e.kind.as_str(), e.mode.as_deref()) {
                    ("tree", _) => FileKind::Dir,
                    ("commit", _) => FileKind::Submodule,
                    (_, Some("120000")) => FileKind::Symlink,
                    _ => FileKind::File,
                };
                FileEntry {
                    path: e.path,
                    name: e.name,
                    kind,
                    sha: Some(e.id),
                    size: None,
                    download_url: None,
                }
            })
            .collect())
    }

    async fn search_code(
        &self,
        query: &str,
        opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>> {
        let mut params = vec![
            ("scope", "blobs".to_string()),
            ("search", query.trim().to_string()),
        ];
        if let Some(ref r) = opts.git_ref {
            params.push(("ref", r.clone()));
        }
        let path_filter = opts
            .path
            .as_deref()
            .map(|p| p.trim().trim_matches('/').to_string())
            .filter(|p| !p.is_empty());
        let ext_filter = opts
            .extension
            .as_deref()
            .map(|e| format!(".{}", e.trim().trim_start_matches('.').to_ascii_lowercase()))
            .filter(|e| e.len() > 1);

        let raw: Vec<GlBlobSearchHit> = self
            .http
            .paginate_next_page_filtered(
                &self.project_path("/search"),
                &params,
                opts.limit,
                |h: &GlBlobSearchHit| {
                    let Some(path) = h.path.as_deref().or(h.filename.as_deref()) else {
                        return false;
                    };
                    if let Some(ref pf) = path_filter {
                        let prefix = format!("{pf}/");
                        if path != pf.as_str() && !path.starts_with(&prefix) {
                            return false;
                        }
                    }
                    if let Some(ref ef) = ext_filter
                        && !path.to_ascii_lowercase().ends_with(ef.as_str())
                    {
                        return false;
                    }
                    true
                },
            )
            .await?;

        let web_base = self.repo_ref.web_base_url.trim_end_matches('/');
        let results: Vec<CodeSearchResult> = raw
            .into_iter()
            .filter_map(|h| {
                let path = h.path.or(h.filename)?;
                let name = h
                    .basename
                    .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(&path).to_string());
                let url = h.git_ref.as_deref().map(|r| {
                    let base = format!(
                        "{web_base}/{}/{}/-/blob/{}/{}",
                        self.repo_ref.owner,
                        self.repo_ref.name,
                        encode_file_path(r),
                        encode_file_path(&path)
                    );
                    match h.startline {
                        Some(line) if line > 0 => format!("{base}#L{line}"),
                        _ => base,
                    }
                });
                Some(CodeSearchResult {
                    path,
                    name,
                    sha: h.id,
                    git_ref: h.git_ref,
                    line: h.startline,
                    snippet: h.data,
                    url,
                })
            })
            .collect();

        Ok(results)
    }

    async fn get_issue(&self, number: u64) -> Result<Issue> {
        let path = self.project_path(&format!("/issues/{number}"));
        let raw: GlIssue = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        let state = match opts.state {
            IssueStateFilter::Open => "opened",
            IssueStateFilter::Closed => "closed",
            IssueStateFilter::All => "all",
        };
        let mut query = vec![("state", state.to_string())];
        if !opts.labels.is_empty() {
            query.push(("labels", opts.labels.join(",")));
        }
        let raw: Vec<GlIssue> = self
            .http
            .paginate_next_page(&self.project_path("/issues"), &query, opts.limit)
            .await?;
        Ok(raw.into_iter().map(GlIssue::into_model).collect())
    }

    async fn search_issues(&self, query: &str, opts: &SearchIssuesOpts) -> Result<Vec<Issue>> {
        let mut params = vec![("search", query.trim().to_string())];
        if let Some(state) = opts.state {
            let s = match state {
                IssueStateFilter::Open => "opened",
                IssueStateFilter::Closed => "closed",
                IssueStateFilter::All => "all",
            };
            params.push(("state", s.to_string()));
        }
        if !opts.labels.is_empty() {
            params.push(("labels", opts.labels.join(",")));
        }
        let raw: Vec<GlIssue> = self
            .http
            .paginate_next_page(&self.project_path("/issues"), &params, opts.limit)
            .await?;
        Ok(raw.into_iter().map(GlIssue::into_model).collect())
    }

    async fn create_issue(&self, req: &CreateIssue) -> Result<Issue> {
        #[derive(Serialize)]
        struct Body<'a> {
            title: &'a str,
            description: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            labels: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            assignee_ids: Option<Vec<u64>>,
        }
        let labels = if req.labels.is_empty() {
            None
        } else {
            Some(req.labels.join(","))
        };
        let assignee_ids = if req.assignees.is_empty() {
            None
        } else {
            Some(self.resolve_user_ids(&req.assignees).await?)
        };
        let body = Body {
            title: &req.title,
            description: &req.body,
            labels,
            assignee_ids,
        };
        let raw: GlIssue = self
            .http
            .post_json(&self.project_path("/issues"), &body)
            .await?;
        Ok(raw.into_model())
    }

    async fn update_issue(&self, number: u64, req: &UpdateIssue) -> Result<Issue> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            title: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            description: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            state_event: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            labels: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            assignee_ids: Option<Vec<u64>>,
        }
        let assignee_ids = match &req.assignees {
            Some(names) => Some(self.resolve_user_ids(names).await?),
            None => None,
        };
        let body = Body {
            title: req.title.as_deref(),
            description: req.body.as_deref(),
            state_event: req.state.map(|s| match s {
                IssueState::Open => "reopen",
                IssueState::Closed => "close",
            }),
            labels: req.labels.as_ref().map(|l| l.join(",")),
            assignee_ids,
        };
        let path = self.project_path(&format!("/issues/{number}"));
        let raw: GlIssue = self.http.put_json(&path, &body).await?;
        Ok(raw.into_model())
    }

    async fn list_issue_comments(&self, number: u64) -> Result<Vec<Comment>> {
        self.list_comments(&format!("/issues/{number}/notes")).await
    }

    async fn add_issue_comment(&self, number: u64, body_text: &str) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let path = self.project_path(&format!("/issues/{number}/notes"));
        let raw: GlNote = self
            .http
            .post_json(&path, &Body { body: body_text })
            .await?;
        Ok(raw.into_model())
    }

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        Ok(self.raw_merge_request(number).await?.into_model())
    }

    async fn get_pr_head_sha(&self, number: u64) -> Result<Option<String>> {
        Ok(self.raw_merge_request(number).await?.sha)
    }

    async fn get_pr_with_diff_head(&self, number: u64) -> Result<(PullRequest, Option<String>)> {
        let raw = self.raw_merge_request(number).await?;
        let head = raw.diff_head().map(str::to_string);
        Ok((raw.into_model(), head))
    }

    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>> {
        // GitLab treats `closed` and `merged` as separate states, so `Closed` queries `all` and
        // filters client-side to include both closed and merged merge requests.
        let state = match opts.state {
            PullRequestStateFilter::Open => "opened",
            PullRequestStateFilter::Closed | PullRequestStateFilter::All => "all",
        };
        let mut query = vec![("state", state.to_string())];
        if let Some(ref branch) = opts.head_branch {
            query.push(("source_branch", branch.clone()));
        }
        let only_closed = opts.state == PullRequestStateFilter::Closed;
        let raw: Vec<GlMergeRequest> = self
            .http
            .paginate_next_page_filtered(
                &self.project_path("/merge_requests"),
                &query,
                opts.limit,
                |mr: &GlMergeRequest| {
                    !only_closed
                        || mr.state.eq_ignore_ascii_case("closed")
                        || mr.state.eq_ignore_ascii_case("merged")
                },
            )
            .await?;
        Ok(raw.into_iter().map(GlMergeRequest::into_model).collect())
    }

    async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest> {
        #[derive(Serialize)]
        struct Body<'a> {
            title: String,
            description: &'a str,
            source_branch: &'a str,
            target_branch: &'a str,
        }
        let title = if req.draft {
            draft::mark(&req.title, DRAFT_PREFIXES)
        } else {
            req.title.clone()
        };
        let body = Body {
            title,
            description: &req.body,
            source_branch: &req.head_branch,
            target_branch: &req.base_branch,
        };
        let raw: GlMergeRequest = self
            .http
            .post_json(&self.project_path("/merge_requests"), &body)
            .await?;
        Ok(raw.into_model())
    }

    async fn update_pull_request(
        &self,
        number: u64,
        req: &UpdatePullRequest,
    ) -> Result<PullRequest> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            title: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            description: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            state_event: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            target_branch: Option<&'a str>,
        }
        let path = self.project_path(&format!("/merge_requests/{number}"));
        let mut title = req.title.clone();
        if let Some(ref mut title) = title {
            let now: GlMergeRequest = self.http.get_json(&path, &[]).await?;
            if now.draft.or(now.work_in_progress).unwrap_or(false) {
                *title = draft::keep(&now.title, title, DRAFT_PREFIXES);
            }
        }
        let body = Body {
            title: title.as_deref(),
            description: req.body.as_deref(),
            state_event: req.state.map(|s| match s {
                IssueState::Open => "reopen",
                IssueState::Closed => "close",
            }),
            target_branch: req.base_branch.as_deref(),
        };
        let raw: GlMergeRequest = self.http.put_json(&path, &body).await?;
        Ok(raw.into_model())
    }

    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        let diffs = self.merge_request_diffs(number).await?;
        Ok(diffs
            .into_iter()
            .map(|d| {
                let (adds, dels) = count_diff_lines(d.hunks.as_deref().unwrap_or(""));
                DiffFile {
                    path: d.file.new_path.clone(),
                    status: d.file.status().to_string(),
                    additions: adds,
                    deletions: dels,
                    patch: d.into_patch(),
                }
            })
            .collect())
    }

    async fn get_pr_diff(&self, number: u64) -> Result<String> {
        let mut out = String::new();
        for FileDiff { file: d, hunks } in self.merge_request_diffs(number).await? {
            let old_header = if d.new_file.unwrap_or(false) {
                "/dev/null".to_string()
            } else {
                format!("a/{}", d.old_path.as_deref().unwrap_or(&d.new_path))
            };
            let new_header = if d.deleted_file.unwrap_or(false) {
                "/dev/null".to_string()
            } else {
                format!("b/{}", d.new_path)
            };
            out.push_str(&format!("--- {old_header}\n+++ {new_header}\n"));
            if let Some(patch) = hunks {
                out.push_str(&patch);
                if !patch.ends_with('\n') {
                    out.push('\n');
                }
            } else if d.is_left_out() {
                out.push_str("# diff left out by GitLab because of its size\n");
            }
        }
        Ok(out)
    }

    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        self.list_comments(&format!("/merge_requests/{number}/notes"))
            .await
    }

    async fn add_pr_comment(&self, number: u64, body_text: &str) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let path = self.project_path(&format!("/merge_requests/{number}/notes"));
        let raw: GlNote = self
            .http
            .post_json(&path, &Body { body: body_text })
            .await?;
        Ok(raw.into_model())
    }

    async fn add_pr_review_comment(&self, req: &CreatePullRequestReviewComment) -> Result<Comment> {
        #[derive(Deserialize)]
        struct DiscussionResp {
            notes: Vec<GlNote>,
        }
        let mr = self.raw_merge_request(req.number).await?;
        let comment = req.line_comment();
        let position = self
            .positions(&mr, &req.commit_id, std::slice::from_ref(&comment))
            .await?
            .pop();
        let body = serde_json::json!({ "body": req.body, "position": position });
        let disc_path = self.project_path(&format!("/merge_requests/{}/discussions", req.number));
        let resp: DiscussionResp = self.http.post_json(&disc_path, &body).await?;
        resp.notes
            .into_iter()
            .next()
            .map(GlNote::into_model)
            .ok_or_else(|| Error::Decode {
                context: disc_path,
                message: "empty notes array in discussion response".into(),
            })
    }

    /// An approval names the expected head, which GitLab checks itself. Other reviews are notes,
    /// where the head is read right before the write.
    ///
    /// Line comments are collected as drafts first, so that they are published at once. The
    /// approval comes before that: when it is refused, nothing was visible yet.
    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        if !req.comments.is_empty() {
            return self.submit_drafts(number, req).await;
        }
        let expected = req.expected_head_sha.as_deref();
        if matches!(req.event, ReviewEvent::Approve) {
            self.approve(number, expected).await?;
            if req.body.trim().is_empty() {
                return Ok(review_record(format!("approve-{number}"), "Approved"));
            }
        } else {
            confirm_if_expected(expected, number, self.get_pr_head_sha(number)).await?;
        }
        self.add_pr_comment(number, &review_text(req)).await
    }

    async fn merge_pull_request(&self, number: u64, req: &MergePullRequest) -> Result<()> {
        if matches!(req.method, MergeMethod::Rebase) {
            return Err(Error::NotSupported {
                feature: "rebase merge via REST v4 (use MergeMethod::Merge or MergeMethod::Squash)",
                forge: ForgeKind::GitLab,
            });
        }
        #[derive(Serialize)]
        struct Body {
            squash: bool,
            should_remove_source_branch: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            merge_commit_message: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            squash_commit_message: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            sha: Option<String>,
        }
        let sha = confirm_if_expected(
            req.expected_head_sha.as_deref(),
            number,
            self.get_pr_head_sha(number),
        )
        .await?;
        let combined_message = match (
            req.commit_title.as_deref().filter(|s| !s.is_empty()),
            req.commit_message.as_deref().filter(|s| !s.is_empty()),
        ) {
            (Some(title), Some(msg)) => Some(format!("{title}\n\n{msg}")),
            (Some(title), None) => Some(title.to_string()),
            (None, Some(msg)) => Some(msg.to_string()),
            (None, None) => None,
        };
        let is_squash = matches!(req.method, MergeMethod::Squash);
        let path = self.project_path(&format!("/merge_requests/{number}/merge"));
        let merged = self
            .http
            .put_empty(
                &path,
                &Body {
                    squash: is_squash,
                    should_remove_source_branch: req.delete_branch,
                    merge_commit_message: (!is_squash)
                        .then_some(combined_message.clone())
                        .flatten(),
                    squash_commit_message: is_squash.then_some(combined_message).flatten(),
                    sha: sha.clone(),
                },
            )
            .await;
        explain_refusal(
            merged,
            sha.as_deref(),
            Some(SHA_MISMATCH),
            self.get_pr_head_sha(number),
        )
        .await
    }

    async fn get_release(&self, tag: &str) -> Result<Release> {
        let path = self.project_path(&format!("/releases/{}", encode_id(tag)));
        let raw: GlRelease = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn get_latest_release(&self, opts: &GetLatestReleaseOpts) -> Result<Release> {
        let releases = self
            .list_releases(&ListReleasesOpts {
                include_drafts: opts.include_drafts,
                include_prereleases: opts.include_prereleases,
                limit: Some(1),
            })
            .await?;
        releases
            .into_iter()
            .next()
            .ok_or_else(|| Error::NotFound("no matching releases found".into()))
    }

    async fn list_releases(&self, opts: &ListReleasesOpts) -> Result<Vec<Release>> {
        let raw: Vec<GlRelease> = self
            .http
            .paginate_next_page_filtered(
                &self.project_path("/releases"),
                &[],
                opts.limit,
                |r: &GlRelease| opts.include_prereleases || !r.upcoming_release.unwrap_or(false),
            )
            .await?;
        Ok(raw.into_iter().map(GlRelease::into_model).collect())
    }

    async fn create_release(&self, req: &CreateRelease) -> Result<Release> {
        // The API has neither attribute: GitLab would publish the release at once.
        let unsupported = match (req.draft, req.prerelease) {
            (true, _) => Some("draft releases"),
            (_, true) => Some("pre-releases"),
            _ => None,
        };
        if let Some(feature) = unsupported {
            return Err(Error::NotSupported {
                feature,
                forge: ForgeKind::GitLab,
            });
        }
        #[derive(Serialize)]
        struct Body<'a> {
            tag_name: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            name: Option<&'a str>,
            description: &'a str,
            #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
            git_ref: Option<&'a str>,
        }
        let body = Body {
            tag_name: &req.tag_name,
            name: req.name.as_deref(),
            description: &req.body,
            git_ref: req.target_commitish.as_deref(),
        };
        let raw: GlRelease = self
            .http
            .post_json(&self.project_path("/releases"), &body)
            .await?;
        Ok(raw.into_model())
    }

    async fn upload_release_asset(&self, req: &UploadReleaseAsset) -> Result<Asset> {
        let link_path = self.project_path(&format!(
            "/releases/{}/assets/links",
            encode_id(&req.tag_name)
        ));
        // Not after the upload.
        self.http.check_path(&link_path)?;
        let ct = req
            .content_type
            .as_deref()
            .unwrap_or("application/octet-stream");
        let uploaded: GlUploadResp = self
            .http
            .post_multipart_file(
                &self.project_path("/uploads"),
                &[],
                "file",
                &req.name,
                ct,
                &req.bytes,
            )
            .await?;

        let web_base = self.repo_ref.web_base_url.trim_end_matches('/');
        let asset_url = if let Some(fp) = uploaded.full_path.filter(|s| !s.trim().is_empty()) {
            if fp.starts_with("http://") || fp.starts_with("https://") {
                fp
            } else {
                format!("{web_base}/{}", fp.trim_start_matches('/'))
            }
        } else if let Some(u) = uploaded.url.filter(|s| !s.trim().is_empty()) {
            if u.starts_with("http://") || u.starts_with("https://") {
                u
            } else {
                format!(
                    "{web_base}/{}/{}/{}",
                    self.repo_ref.owner,
                    self.repo_ref.name,
                    u.trim_start_matches('/')
                )
            }
        } else {
            return Err(Error::Decode {
                context: self.project_path("/uploads"),
                message: "upload response missing full_path and url".into(),
            });
        };

        #[derive(Serialize)]
        struct LinkBody<'a> {
            name: &'a str,
            url: &'a str,
        }
        let link: GlReleaseLink = self
            .http
            .post_json(
                &link_path,
                &LinkBody {
                    name: &req.name,
                    url: &asset_url,
                },
            )
            .await?;

        Ok(Asset {
            name: link.name,
            url: link.direct_asset_url.unwrap_or(link.url),
            size: req.bytes.len() as u64,
            download_count: 0,
            content_type: Some(ct.to_string()),
            created_at: None,
            updated_at: None,
        })
    }

    async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        let raw: Vec<GlPipelineSummary> = self
            .http
            .paginate_next_page(&self.project_path("/pipelines"), &[], Some(20))
            .await?;
        Ok(raw
            .into_iter()
            .map(|p| Workflow {
                id: p.id.to_string(),
                name: format!("Pipeline #{}", p.id),
                path: ".gitlab-ci.yml".to_string(),
                state: p.status,
                badge_url: None,
                created_at: p.created_at,
                updated_at: p.updated_at,
            })
            .collect())
    }

    async fn get_workflow(&self, workflow_id: &str) -> Result<Workflow> {
        let path = self.project_path(&format!("/pipelines/{}", encode_id(workflow_id)));
        let raw: GlPipeline = self.http.get_json(&path, &[]).await?;
        Ok(Workflow {
            id: raw.id.to_string(),
            name: format!("Pipeline #{}", raw.id),
            path: ".gitlab-ci.yml".to_string(),
            state: raw.status,
            badge_url: None,
            created_at: raw.created_at,
            updated_at: raw.updated_at,
        })
    }

    async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun> {
        let path = self.project_path(&format!("/pipelines/{}", encode_id(run_id)));
        let raw: GlPipeline = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_workflow_run())
    }

    async fn list_workflow_runs(&self, opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        let status_filter = opts
            .status
            .as_deref()
            .and_then(normalize_gitlab_pipeline_status);
        // A "workflow" of `list_workflows` is a pipeline here, and that is its only run.
        if let Some(id) = opts
            .workflow_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            let path = self.project_path(&format!("/pipelines/{}", encode_id(id.trim())));
            let run: GlPipeline = self.http.get_json(&path, &[]).await?;
            let status_ok = match &status_filter {
                None => true,
                Some(GitLabPipelineStatusFilter::Completed) => {
                    WorkflowRun::status_is_finished(&run.status)
                }
                Some(GitLabPipelineStatusFilter::Exact(expected)) => {
                    run.status.eq_ignore_ascii_case(expected)
                }
            };
            let wanted = opts.limit != Some(0)
                && status_ok
                && (opts.branch.is_none() || run.git_ref == opts.branch);
            return Ok(wanted
                .then(|| run.into_workflow_run())
                .into_iter()
                .collect());
        }
        let mut query = Vec::new();
        if let Some(ref branch) = opts.branch {
            query.push(("ref", branch.clone()));
        }
        if let Some(GitLabPipelineStatusFilter::Exact(ref status)) = status_filter {
            query.push(("status", status.clone()));
        }
        let only_completed = matches!(status_filter, Some(GitLabPipelineStatusFilter::Completed));
        let raw: Vec<GlPipeline> = self
            .http
            .paginate_next_page_filtered(
                &self.project_path("/pipelines"),
                &query,
                opts.limit,
                |p: &GlPipeline| !only_completed || WorkflowRun::status_is_finished(&p.status),
            )
            .await?;
        Ok(raw.into_iter().map(GlPipeline::into_workflow_run).collect())
    }

    fn event_sources(&self) -> EventSources {
        EventSources {
            pull_requests: true,
            workflow_runs: true,
            comments: true,
            // Approvals are in the feed, but not requested changes.
            reviews: false,
            releases: true,
            pushes: true,
        }
    }

    async fn changed_pull_requests(
        &self,
        since: Option<DateTime<Utc>>,
        max: usize,
    ) -> Result<Changes<PullRequest>> {
        let mut query = changes_query(since);
        query.push(("state", "all".to_string()));
        let raw: Vec<GlMergeRequest> = self
            .http
            .paginate_next_page(&self.project_path("/merge_requests"), &query, Some(max))
            .await?;
        Ok(Changes {
            truncated: raw.len() >= max,
            items: raw.into_iter().map(GlMergeRequest::into_model).collect(),
            complete: true,
            older: Vec::new(),
            older_until: None,
        })
    }

    async fn changed_workflow_runs(
        &self,
        since: Option<DateTime<Utc>>,
        max: usize,
    ) -> Result<Changes<WorkflowRun>> {
        let raw: Vec<GlPipeline> = self
            .http
            .paginate_next_page(
                &self.project_path("/pipelines"),
                &changes_query(since),
                Some(max),
            )
            .await?;
        Ok(Changes {
            truncated: raw.len() >= max,
            items: raw.into_iter().map(GlPipeline::into_workflow_run).collect(),
            complete: true,
            older: Vec::new(),
            older_until: None,
        })
    }

    async fn event_log(
        &self,
        log: EventLog,
        since: Option<DateTime<Utc>>,
        start: bool,
    ) -> Result<LogPage> {
        let max = if start { 1 } else { MAX_ITEMS };
        let action = match log {
            EventLog::Comments => "commented",
            EventLog::Pushes => "pushed",
            EventLog::Releases => {
                // `released_at` can be set to any time.
                let query = [
                    ("order_by", "created_at".to_string()),
                    ("sort", "desc".to_string()),
                    ("per_page", "20".to_string()),
                ];
                let (raw, truncated) = self
                    .http
                    .paginate_numbered_while(
                        &self.project_path("/releases"),
                        &query,
                        max,
                        |page: &[GlRelease], _| page.last().is_some_and(|r| r.created_at >= since),
                    )
                    .await?;
                return Ok(LogPage {
                    newest: raw.iter().filter_map(|release| release.created_at).max(),
                    events: raw
                        .into_iter()
                        .filter_map(|release| {
                            let at = release.created_at?;
                            let id = format!("{}:{}", release.tag_name, at.timestamp_millis());
                            Some(ForgeEvent::release(id, at, release.into_model()))
                        })
                        .collect(),
                    truncated,
                    ..Default::default()
                });
            }
        };
        let mut query = vec![
            ("action", action.to_string()),
            ("sort", "desc".to_string()),
            ("per_page", "50".to_string()),
        ];
        // Only whole days, so the end is found by the time of the entries. It keeps the server from
        // searching all of a feed that has few of them.
        if let Some(since) = since {
            let day = since - chrono::Duration::days(2);
            query.push(("after", day.format("%Y-%m-%d").to_string()));
        }
        let (raw, truncated) = self
            .http
            .paginate_numbered_while(
                &self.project_path("/events"),
                &query,
                max,
                |page: &[GlEvent], _| page.last().is_some_and(|e| Some(e.created_at) >= since),
            )
            .await?;
        let web = self.web_base_url().trim_end_matches('/');
        let project_url = format!("{web}/{}/{}", self.owner(), self.name());
        Ok(LogPage {
            newest: raw.iter().map(|event| event.created_at).max(),
            events: raw
                .into_iter()
                .filter_map(|event| match action {
                    "commented" => event.into_comment(&project_url),
                    _ => event.into_push(),
                })
                .collect(),
            truncated,
            ..Default::default()
        })
    }

    async fn list_workflow_jobs(&self, run_id: &str) -> Result<Vec<WorkflowJob>> {
        #[derive(Deserialize)]
        struct GlRunner {
            description: Option<String>,
            name: Option<String>,
        }
        #[derive(Deserialize)]
        struct GlJob {
            id: u64,
            name: String,
            status: String,
            web_url: Option<String>,
            started_at: Option<DateTime<Utc>>,
            finished_at: Option<DateTime<Utc>>,
            runner: Option<GlRunner>,
        }
        let path = self.project_path(&format!("/pipelines/{}/jobs", encode_id(run_id)));
        let raw: Vec<GlJob> = self.http.paginate_next_page(&path, &[], None).await?;
        Ok(raw
            .into_iter()
            .map(|j| {
                let conclusion = match j.status.as_str() {
                    "success" | "failed" | "canceled" | "skipped" => Some(j.status.clone()),
                    _ => None,
                };
                let runner_name = j.runner.and_then(|r| r.description.or(r.name));
                WorkflowJob {
                    id: j.id.to_string(),
                    run_id: run_id.to_string(),
                    name: j.name,
                    status: j.status,
                    conclusion,
                    runner_name,
                    url: j.web_url,
                    started_at: j.started_at,
                    completed_at: j.finished_at,
                    steps: Vec::new(),
                }
            })
            .collect())
    }

    async fn get_job_logs(&self, job_id: &str) -> Result<String> {
        let path = self.project_path(&format!("/jobs/{}/trace", encode_id(job_id)));
        self.http.get_text_with_accept(&path, None).await
    }

    async fn dispatch_workflow(&self, req: &DispatchWorkflow) -> Result<DispatchedRun> {
        #[derive(Deserialize)]
        struct GlDispatchResp {
            id: Option<u64>,
            web_url: Option<String>,
        }
        let variables: Vec<serde_json::Value> = req
            .inputs
            .iter()
            .map(|(k, v)| serde_json::json!({ "key": k, "value": v }))
            .collect();
        let mut payload = serde_json::json!({ "ref": req.git_ref });
        if !variables.is_empty() {
            payload["variables"] = serde_json::Value::Array(variables);
        }
        let path = self.project_path("/pipeline");
        let (_status, _headers, body) = self.http.post_json_raw(&path, &payload).await?;
        if body.trim().is_empty() {
            return Ok(DispatchedRun::default());
        }
        let resp: GlDispatchResp = serde_json::from_str(&body).map_err(|e| Error::Decode {
            context: path,
            message: e.to_string(),
        })?;
        Ok(DispatchedRun {
            run_id: resp.id.map(|id| id.to_string()),
            url: resp.web_url.filter(|s| !s.is_empty()),
        })
    }

    /// GitLab only repeats failed and cancelled jobs, and says yes without any, too.
    async fn rerun_workflow_run(&self, run_id: &str, _failed_only: bool) -> Result<()> {
        let pipeline = self.project_path(&format!("/pipelines/{}", encode_id(run_id)));
        let run: GlPipeline = self.http.get_json(&pipeline, &[]).await?;
        if !matches!(run.status.as_str(), "failed" | "canceled") {
            // Some of a successful pipeline may fail.
            let mut found = false;
            for kind in ["jobs", "bridges"] {
                let query = [
                    ("scope[]", "failed".to_string()),
                    ("scope[]", "canceled".to_string()),
                    ("per_page", "1".to_string()),
                ];
                let path = format!("{pipeline}/{kind}");
                found |= match self.http.get_json::<Vec<IgnoredAny>>(&path, &query).await {
                    Ok(jobs) => !jobs.is_empty(),
                    // `bridges` has another name since GitLab 19.2.
                    Err(Error::NotFound(_)) => false,
                    Err(e) => return Err(e),
                };
            }
            if !found {
                return Err(Error::Validation(format!(
                    "pipeline {run_id} ({}) has no failed or cancelled jobs, and GitLab repeats no \
                     others; start a new pipeline with dispatch_workflow",
                    run.status
                )));
            }
        }
        let path = format!("{pipeline}/retry");
        self.http.post_empty(&path, None).await
    }

    async fn cancel_workflow_run(&self, run_id: &str) -> Result<()> {
        let path = self.project_path(&format!("/pipelines/{}/cancel", encode_id(run_id)));
        self.http.post_empty(&path, None).await
    }

    async fn list_workflow_artifacts(&self, run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        #[derive(Deserialize)]
        struct GlArtifactsFile {
            filename: String,
            size: Option<u64>,
        }
        #[derive(Deserialize)]
        struct GlJobArtifacts {
            id: u64,
            name: String,
            artifacts_file: Option<GlArtifactsFile>,
            artifacts_expire_at: Option<DateTime<Utc>>,
            finished_at: Option<DateTime<Utc>>,
        }
        let path = self.project_path(&format!("/pipelines/{}/jobs", encode_id(run_id)));
        let jobs: Vec<GlJobArtifacts> = self.http.paginate_next_page(&path, &[], None).await?;
        let now = Utc::now();
        let mut out = Vec::new();
        for job in jobs {
            if let Some(af) = job.artifacts_file {
                let expired = job.artifacts_expire_at.is_some_and(|exp| exp < now);
                let download_path = self.project_path(&format!("/jobs/{}/artifacts", job.id));
                out.push(WorkflowArtifact {
                    id: job.id.to_string(),
                    name: if af.filename.is_empty() {
                        format!("{}-artifacts.zip", job.name)
                    } else {
                        af.filename
                    },
                    size_in_bytes: af.size,
                    expired,
                    download_url: Some(format!("{}{download_path}", self.http.base_url())),
                    created_at: job.finished_at,
                    expires_at: job.artifacts_expire_at,
                });
            }
        }
        Ok(out)
    }

    async fn download_workflow_artifact(&self, artifact_id: &str) -> Result<Vec<u8>> {
        let path = self.project_path(&format!("/jobs/{}/artifacts", encode_id(artifact_id)));
        self.http.get_bytes(&path, &[]).await
    }

    async fn list_labels(&self) -> Result<Vec<Label>> {
        #[derive(Deserialize)]
        struct GlLabel {
            name: String,
            color: Option<String>,
            description: Option<String>,
        }
        let raw: Vec<GlLabel> = self
            .http
            .paginate_next_page(&self.project_path("/labels"), &[], None)
            .await?;
        Ok(raw
            .into_iter()
            .map(|l| Label {
                name: l.name,
                color: l
                    .color
                    .map(|c| c.trim_start_matches('#').to_string())
                    .unwrap_or_default(),
                description: l.description.unwrap_or_default(),
                url: None,
            })
            .collect())
    }

    async fn create_label(&self, req: &CreateLabel) -> Result<Label> {
        #[derive(Serialize)]
        struct Body<'a> {
            name: &'a str,
            color: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            description: Option<&'a str>,
        }
        #[derive(Deserialize)]
        struct GlLabel {
            name: String,
            color: Option<String>,
            description: Option<String>,
        }
        let color = format!("#{}", req.color.trim().trim_start_matches('#'));
        let raw: GlLabel = self
            .http
            .post_json(
                &self.project_path("/labels"),
                &Body {
                    name: &req.name,
                    color,
                    description: req.description.as_deref(),
                },
            )
            .await?;
        Ok(Label {
            name: raw.name,
            color: raw
                .color
                .map(|c| c.trim_start_matches('#').to_string())
                .unwrap_or_default(),
            description: raw.description.unwrap_or_default(),
            url: None,
        })
    }

    async fn delete_label(&self, name: &str) -> Result<()> {
        let path = self.project_path(&format!("/labels/{}", encode_gitlab_segment(name)));
        self.http.delete(&path).await
    }

    async fn list_milestones(&self, state: IssueStateFilter) -> Result<Vec<Milestone>> {
        #[derive(Deserialize)]
        struct GlMilestone {
            iid: u64,
            title: String,
            description: Option<String>,
            state: String,
            due_date: Option<String>,
            web_url: Option<String>,
        }
        let mut query = Vec::new();
        match state {
            IssueStateFilter::Open => query.push(("state", "active".to_string())),
            IssueStateFilter::Closed => query.push(("state", "closed".to_string())),
            IssueStateFilter::All => {}
        }
        let raw: Vec<GlMilestone> = self
            .http
            .paginate_next_page(&self.project_path("/milestones"), &query, None)
            .await?;
        Ok(raw
            .into_iter()
            .map(|m| Milestone {
                number: m.iid,
                title: m.title,
                description: m.description.unwrap_or_default(),
                state: if m.state == "active" {
                    "open".to_string()
                } else {
                    m.state
                },
                open_issues: None,
                closed_issues: None,
                due_on: m.due_date.and_then(|d| {
                    chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d")
                        .ok()
                        .and_then(|nd| nd.and_hms_opt(0, 0, 0))
                        .map(|ndt| DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc))
                }),
                url: m.web_url,
            })
            .collect())
    }

    async fn create_milestone(&self, req: &CreateMilestone) -> Result<Milestone> {
        #[derive(Serialize)]
        struct Body<'a> {
            title: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            description: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            due_date: Option<String>,
        }
        #[derive(Deserialize)]
        struct GlMilestone {
            iid: u64,
            title: String,
            description: Option<String>,
            state: String,
            due_date: Option<String>,
            web_url: Option<String>,
        }
        let raw: GlMilestone = self
            .http
            .post_json(
                &self.project_path("/milestones"),
                &Body {
                    title: &req.title,
                    description: req.description.as_deref(),
                    due_date: req.due_on.map(|d| d.format("%Y-%m-%d").to_string()),
                },
            )
            .await?;
        Ok(Milestone {
            number: raw.iid,
            title: raw.title,
            description: raw.description.unwrap_or_default(),
            state: if raw.state == "active" {
                "open".to_string()
            } else {
                raw.state
            },
            open_issues: None,
            closed_issues: None,
            due_on: raw.due_date.and_then(|d| {
                chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d")
                    .ok()
                    .and_then(|nd| nd.and_hms_opt(0, 0, 0))
                    .map(|ndt| DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc))
            }),
            url: raw.web_url,
        })
    }

    async fn list_issue_reactions(&self, number: u64) -> Result<Vec<Reaction>> {
        self.list_award_emoji("issues", number).await
    }

    async fn add_issue_reaction(&self, number: u64, content: &str) -> Result<Reaction> {
        self.add_award_emoji("issues", number, content).await
    }

    async fn remove_issue_reaction(&self, number: u64, reaction: &str) -> Result<()> {
        self.remove_award_emoji("issues", number, reaction).await
    }

    async fn list_pr_reactions(&self, number: u64) -> Result<Vec<Reaction>> {
        self.list_award_emoji("merge_requests", number).await
    }

    async fn add_pr_reaction(&self, number: u64, content: &str) -> Result<Reaction> {
        self.add_award_emoji("merge_requests", number, content)
            .await
    }

    async fn remove_pr_reaction(&self, number: u64, reaction: &str) -> Result<()> {
        self.remove_award_emoji("merge_requests", number, reaction)
            .await
    }

    async fn update_issue_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let path = self.project_path(&format!("/issues/{number}/notes/{}", encode_id(comment_id)));
        let raw: GlNote = self.http.put_json(&path, &Body { body }).await?;
        Ok(raw.into_model())
    }

    async fn delete_issue_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        let path = self.project_path(&format!("/issues/{number}/notes/{}", encode_id(comment_id)));
        self.http.delete(&path).await
    }

    async fn update_pr_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let path = self.project_path(&format!(
            "/merge_requests/{number}/notes/{}",
            encode_id(comment_id)
        ));
        let raw: GlNote = self.http.put_json(&path, &Body { body }).await?;
        Ok(raw.into_model())
    }

    async fn delete_pr_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        let path = self.project_path(&format!(
            "/merge_requests/{number}/notes/{}",
            encode_id(comment_id)
        ));
        self.http.delete(&path).await
    }

    async fn list_comment_reactions(
        &self,
        number: u64,
        comment_id: &str,
        is_pr: bool,
    ) -> Result<Vec<Reaction>> {
        #[derive(Deserialize)]
        struct GlAward {
            id: u64,
            name: String,
            user: Option<GlUser>,
            created_at: Option<DateTime<Utc>>,
        }
        let kind = if is_pr { "merge_requests" } else { "issues" };
        let path = self.project_path(&format!(
            "/{kind}/{number}/notes/{}/award_emoji",
            encode_id(comment_id)
        ));
        let raw: Vec<GlAward> = self.http.paginate_next_page(&path, &[], None).await?;
        Ok(raw
            .into_iter()
            .map(|a| Reaction {
                id: Some(a.id.to_string()),
                content: normalize_reaction_content(&a.name),
                user: a.user.map(GlUser::into_model),
                created_at: a.created_at,
            })
            .collect())
    }

    async fn add_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        content: &str,
        is_pr: bool,
    ) -> Result<Reaction> {
        #[derive(Serialize)]
        struct Body {
            name: String,
        }
        #[derive(Deserialize)]
        struct GlAward {
            id: u64,
            name: String,
            user: Option<GlUser>,
            created_at: Option<DateTime<Utc>>,
        }
        let kind = if is_pr { "merge_requests" } else { "issues" };
        let path = self.project_path(&format!(
            "/{kind}/{number}/notes/{}/award_emoji",
            encode_id(comment_id)
        ));
        let raw: GlAward = self
            .http
            .post_json(
                &path,
                &Body {
                    name: Self::to_gitlab_emoji(content),
                },
            )
            .await?;
        Ok(Reaction {
            id: Some(raw.id.to_string()),
            content: normalize_reaction_content(&raw.name),
            user: raw.user.map(GlUser::into_model),
            created_at: raw.created_at,
        })
    }

    async fn remove_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        reaction: &str,
        is_pr: bool,
    ) -> Result<()> {
        let kind = if is_pr { "merge_requests" } else { "issues" };
        let trimmed = reaction.trim();
        let award_id = if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
            trimmed.to_string()
        } else {
            let reactions = self
                .list_comment_reactions(number, comment_id, is_pr)
                .await?;
            self.own_reaction(reactions, trimmed, &format!("comment {comment_id}"))
                .await?
        };
        let path = self.project_path(&format!(
            "/{kind}/{number}/notes/{}/award_emoji/{}",
            encode_id(comment_id),
            encode_id(&award_id)
        ));
        self.http.delete(&path).await
    }

    async fn list_pr_review_threads(&self, number: u64) -> Result<Vec<ReviewThread>> {
        #[derive(Deserialize)]
        struct GlPosition {
            new_path: Option<String>,
            old_path: Option<String>,
            new_line: Option<u64>,
            old_line: Option<u64>,
        }
        #[derive(Deserialize)]
        struct GlDiscussionNote {
            id: u64,
            body: String,
            /// Written by GitLab, such as "changed this line in version 2 of the diff".
            #[serde(default)]
            system: bool,
            author: GlUser,
            created_at: DateTime<Utc>,
            updated_at: Option<DateTime<Utc>>,
            #[serde(default)]
            resolvable: bool,
            #[serde(default)]
            resolved: bool,
            position: Option<GlPosition>,
        }
        #[derive(Deserialize)]
        struct GlDiscussion {
            id: String,
            #[serde(default)]
            individual_note: bool,
            #[serde(default)]
            notes: Vec<GlDiscussionNote>,
        }
        let path = self.project_path(&format!("/merge_requests/{number}/discussions"));
        let raw: Vec<GlDiscussion> = self.http.paginate_next_page(&path, &[], None).await?;
        let mut threads = Vec::new();
        for mut disc in raw {
            disc.notes.retain(|n| !n.system);
            if disc.notes.is_empty() {
                continue;
            }
            let has_resolvable = disc.notes.iter().any(|n| n.resolvable);
            let has_position = disc.notes.iter().any(|n| n.position.is_some());
            if disc.individual_note && !has_resolvable && !has_position {
                continue;
            }
            let first_pos = disc.notes.iter().find_map(|n| n.position.as_ref());
            let file_path =
                first_pos.and_then(|p| p.new_path.clone().or_else(|| p.old_path.clone()));
            let line = first_pos.and_then(|p| p.new_line.or(p.old_line));
            let is_resolved = has_resolvable
                && disc
                    .notes
                    .iter()
                    .filter(|n| n.resolvable)
                    .all(|n| n.resolved);
            let comments = disc
                .notes
                .into_iter()
                .map(|n| Comment {
                    id: n.id.to_string(),
                    body: n.body,
                    author: n.author.into_model(),
                    created_at: n.created_at,
                    updated_at: n.updated_at,
                    reply_to: None,
                    url: None,
                })
                .collect();
            threads.push(ReviewThread {
                id: disc.id,
                path: file_path,
                line,
                is_resolved,
                is_outdated: false,
                comments,
            });
        }
        Ok(threads)
    }

    async fn reply_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        body: &str,
    ) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let path = self.project_path(&format!(
            "/merge_requests/{number}/discussions/{}/notes",
            encode_id(thread_id)
        ));
        let raw: GlNote = self.http.post_json(&path, &Body { body }).await?;
        let mut c = raw.into_model();
        c.reply_to = Some(thread_id.to_string());
        Ok(c)
    }

    async fn resolve_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        resolved: bool,
    ) -> Result<()> {
        #[derive(Serialize)]
        struct Body {
            resolved: bool,
        }
        let path = self.project_path(&format!(
            "/merge_requests/{number}/discussions/{}",
            encode_id(thread_id)
        ));
        self.http.put_empty(&path, &Body { resolved }).await
    }

    async fn request_json(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value> {
        self.http.request_json(method, path, body).await
    }

    async fn commit_files(&self, req: &CommitFiles) -> Result<Commit> {
        #[derive(Serialize)]
        struct Action {
            action: &'static str,
            file_path: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            content: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            encoding: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            last_commit_id: Option<String>,
        }
        let head = confirm_branch(&req.expected_head_sha, &self.get_branch(&req.branch).await?)?;
        // GitLab does not compare the head of the branch, only the last commit of each file.
        let actions = map_concurrent(req.changes.clone(), |change| {
            let http = self.http.clone();
            let api_path =
                self.project_path(&format!("/repository/files/{}", encode_id(change.path())));
            let query = [("ref", head.clone())];
            async move {
                let existing: Option<GlRepoFile> = match http.get_json(&api_path, &query).await {
                    Ok(file) => Some(file),
                    Err(Error::NotFound(_)) => None,
                    Err(err) => return Err(err),
                };
                let exists = existing.is_some();
                let last_commit_id = match existing {
                    Some(file) => Some(file.last_commit_id.ok_or_else(|| Error::Decode {
                        context: format!("file '{}'", change.path()),
                        message: "missing last_commit_id".to_string(),
                    })?),
                    None => None,
                };
                Ok(match change {
                    FileChange::Write { path, content } => Action {
                        action: if exists { "update" } else { "create" },
                        file_path: path,
                        content: Some(BASE64.encode(content)),
                        encoding: Some("base64"),
                        last_commit_id,
                    },
                    FileChange::Delete { path } if !exists => {
                        return Err(Error::Validation(format!(
                            "cannot delete '{path}': there is no such file"
                        )));
                    }
                    FileChange::Delete { path } => Action {
                        action: "delete",
                        file_path: path,
                        content: None,
                        encoding: None,
                        last_commit_id,
                    },
                })
            }
        })
        .await?;
        let committed: Result<GlCommit> = self
            .http
            .post_json(
                &self.project_path("/repository/commits"),
                &serde_json::json!({
                    "branch": req.branch, "commit_message": req.message, "actions": actions
                }),
            )
            .await;
        let current = async { self.get_branch(&req.branch).await.map(|b| Some(b.sha)) };
        explain_refusal(committed, Some(&head), None, current)
            .await
            .map(GlCommit::into_model)
    }

    async fn upsert_file(
        &self,
        path: &str,
        branch: &str,
        content: &[u8],
        message: &str,
        existing_sha: Option<&str>,
    ) -> Result<()> {
        #[derive(Serialize)]
        struct Body<'a> {
            branch: &'a str,
            content: String,
            encoding: &'static str,
            commit_message: &'a str,
        }
        let api_path = self.project_path(&format!(
            "/repository/files/{}",
            encode_id(path.trim_matches('/'))
        ));
        let body = Body {
            branch,
            content: BASE64.encode(content),
            encoding: "base64",
            commit_message: message,
        };
        if existing_sha.is_some() {
            let _: serde_json::Value = self.http.put_json(&api_path, &body).await?;
        } else {
            let _: serde_json::Value = self.http.post_json(&api_path, &body).await?;
        }
        Ok(())
    }

    async fn delete_file(
        &self,
        path: &str,
        branch: &str,
        message: &str,
        _existing_sha: Option<&str>,
    ) -> Result<()> {
        #[derive(Serialize)]
        struct Body<'a> {
            branch: &'a str,
            commit_message: &'a str,
        }
        let api_path = self.project_path(&format!(
            "/repository/files/{}",
            encode_id(path.trim_matches('/'))
        ));
        self.http
            .delete_with_body(
                &api_path,
                Some(&Body {
                    branch,
                    commit_message: message,
                }),
            )
            .await
    }
}

/// GitLab user or group owner provider.
pub struct GitLabOwner {
    http: HttpClient,
    owner_ref: OwnerRef,
}

impl GitLabOwner {
    pub fn new(owner_ref: OwnerRef, opts: &ClientOptions) -> Result<Self> {
        let token = resolve_token(
            ForgeKind::GitLab,
            &owner_ref.host,
            owner_ref.is_default_host,
            opts,
        );
        let http = HttpClient::new(
            &owner_ref.api_base_url,
            AuthScheme::PrivateToken,
            token,
            HeaderMap::new(),
            opts,
        )?;
        Ok(Self { http, owner_ref })
    }

    async fn list_repository_summaries_graphql(
        &self,
        opts: &crate::model::ListRepoSummariesOpts,
    ) -> Result<Option<Vec<crate::model::RepoSummary>>> {
        let gql_url = self
            .owner_ref
            .api_base_url
            .strip_suffix("/api/v4")
            .map(|origin| format!("{origin}/api/graphql"))
            .unwrap_or_else(|| "/api/graphql".to_string());

        let prs_limit = opts.max_prs_per_repo.clamp(0, 25);
        let issues_limit = opts.max_issues_per_repo.clamp(0, 25);
        let pipelines_limit = opts.max_workflows_per_repo.clamp(1, 15);
        let page_size = opts.limit.map(|l| l.clamp(1, 20)).unwrap_or(20);

        let project_fields = format!(
            r#"
            pageInfo {{ hasNextPage endCursor }}
            nodes {{
                fullPath
                description
                visibility
                archived
                isForked
                webUrl
                httpUrlToRepo
                starCount
                forksCount
                openIssuesCount
                topics
                createdAt
                lastActivityAt
                languages {{ name }}
                repository {{ rootRef }}
                releases(first: 1) {{
                    nodes {{
                        tagName
                        name
                        releasedAt
                        commit {{ sha }}
                        links {{ selfUrl }}
                    }}
                }}
                pipelines(first: {pipelines_limit}) {{
                    nodes {{
                        id
                        iid
                        status
                        ref
                        sha
                        path
                        createdAt
                        updatedAt
                    }}
                }}
                mergeRequests(state: opened, first: {prs_limit}) {{
                    count
                    nodes {{
                        iid
                        title
                        draft
                        updatedAt
                        webUrl
                        author {{ username }}
                        headPipeline {{ status }}
                    }}
                }}
                issues(state: opened, first: {issues_limit}) {{
                    count
                    nodes {{
                        iid
                        title
                        updatedAt
                        webUrl
                        confidential
                        author {{ username }}
                        labels {{ nodes {{ title color description }} }}
                    }}
                }}
            }}"#
        );

        let query = format!(
            r#"query($fullPath: ID!, $first: Int!, $after: String) {{
                group(fullPath: $fullPath) {{
                    projects(first: $first, after: $after, includeSubgroups: false) {{
                        {project_fields}
                    }}
                }}
                namespace(fullPath: $fullPath) {{
                    projects(first: $first, after: $after) {{
                        {project_fields}
                    }}
                }}
            }}"#
        );

        let mut summaries = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors = std::collections::HashSet::new();
        let mut matched_root = false;

        loop {
            // The first page can be all forks.
            let first = if cursor.is_none() { page_size } else { 20 };
            let payload = serde_json::json!({
                "query": query,
                "variables": {
                    "fullPath": self.owner_ref.name,
                    "first": first,
                    "after": cursor,
                }
            });
            let resp: serde_json::Value = self.http.post_json(&gql_url, &payload).await?;
            if let Some(errors) = resp.get("errors").and_then(|e| e.as_array())
                && !errors.is_empty()
                && resp.get("data").is_none_or(serde_json::Value::is_null)
            {
                return Ok(None);
            }

            let conn = ["group", "namespace"].into_iter().find_map(|root| {
                resp.pointer(&format!("/data/{root}/projects"))
                    .filter(|v| !v.is_null())
                    .map(|conn| (root, conn))
            });
            let Some((root, conn)) = conn else {
                break;
            };
            matched_root = true;

            let nodes = conn
                .get("nodes")
                .and_then(|n| n.as_array())
                .cloned()
                .unwrap_or_default();
            // Nothing readable: let the REST calls find out why.
            if graphql_errors(&resp).is_some() && nodes.iter().all(serde_json::Value::is_null) {
                return Ok(None);
            }
            for (index, node) in nodes.into_iter().enumerate() {
                if node.is_null() {
                    tracing::warn!(owner = %self.owner_ref.name, index, "unreadable project left out");
                    continue;
                }
                if let Some(mut summary) =
                    parse_gitlab_gql_project_summary(&node, &self.owner_ref.web_base_url)
                {
                    if let Some(errors) = graphql_errors(&resp) {
                        attribute_graphql_errors(errors, root, index, &mut summary.warnings);
                    }
                    if !opts.include_archived && summary.info.archived {
                        continue;
                    }
                    if opts.exclude_forks && summary.info.fork {
                        continue;
                    }
                    summaries.push(summary);
                    if let Some(limit) = opts.limit
                        && summaries.len() >= limit
                    {
                        return Ok(Some(summaries));
                    }
                }
            }

            let has_next = conn
                .pointer("/pageInfo/hasNextPage")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let next_cursor = conn
                .pointer("/pageInfo/endCursor")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            if !has_next {
                break;
            }
            match next_cursor {
                Some(c) if seen_cursors.insert(c.clone()) => cursor = Some(c),
                _ => break,
            }
        }

        if !matched_root {
            return Ok(None);
        }
        Ok(Some(summaries))
    }
}

#[async_trait]
impl ForgeOwner for GitLabOwner {
    fn forge(&self) -> ForgeKind {
        ForgeKind::GitLab
    }

    fn name(&self) -> &str {
        &self.owner_ref.name
    }

    fn open_repository(&self, owner: &str, name: &str) -> Result<crate::repository::Repository> {
        let repo_ref = self.owner_ref.repo_ref_with_owner(owner, name);
        let provider = GitLabRepository::from_http(self.http.clone(), repo_ref);
        Ok(crate::repository::Repository::new(std::sync::Arc::new(
            provider,
        )))
    }

    async fn list_repository_summaries(
        &self,
        opts: &crate::model::ListRepoSummariesOpts,
    ) -> Result<Vec<crate::model::RepoSummary>> {
        match self.list_repository_summaries_graphql(opts).await {
            Ok(Some(summaries)) => Ok(summaries),
            Ok(None) | Err(_) => crate::owner::default_list_repository_summaries(self, opts).await,
        }
    }

    async fn get_user(&self) -> Result<User> {
        if !self.owner_ref.name.contains('/') {
            let users: Vec<GlUser> = self
                .http
                .get_json("/users", &[("username", self.owner_ref.name.clone())])
                .await?;
            if let Some(u) = users.into_iter().next() {
                return Ok(u.into_model());
            }
        }
        let path = format!("/groups/{}", encode_id(&self.owner_ref.name));
        let group: GlGroup = self.http.get_json(&path, &[]).await?;
        Ok(group.into_user())
    }

    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        let group_path = format!("/groups/{}/projects", encode_id(&self.owner_ref.name));
        match self
            .http
            .paginate_next_page::<GlProject>(&group_path, &[], opts.limit)
            .await
        {
            Ok(projects) => Ok(projects.into_iter().map(GlProject::into_model).collect()),
            Err(Error::NotFound(_)) => {
                let user_path = format!("/users/{}/projects", encode_id(&self.owner_ref.name));
                let projects: Vec<GlProject> = self
                    .http
                    .paginate_next_page(&user_path, &[], opts.limit)
                    .await?;
                Ok(projects.into_iter().map(GlProject::into_model).collect())
            }
            Err(e) => Err(e),
        }
    }

    async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo> {
        #[derive(Serialize)]
        struct Body<'a> {
            name: &'a str,
            description: &'a str,
            visibility: &'static str,
            #[serde(skip_serializing_if = "Option::is_none")]
            namespace_id: Option<u64>,
        }
        let group_path = format!("/groups/{}", encode_gitlab_segment(&self.owner_ref.name));
        let namespace_id = match self.http.get_json::<GlGroup>(&group_path, &[]).await {
            Ok(group) => Some(group.id.ok_or_else(|| Error::Decode {
                context: format!("GitLab group '{}'", self.owner_ref.name),
                message: "missing group id".to_string(),
            })?),
            Err(Error::NotFound(_)) => {
                let me: GlUser = self.http.get_json("/user", &[]).await?;
                if !me.username.eq_ignore_ascii_case(&self.owner_ref.name) {
                    return Err(Error::NotFound(format!(
                        "GitLab group '{}' not found and authenticated user is '{}'",
                        self.owner_ref.name, me.username
                    )));
                }
                None
            }
            Err(e) => return Err(e),
        };
        let body = Body {
            name: &req.name,
            description: &req.description,
            visibility: if req.private { "private" } else { "public" },
            namespace_id,
        };
        let raw: GlProject = self.http.post_json("/projects", &body).await?;
        Ok(raw.into_model())
    }

    async fn delete_repository(&self, name: &str) -> Result<()> {
        let full = format!("{}/{}", self.owner_ref.name, name);
        let path = format!("/projects/{}", encode_gitlab_segment(&full));
        self.http.delete(&path).await
    }
}

fn aggregate_status(states: &[CommitStatusState]) -> CommitStatusState {
    if states.is_empty() {
        return CommitStatusState::Unknown;
    }
    if states
        .iter()
        .any(|s| matches!(s, CommitStatusState::Failure | CommitStatusState::Error))
    {
        return CommitStatusState::Failure;
    }
    if states
        .iter()
        .any(|s| matches!(s, CommitStatusState::Pending))
    {
        return CommitStatusState::Pending;
    }
    if states
        .iter()
        .all(|s| matches!(s, CommitStatusState::Success))
    {
        return CommitStatusState::Success;
    }
    CommitStatusState::Unknown
}

fn count_diff_lines(patch: &str) -> (u64, u64) {
    let mut adds = 0u64;
    let mut dels = 0u64;
    // Older servers write the `---` and `+++` lines, too. In a hunk these are lines of the file.
    for line in patch.lines().skip_while(|l| !l.starts_with("@@")) {
        if line.starts_with('+') {
            adds += 1;
        } else if line.starts_with('-') {
            dels += 1;
        }
    }
    (adds, dels)
}

mod diffs;
mod review;
#[cfg(test)]
mod tests;
mod types;

fn parse_gl_rfc3339_opt(v: Option<&serde_json::Value>) -> Option<chrono::DateTime<chrono::Utc>> {
    v.and_then(|x| x.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&chrono::Utc))
}

fn parse_gitlab_gql_project_summary(
    node: &serde_json::Value,
    web_base_url: &str,
) -> Option<crate::model::RepoSummary> {
    use crate::model::{
        IssueBrief, Label, PullRequestBrief, ReleaseBrief, RepoInfo, RepoSummary, WorkflowRun,
    };

    let full_path = node.get("fullPath")?.as_str()?.to_string();
    // Not the `name` of the API: that is a display name, which no URL contains.
    let (owner, name) = match full_path.rsplit_once('/') {
        Some((o, n)) => (o.to_string(), n.to_string()),
        None => (String::new(), full_path.clone()),
    };
    let html_url = node
        .get("webUrl")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{web_base_url}/{full_path}"));
    let default_branch = node
        .pointer("/repository/rootRef")
        .and_then(|v| v.as_str())
        .unwrap_or("main")
        .to_string();
    let languages: Vec<String> = node
        .get("languages")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|l| l.get("name").and_then(|n| n.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let primary_language = languages.first().cloned();
    let topics: Vec<String> = node
        .get("topics")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let open_issue_count = node
        .pointer("/issues/count")
        .and_then(|v| v.as_u64())
        .or_else(|| node.get("openIssuesCount").and_then(|v| v.as_u64()))
        .unwrap_or(0);
    let last_activity = parse_gl_rfc3339_opt(node.get("lastActivityAt"));
    let visibility = node
        .get("visibility")
        .and_then(|v| v.as_str())
        .unwrap_or("private");

    let info = RepoInfo {
        owner,
        name,
        full_name: full_path,
        description: node
            .get("description")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        default_branch: default_branch.clone(),
        private: visibility != "public",
        archived: node
            .get("archived")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        fork: node
            .get("isForked")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        stars: node.get("starCount").and_then(|v| v.as_u64()).unwrap_or(0),
        forks: node.get("forksCount").and_then(|v| v.as_u64()).unwrap_or(0),
        open_issues_count: open_issue_count,
        language: primary_language,
        topics,
        license: None,
        html_url: html_url.clone(),
        clone_url: node
            .get("httpUrlToRepo")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        edit_base_uri: format!("{html_url}/-/blob/{default_branch}"),
        created_at: parse_gl_rfc3339_opt(node.get("createdAt")),
        updated_at: last_activity,
        pushed_at: last_activity,
    };

    let latest_release = node
        .pointer("/releases/nodes/0")
        .filter(|v| !v.is_null())
        .and_then(|rel| {
            let tag_name = rel.get("tagName")?.as_str()?.to_string();
            Some(ReleaseBrief {
                tag_name,
                name: rel.get("name").and_then(|v| v.as_str()).map(str::to_string),
                prerelease: false,
                commit_sha: rel
                    .pointer("/commit/sha")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                published_at: parse_gl_rfc3339_opt(rel.get("releasedAt")),
                url: rel
                    .pointer("/links/selfUrl")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
            })
        });

    // Prefer pipelines on the default branch; fall back to latest overall pipeline
    let all_pipelines: Vec<WorkflowRun> = node
        .pointer("/pipelines/nodes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let raw_id = p.get("id")?.as_str()?;
                    let id = raw_id.rsplit('/').next().unwrap_or(raw_id).to_string();
                    let status_raw = p
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .to_ascii_lowercase();
                    let branch = p.get("ref").and_then(|v| v.as_str()).map(str::to_string);
                    let path_rel = p.get("path").and_then(|v| v.as_str());
                    let url = path_rel.map(|rel| format!("{web_base_url}{rel}"));
                    let conclusion = match status_raw.as_str() {
                        "success" => Some("success".to_string()),
                        "failed" => Some("failure".to_string()),
                        "canceled" | "cancelled" => Some("cancelled".to_string()),
                        "skipped" => Some("skipped".to_string()),
                        _ => None,
                    };
                    Some(WorkflowRun {
                        id,
                        workflow_id: "pipeline".to_string(),
                        name: "GitLab CI".to_string(),
                        status: status_raw,
                        conclusion,
                        branch,
                        commit_sha: p.get("sha").and_then(|v| v.as_str()).map(str::to_string),
                        run_number: p
                            .get("iid")
                            .and_then(|v| v.as_str())
                            .and_then(|s| s.parse::<u64>().ok()),
                        url,
                        logs_url: None,
                        created_at: parse_gl_rfc3339_opt(p.get("createdAt")),
                        updated_at: parse_gl_rfc3339_opt(p.get("updatedAt")),
                        started_at: None,
                        completed_at: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let default_branch_pipelines: Vec<WorkflowRun> = all_pipelines
        .iter()
        .filter(|p| p.branch.as_deref() == Some(default_branch.as_str()))
        .take(1)
        .cloned()
        .collect();
    let workflows = if !default_branch_pipelines.is_empty() {
        default_branch_pipelines
    } else {
        all_pipelines.into_iter().take(1).collect()
    };

    let ci_state =
        crate::owner::aggregate_workflow_ci_state(&workflows, CommitStatusState::Unknown);

    let open_pr_count = node
        .pointer("/mergeRequests/count")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let open_prs: Vec<PullRequestBrief> = node
        .pointer("/mergeRequests/nodes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|mr| {
                    let number = mr.get("iid")?.as_str()?.parse::<u64>().ok()?;
                    let title = mr.get("title")?.as_str()?.to_string();
                    let ci = mr
                        .pointer("/headPipeline/status")
                        .and_then(|v| v.as_str())
                        .map(CommitStatusState::parse_loose)
                        .unwrap_or(CommitStatusState::Unknown);
                    Some(PullRequestBrief {
                        number,
                        title,
                        draft: mr.get("draft").and_then(|v| v.as_bool()).unwrap_or(false),
                        author: mr
                            .pointer("/author/username")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        review_decision: None,
                        ci_state: ci,
                        updated_at: parse_gl_rfc3339_opt(mr.get("updatedAt")),
                        visibility: None,
                        url: mr
                            .get("webUrl")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let open_issues: Vec<IssueBrief> = node
        .pointer("/issues/nodes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|iss| {
                    let number = iss.get("iid")?.as_str()?.parse::<u64>().ok()?;
                    let title = iss.get("title")?.as_str()?.to_string();
                    let labels = iss
                        .pointer("/labels/nodes")
                        .and_then(|v| v.as_array())
                        .map(|ls| {
                            ls.iter()
                                .filter_map(|l| {
                                    Some(Label {
                                        name: l.get("title")?.as_str()?.to_string(),
                                        color: l
                                            .get("color")
                                            .and_then(|c| c.as_str())
                                            .unwrap_or_default()
                                            .trim_start_matches('#')
                                            .to_string(),
                                        description: l
                                            .get("description")
                                            .and_then(|d| d.as_str())
                                            .unwrap_or_default()
                                            .to_string(),
                                        url: None,
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(IssueBrief {
                        number,
                        title,
                        author: iss
                            .pointer("/author/username")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        labels,
                        updated_at: parse_gl_rfc3339_opt(iss.get("updatedAt")),
                        visibility: issue_visibility(
                            iss.get("confidential").and_then(|v| v.as_bool()),
                        ),
                        url: iss
                            .get("webUrl")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Some(RepoSummary {
        forge: ForgeKind::GitLab,
        info,
        languages,
        head_commit: None,
        ci_state,
        workflows,
        latest_release,
        unreleased_commits: None,
        unreleased_capped: false,
        open_pr_count,
        open_prs,
        open_issue_count,
        open_issues,
        unchanged: false,
        warnings: Vec::new(),
    })
}
