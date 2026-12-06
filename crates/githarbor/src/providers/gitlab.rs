use std::collections::BTreeMap;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::http::{AuthScheme, HttpClient, encode_segment as encode_id, resolve_token};
use crate::model::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitStats,
    CommitStatus, CommitStatusState, CompareResult, ContributorSort, CreateIssue, CreateLabel,
    CreateMilestone, CreatePullRequest, CreatePullRequestReviewComment, CreateRelease,
    CreateRepoRequest, DiffFile, DispatchWorkflow, FileContent, FileEntry, FileKind, ForgeKind,
    GetLatestReleaseOpts, Issue, IssueState, IssueStateFilter, Label, LanguageStats, LanguageUnit,
    ListCommitsOpts, ListContributorsOpts, ListIssuesOpts, ListOwnerReposOpts,
    ListPullRequestsOpts, ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod, MergePullRequest,
    Milestone, PullRequest, PullRequestState, PullRequestStateFilter, RateLimit, Reaction, Release,
    RepoInfo, ReviewEvent, SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts, StatusCheck,
    SubmitReview, Tag, UpdateIssue, UpdatePullRequest, UploadReleaseAsset, User, Workflow,
    WorkflowJob, WorkflowRun, normalize_reaction_content,
};
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};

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
        let project_id = encode_id(&full);
        Ok(Self {
            http,
            repo_ref,
            project_id,
        })
    }

    fn project_path(&self, suffix: &str) -> String {
        format!("/projects/{}{suffix}", self.project_id)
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

    async fn remove_award_emoji(&self, kind: &str, number: u64, reaction: &str) -> Result<()> {
        let trimmed = reaction.trim();
        let award_id = if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
            trimmed.to_string()
        } else {
            let target = normalize_reaction_content(trimmed);
            let awards = self.list_award_emoji(kind, number).await?;
            let matches: Vec<Reaction> =
                awards.into_iter().filter(|r| r.content == target).collect();
            let chosen = if matches.len() > 1 {
                let me: Option<GlUser> = self.http.get_json("/user", &[]).await.ok();
                let my_username = me.map(|u| u.username);
                matches
                    .iter()
                    .find(|r| {
                        my_username.as_deref().is_some_and(|u_name| {
                            r.user.as_ref().is_some_and(|u| u.username == u_name)
                        })
                    })
                    .or_else(|| matches.first())
            } else {
                matches.first()
            };
            chosen
                .and_then(|r| r.id.clone())
                .ok_or_else(|| Error::NotFound(format!("reaction '{reaction}' on #{number}")))?
        };
        let path = self.project_path(&format!(
            "/{kind}/{number}/award_emoji/{}",
            encode_id(&award_id)
        ));
        self.http.delete(&path).await
    }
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
        let order = match opts.sort_by {
            ContributorSort::Commits => "commits",
            ContributorSort::Name => "name",
        };
        let query = vec![
            ("order_by", order.to_string()),
            ("sort", "desc".to_string()),
        ];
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
        let sha = raw
            .first()
            .and_then(|s| s.sha.clone())
            .unwrap_or_else(|| git_ref.to_string());
        let checks: Vec<StatusCheck> = raw
            .into_iter()
            .map(|s| StatusCheck {
                context: s.name,
                state: CommitStatusState::parse_loose(&s.status),
                description: s.description,
                target_url: s.target_url,
                created_at: s.created_at,
                updated_at: s.finished_at,
            })
            .collect();
        let state = aggregate_status(&checks);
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
                let status = if d.new_file.unwrap_or(false) {
                    "added"
                } else if d.deleted_file.unwrap_or(false) {
                    "removed"
                } else if d.renamed_file.unwrap_or(false) {
                    "renamed"
                } else {
                    "modified"
                };
                DiffFile {
                    path: d.new_path,
                    status: status.to_string(),
                    additions: adds,
                    deletions: dels,
                    patch: d.diff,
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
                let kind = match e.kind.as_str() {
                    "tree" => FileKind::Dir,
                    "commit" => FileKind::Submodule,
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
        let has_client_filter = opts.path.is_some() || opts.extension.is_some();
        let fetch_limit = if has_client_filter { None } else { opts.limit };
        let raw: Vec<GlBlobSearchHit> = self
            .http
            .paginate_next_page(&self.project_path("/search"), &params, fetch_limit)
            .await?;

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

        let web_base = self.repo_ref.web_base_url.trim_end_matches('/');
        let mut results: Vec<CodeSearchResult> = raw
            .into_iter()
            .filter_map(|h| {
                let path = h.path.or(h.filename)?;
                if let Some(ref pf) = path_filter
                    && !path.starts_with(pf.as_str())
                    && !path.contains(pf.as_str())
                {
                    return None;
                }
                if let Some(ref ef) = ext_filter
                    && !path.to_ascii_lowercase().ends_with(ef.as_str())
                {
                    return None;
                }
                let name = h
                    .basename
                    .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(&path).to_string());
                let url = h.git_ref.as_deref().map(|r| {
                    let base = format!(
                        "{web_base}/{}/{}/-/blob/{r}/{path}",
                        self.repo_ref.owner, self.repo_ref.name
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

        if let Some(max) = opts.limit {
            results.truncate(max);
        }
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
        }
        let labels = if req.labels.is_empty() {
            None
        } else {
            Some(req.labels.join(","))
        };
        let body = Body {
            title: &req.title,
            description: &req.body,
            labels,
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
        }
        let body = Body {
            title: req.title.as_deref(),
            description: req.body.as_deref(),
            state_event: req.state.map(|s| match s {
                IssueState::Open => "reopen",
                IssueState::Closed => "close",
            }),
            labels: req.labels.as_ref().map(|l| l.join(",")),
        };
        let path = self.project_path(&format!("/issues/{number}"));
        let raw: GlIssue = self.http.put_json(&path, &body).await?;
        Ok(raw.into_model())
    }

    async fn list_issue_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let path = self.project_path(&format!("/issues/{number}/notes"));
        let raw: Vec<GlNote> = self.http.paginate_next_page(&path, &[], None).await?;
        Ok(raw.into_iter().map(GlNote::into_model).collect())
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
        let path = self.project_path(&format!("/merge_requests/{number}"));
        let raw: GlMergeRequest = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>> {
        let state = match opts.state {
            PullRequestStateFilter::Open => "opened",
            PullRequestStateFilter::Closed => "closed",
            PullRequestStateFilter::All => "all",
        };
        let mut query = vec![("state", state.to_string())];
        if let Some(ref branch) = opts.head_branch {
            query.push(("source_branch", branch.clone()));
        }
        let raw: Vec<GlMergeRequest> = self
            .http
            .paginate_next_page(&self.project_path("/merge_requests"), &query, opts.limit)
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
        let title = if req.draft && !req.title.starts_with("Draft:") {
            format!("Draft: {}", req.title)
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
        let body = Body {
            title: req.title.as_deref(),
            description: req.body.as_deref(),
            state_event: req.state.map(|s| match s {
                IssueState::Open => "reopen",
                IssueState::Closed => "close",
            }),
            target_branch: req.base_branch.as_deref(),
        };
        let path = self.project_path(&format!("/merge_requests/{number}"));
        let raw: GlMergeRequest = self.http.put_json(&path, &body).await?;
        Ok(raw.into_model())
    }

    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        let path = self.project_path(&format!("/merge_requests/{number}/diffs"));
        let raw: Vec<GlDiff> = self.http.paginate_next_page(&path, &[], None).await?;
        Ok(raw
            .into_iter()
            .map(|d| {
                let (adds, dels) = count_diff_lines(d.diff.as_deref().unwrap_or(""));
                let status = if d.new_file.unwrap_or(false) {
                    "added"
                } else if d.deleted_file.unwrap_or(false) {
                    "removed"
                } else if d.renamed_file.unwrap_or(false) {
                    "renamed"
                } else {
                    "modified"
                };
                DiffFile {
                    path: d.new_path,
                    status: status.to_string(),
                    additions: adds,
                    deletions: dels,
                    patch: d.diff,
                }
            })
            .collect())
    }

    async fn get_pr_diff(&self, number: u64) -> Result<String> {
        let files = self.list_pr_files(number).await?;
        let mut out = String::new();
        for f in files {
            out.push_str(&format!("--- a/{0}\n+++ b/{0}\n", f.path));
            if let Some(patch) = f.patch {
                out.push_str(&patch);
                if !patch.ends_with('\n') {
                    out.push('\n');
                }
            }
        }
        Ok(out)
    }

    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let path = self.project_path(&format!("/merge_requests/{number}/notes"));
        let raw: Vec<GlNote> = self.http.paginate_next_page(&path, &[], None).await?;
        Ok(raw.into_iter().map(GlNote::into_model).collect())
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
        // Fetch MR diff_refs so GitLab accepts the positioned discussion note
        let mr_path = self.project_path(&format!("/merge_requests/{}", req.number));
        let mr: GlMergeRequest = self.http.get_json(&mr_path, &[]).await?;
        let diff_refs = mr.diff_refs.unwrap_or_default();

        #[derive(Serialize)]
        struct Position<'a> {
            position_type: &'static str,
            base_sha: String,
            start_sha: String,
            head_sha: &'a str,
            new_path: &'a str,
            new_line: u64,
        }
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
            position: Position<'a>,
        }
        #[derive(Deserialize)]
        struct DiscussionResp {
            notes: Vec<GlNote>,
        }

        let body = Body {
            body: &req.body,
            position: Position {
                position_type: "text",
                base_sha: diff_refs.base_sha.unwrap_or_else(|| req.commit_id.clone()),
                start_sha: diff_refs.start_sha.unwrap_or_else(|| req.commit_id.clone()),
                head_sha: &req.commit_id,
                new_path: &req.path,
                new_line: req.line,
            },
        };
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

    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        if matches!(req.event, ReviewEvent::Approve) {
            let approve_path = self.project_path(&format!("/merge_requests/{number}/approve"));
            self.http.post_empty(&approve_path, None).await?;
            if req.body.trim().is_empty() {
                return Ok(Comment {
                    id: format!("approve-{number}"),
                    body: "Approved".to_string(),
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
                });
            }
        }
        let body_text = if matches!(req.event, ReviewEvent::RequestChanges)
            && !req.body.starts_with("Changes requested:")
        {
            format!("Changes requested: {}", req.body)
        } else {
            req.body.clone()
        };
        self.add_pr_comment(number, &body_text).await
    }

    async fn merge_pull_request(&self, number: u64, req: &MergePullRequest) -> Result<()> {
        #[derive(Serialize)]
        struct Body<'a> {
            squash: bool,
            should_remove_source_branch: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            merge_commit_message: Option<&'a str>,
        }
        let path = self.project_path(&format!("/merge_requests/{number}/merge"));
        self.http
            .put_empty(
                &path,
                &Body {
                    squash: matches!(req.method, MergeMethod::Squash),
                    should_remove_source_branch: req.delete_branch,
                    merge_commit_message: req
                        .commit_message
                        .as_deref()
                        .or(req.commit_title.as_deref()),
                },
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
        let link_path = self.project_path(&format!(
            "/releases/{}/assets/links",
            encode_id(&req.tag_name)
        ));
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
        let mut query = Vec::new();
        if let Some(ref branch) = opts.branch {
            query.push(("ref", branch.clone()));
        }
        if let Some(ref status) = opts.status {
            query.push(("status", status.clone()));
        }
        let raw: Vec<GlPipeline> = self
            .http
            .paginate_next_page(&self.project_path("/pipelines"), &query, opts.limit)
            .await?;
        Ok(raw.into_iter().map(GlPipeline::into_workflow_run).collect())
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

    async fn dispatch_workflow(&self, req: &DispatchWorkflow) -> Result<()> {
        let variables: Vec<serde_json::Value> = req
            .inputs
            .iter()
            .map(|(k, v)| serde_json::json!({ "key": k, "value": v }))
            .collect();
        let mut payload = serde_json::json!({ "ref": req.git_ref });
        if !variables.is_empty() {
            payload["variables"] = serde_json::Value::Array(variables);
        }
        self.http
            .post_empty(&self.project_path("/pipeline"), Some(&payload))
            .await
    }

    async fn rerun_workflow_run(&self, run_id: &str, _failed_only: bool) -> Result<()> {
        let path = self.project_path(&format!("/pipelines/{}/retry", encode_id(run_id)));
        self.http.post_empty(&path, None).await
    }

    async fn cancel_workflow_run(&self, run_id: &str) -> Result<()> {
        let path = self.project_path(&format!("/pipelines/{}/cancel", encode_id(run_id)));
        self.http.post_empty(&path, None).await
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
        let path = self.project_path(&format!("/labels/{}", encode_id(name)));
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

    async fn request_json(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value> {
        self.http.request_json(method, path, body).await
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
}

#[async_trait]
impl ForgeOwner for GitLabOwner {
    fn forge(&self) -> ForgeKind {
        ForgeKind::GitLab
    }

    fn name(&self) -> &str {
        &self.owner_ref.name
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
        }
        let body = Body {
            name: &req.name,
            description: &req.description,
            visibility: if req.private { "private" } else { "public" },
        };
        let raw: GlProject = self.http.post_json("/projects", &body).await?;
        Ok(raw.into_model())
    }

    async fn delete_repository(&self, name: &str) -> Result<()> {
        let full = format!("{}/{}", self.owner_ref.name, name);
        let path = format!("/projects/{}", encode_id(&full));
        self.http.delete(&path).await
    }
}

fn aggregate_status(checks: &[StatusCheck]) -> CommitStatusState {
    if checks.is_empty() {
        return CommitStatusState::Unknown;
    }
    if checks.iter().any(|c| {
        matches!(
            c.state,
            CommitStatusState::Failure | CommitStatusState::Error
        )
    }) {
        return CommitStatusState::Failure;
    }
    if checks
        .iter()
        .any(|c| matches!(c.state, CommitStatusState::Pending))
    {
        return CommitStatusState::Pending;
    }
    if checks
        .iter()
        .all(|c| matches!(c.state, CommitStatusState::Success))
    {
        return CommitStatusState::Success;
    }
    CommitStatusState::Unknown
}

fn count_diff_lines(patch: &str) -> (u64, u64) {
    let mut adds = 0u64;
    let mut dels = 0u64;
    for line in patch.lines() {
        if line.starts_with('+') && !line.starts_with("+++") {
            adds += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            dels += 1;
        }
    }
    (adds, dels)
}

// ---------------------------------------------------------------------------
// Private minimal GitLab REST v4 DTOs
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct GlNamespace {
    full_path: String,
}

#[derive(Deserialize)]
struct GlProject {
    name: String,
    path_with_namespace: String,
    namespace: Option<GlNamespace>,
    description: Option<String>,
    default_branch: Option<String>,
    visibility: Option<String>,
    archived: Option<bool>,
    forked_from_project: Option<serde_json::Value>,
    star_count: Option<u64>,
    forks_count: Option<u64>,
    open_issues_count: Option<u64>,
    topics: Option<Vec<String>>,
    web_url: String,
    http_url_to_repo: Option<String>,
    created_at: Option<DateTime<Utc>>,
    last_activity_at: Option<DateTime<Utc>>,
}

impl GlProject {
    fn into_model(self) -> RepoInfo {
        let default_branch = self.default_branch.unwrap_or_else(|| "main".to_string());
        let owner = self.namespace.map(|n| n.full_path).unwrap_or_else(|| {
            self.path_with_namespace
                .rsplit_once('/')
                .map(|(o, _)| o.to_string())
                .unwrap_or_default()
        });
        let edit_base_uri = format!("-/edit/{default_branch}/");
        RepoInfo {
            owner,
            name: self.name,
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
struct GlUser {
    username: String,
    name: Option<String>,
    email: Option<String>,
    avatar_url: Option<String>,
    bio: Option<String>,
    location: Option<String>,
    organization: Option<String>,
    website_url: Option<String>,
    web_url: Option<String>,
    is_admin: Option<bool>,
    followers: Option<u64>,
    following: Option<u64>,
    created_at: Option<DateTime<Utc>>,
}

impl GlUser {
    fn into_model(self) -> User {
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
struct GlGroup {
    full_path: String,
    name: Option<String>,
    avatar_url: Option<String>,
    description: Option<String>,
    web_url: Option<String>,
    created_at: Option<DateTime<Utc>>,
}

impl GlGroup {
    fn into_user(self) -> User {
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
struct GlContributor {
    name: String,
    email: Option<String>,
}

impl GlContributor {
    fn into_model(self) -> User {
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
struct GlCommitStats {
    additions: u64,
    deletions: u64,
    total: u64,
}

#[derive(Deserialize)]
struct GlCommit {
    id: String,
    message: Option<String>,
    title: Option<String>,
    author_name: Option<String>,
    author_email: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    authored_date: Option<DateTime<Utc>>,
    committer_name: Option<String>,
    committer_email: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    created_at: Option<DateTime<Utc>>,
    parent_ids: Option<Vec<String>>,
    web_url: Option<String>,
    stats: Option<GlCommitStats>,
}

impl GlCommit {
    fn into_model(self) -> Commit {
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
struct GlBranch {
    name: String,
    protected: Option<bool>,
    default: Option<bool>,
    commit: GlCommit,
}

impl GlBranch {
    fn into_model(self) -> Branch {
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
struct GlCompare {
    commits: Vec<GlCommit>,
    diffs: Vec<GlDiff>,
}

#[derive(Deserialize)]
struct GlDiff {
    new_path: String,
    diff: Option<String>,
    new_file: Option<bool>,
    deleted_file: Option<bool>,
    renamed_file: Option<bool>,
}

#[derive(Deserialize)]
struct GlTag {
    name: String,
    message: Option<String>,
    commit: GlCommit,
}

impl GlTag {
    fn into_model(self) -> Tag {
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
struct GlRepoFile {
    file_path: String,
    blob_id: Option<String>,
    last_commit_id: Option<String>,
    size: Option<u64>,
    content: String,
}

#[derive(Deserialize)]
struct GlTreeEntry {
    id: String,
    name: String,
    path: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct GlMilestone {
    title: String,
}

#[derive(Deserialize)]
struct GlIssue {
    iid: u64,
    title: String,
    description: Option<String>,
    state: String,
    author: Option<GlUser>,
    assignees: Option<Vec<GlUser>>,
    labels: Option<Vec<String>>,
    milestone: Option<GlMilestone>,
    user_notes_count: Option<u64>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    web_url: Option<String>,
}

impl GlIssue {
    fn into_model(self) -> Issue {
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
        }
    }
}

#[derive(Deserialize, Default)]
struct GlDiffRefs {
    base_sha: Option<String>,
    start_sha: Option<String>,
}

#[derive(Deserialize)]
struct GlMergeRequest {
    iid: u64,
    title: String,
    description: Option<String>,
    state: String,
    draft: Option<bool>,
    work_in_progress: Option<bool>,
    source_branch: String,
    target_branch: String,
    author: Option<GlUser>,
    assignees: Option<Vec<GlUser>>,
    labels: Option<Vec<String>>,
    merged_by: Option<GlUser>,
    merge_status: Option<String>,
    user_notes_count: Option<u64>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    merged_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    web_url: Option<String>,
    diff_refs: Option<GlDiffRefs>,
}

impl GlMergeRequest {
    fn into_model(self) -> PullRequest {
        let state = match self.state.to_ascii_lowercase().as_str() {
            "merged" => PullRequestState::Merged,
            "closed" => PullRequestState::Closed,
            _ => PullRequestState::Open,
        };
        let mergeable = self.merge_status.as_deref().map(|s| s == "can_be_merged");
        PullRequest {
            number: self.iid,
            title: self.title,
            body: self.description.unwrap_or_default(),
            state,
            draft: self.draft.or(self.work_in_progress).unwrap_or(false),
            source_branch: self.source_branch,
            target_branch: self.target_branch,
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
            merged_by: self.merged_by.map(GlUser::into_model),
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
        }
    }
}

#[derive(Deserialize)]
struct GlNote {
    id: u64,
    body: String,
    author: GlUser,
    created_at: DateTime<Utc>,
    updated_at: Option<DateTime<Utc>>,
}

impl GlNote {
    fn into_model(self) -> Comment {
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

#[derive(Deserialize)]
struct GlReleaseAssets {
    links: Option<Vec<GlReleaseLink>>,
}

#[derive(Deserialize)]
struct GlReleaseLink {
    name: String,
    url: String,
    direct_asset_url: Option<String>,
}

#[derive(Deserialize)]
struct GlUploadResp {
    url: Option<String>,
    full_path: Option<String>,
}

#[derive(Deserialize)]
struct GlBlobSearchHit {
    basename: Option<String>,
    data: Option<String>,
    path: Option<String>,
    filename: Option<String>,
    id: Option<String>,
    #[serde(rename = "ref")]
    git_ref: Option<String>,
    startline: Option<u64>,
}

#[derive(Deserialize)]
struct GlReleaseLinks {
    #[serde(rename = "self")]
    self_url: Option<String>,
}

#[derive(Deserialize)]
struct GlRelease {
    tag_name: String,
    name: Option<String>,
    description: Option<String>,
    upcoming_release: Option<bool>,
    author: Option<GlUser>,
    assets: Option<GlReleaseAssets>,
    created_at: Option<DateTime<Utc>>,
    released_at: Option<DateTime<Utc>>,
    #[serde(rename = "_links")]
    links: Option<GlReleaseLinks>,
}

impl GlRelease {
    fn into_model(self) -> Release {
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
struct GlPipelineSummary {
    id: u64,
    status: String,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct GlPipeline {
    id: u64,
    status: String,
    #[serde(rename = "ref")]
    git_ref: Option<String>,
    sha: Option<String>,
    web_url: Option<String>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
}

impl GlPipeline {
    fn into_workflow_run(self) -> WorkflowRun {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open_url;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn gitlab_nested_subgroup_info_languages_and_mrs() {
        let server = MockServer::start().await;
        let pid = "org%2Fsub%2Fapp";

        Mock::given(method("GET"))
            .and(path(format!("/projects/{pid}")))
            .and(header("PRIVATE-TOKEN", "glpat-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "app",
                "path_with_namespace": "org/sub/app",
                "namespace": {"full_path": "org/sub"},
                "default_branch": "main",
                "visibility": "public",
                "star_count": 12,
                "forks_count": 2,
                "open_issues_count": 1,
                "web_url": "https://gitlab.com/org/sub/app"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path(format!("/projects/{pid}/languages")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"Rust": 82.5, "Python": 17.5})),
            )
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path(format!("/projects/{pid}/merge_requests")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "iid": 9,
                    "title": "Add Rust core",
                    "description": "Nice",
                    "state": "opened",
                    "draft": false,
                    "source_branch": "feat/rust",
                    "target_branch": "main",
                    "merge_status": "can_be_merged",
                    "web_url": "https://gitlab.com/org/sub/app/-/merge_requests/9"
                }
            ])))
            .mount(&server)
            .await;

        let opts = ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("glpat-test");
        let repo = open_url("https://gitlab.com/org/sub/app", opts).unwrap();

        let info = repo.get_info().await.unwrap();
        assert_eq!(info.owner, "org/sub");
        assert_eq!(info.edit_base_uri, "-/edit/main/");

        let langs = repo.get_languages().await.unwrap();
        assert_eq!(langs.unit, LanguageUnit::Percent);
        assert_eq!(langs.languages.get("Rust"), Some(&82.5));

        let prs = repo
            .list_pull_requests(&ListPullRequestsOpts::default())
            .await
            .unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].number, 9);
        assert_eq!(prs[0].mergeable, Some(true));
    }

    #[tokio::test]
    async fn gitlab_upload_release_asset_and_search() {
        use wiremock::matchers::query_param;

        let server = MockServer::start().await;
        let pid = "org%2Fsub%2Fapp";

        Mock::given(method("POST"))
            .and(path(format!("/projects/{pid}/uploads")))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "alt": "app.zip",
                "url": "/uploads/abc/app.zip",
                "full_path": "/org/sub/app/uploads/abc/app.zip"
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path(format!("/projects/{pid}/releases/v0.2.0/assets/links")))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "name": "app.zip",
                "url": "https://gitlab.com/org/sub/app/uploads/abc/app.zip",
                "direct_asset_url": "https://gitlab.com/org/sub/app/-/releases/v0.2.0/downloads/app.zip"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path(format!("/projects/{pid}/issues")))
            .and(query_param("search", "crash"))
            .and(query_param("state", "opened"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "iid": 4,
                    "title": "Crash on startup",
                    "description": "stack trace",
                    "state": "opened",
                    "labels": ["bug"]
                }
            ])))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path(format!("/projects/{pid}/search")))
            .and(query_param("scope", "blobs"))
            .and(query_param("search", "fn main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "basename": "main.rs",
                    "data": "fn main() {}",
                    "path": "src/main.rs",
                    "id": "sha1",
                    "ref": "main",
                    "startline": 12
                },
                {
                    "basename": "README.md",
                    "data": "fn main example",
                    "path": "docs/README.md",
                    "id": "sha2",
                    "ref": "main",
                    "startline": 3
                }
            ])))
            .mount(&server)
            .await;

        let opts = ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("glpat-test");
        let repo = open_url("https://gitlab.com/org/sub/app", opts).unwrap();
        assert!(repo.capabilities().code_search);

        let asset = repo
            .upload_release_asset(&UploadReleaseAsset {
                tag_name: "v0.2.0".into(),
                name: "app.zip".into(),
                label: None,
                content_type: Some("application/zip".into()),
                bytes: b"PK\x03\x04".to_vec(),
            })
            .await
            .unwrap();
        assert_eq!(asset.name, "app.zip");
        assert_eq!(asset.size, 4);
        assert!(asset.url.ends_with("/downloads/app.zip"));

        let issues = repo
            .search_issues(
                "crash",
                &SearchIssuesOpts {
                    state: Some(IssueStateFilter::Open),
                    labels: vec![],
                    limit: Some(10),
                },
            )
            .await
            .unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].number, 4);

        let hits = repo
            .search_code(
                "fn main",
                &SearchCodeOpts {
                    git_ref: Some("main".into()),
                    path: Some("src".into()),
                    extension: Some("rs".into()),
                    limit: Some(10),
                },
            )
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "src/main.rs");
        assert_eq!(hits[0].line, Some(12));
        assert_eq!(
            hits[0].url.as_deref(),
            Some("https://gitlab.com/org/sub/app/-/blob/main/src/main.rs#L12")
        );
    }

    #[tokio::test]
    async fn gitlab_ci_loop_and_labels_milestones() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/api/v4/projects/org%2Fsub%2Fapp/pipelines"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "id": 501,
                    "status": "failed",
                    "ref": "main",
                    "sha": "deadbeef"
                }])),
            )
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v4/projects/org%2Fsub%2Fapp/pipelines/501/jobs"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "id": 9001,
                    "name": "cargo-test",
                    "status": "failed",
                    "runner": {"description": "shared-linux"}
                }])),
            )
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v4/projects/org%2Fsub%2Fapp/jobs/9001/trace"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string("error[E0308]: mismatched types\n"),
            )
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v4/projects/org%2Fsub%2Fapp/pipeline"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v4/projects/org%2Fsub%2Fapp/pipelines/501/retry"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path(
                "/api/v4/projects/org%2Fsub%2Fapp/pipelines/501/cancel",
            ))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v4/projects/org%2Fsub%2Fapp/labels"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "name": "bug",
                "color": "#ff0000"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v4/projects/org%2Fsub%2Fapp/milestones"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "iid": 2,
                    "title": "Sprint 2",
                    "state": "active",
                    "due_date": "2026-12-31"
                }])),
            )
            .mount(&server)
            .await;

        let repo = crate::open(
            "https://gitlab.com/org/sub/app",
            ClientOptions::default()
                .with_base_url(format!("{}/api/v4", server.uri()))
                .with_token("gltok"),
        )
        .unwrap();

        let runs = repo
            .list_workflow_runs(&ListWorkflowRunsOpts::default())
            .await
            .unwrap();
        assert_eq!(runs[0].id, "501");

        let jobs = repo.list_workflow_jobs("501").await.unwrap();
        assert_eq!(jobs[0].runner_name.as_deref(), Some("shared-linux"));

        let trace = repo.get_job_logs("9001").await.unwrap();
        assert!(trace.contains("E0308"));

        repo.dispatch_workflow(&DispatchWorkflow {
            workflow_id: "default".into(),
            git_ref: "main".into(),
            inputs: BTreeMap::new(),
        })
        .await
        .unwrap();
        repo.rerun_workflow_run("501", false).await.unwrap();
        repo.cancel_workflow_run("501").await.unwrap();

        let lbl = repo
            .create_label(&CreateLabel {
                name: "bug".into(),
                color: "ff0000".into(),
                description: None,
            })
            .await
            .unwrap();
        assert_eq!(lbl.color, "ff0000");

        let milestones = repo.list_milestones(IssueStateFilter::Open).await.unwrap();
        assert_eq!(milestones[0].state, "open");
        assert!(milestones[0].due_on.is_some());
    }

    #[tokio::test]
    async fn gitlab_issue_and_mr_reactions() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/api/v4/projects/grp%2Fapp/issues/5/award_emoji"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "id": 101,
                    "name": "thumbsup",
                    "user": { "username": "alice" },
                    "created_at": "2026-01-01T00:00:00Z"
                }
            ])))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path(
                "/api/v4/projects/grp%2Fapp/merge_requests/9/award_emoji",
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "id": 202,
                "name": "tada",
                "user": { "username": "alice" },
                "created_at": "2026-01-02T00:00:00Z"
            })))
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/api/v4/projects/grp%2Fapp/issues/5/award_emoji/101"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path(
                "/api/v4/projects/grp%2Fapp/merge_requests/9/award_emoji/202",
            ))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let repo = crate::open(
            "https://gitlab.com/grp/app",
            ClientOptions::default()
                .with_base_url(format!("{}/api/v4", server.uri()))
                .with_token("gltok"),
        )
        .unwrap();

        let list = repo.list_issue_reactions(5).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].content, "+1");
        assert_eq!(list[0].id.as_deref(), Some("101"));

        let added = repo.add_pr_reaction(9, "hooray").await.unwrap();
        assert_eq!(added.content, "hooray");
        assert_eq!(added.id.as_deref(), Some("202"));

        repo.remove_issue_reaction(5, "+1").await.unwrap();
        repo.remove_pr_reaction(9, "202").await.unwrap();
    }
}
