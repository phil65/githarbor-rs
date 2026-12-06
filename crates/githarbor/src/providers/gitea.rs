use std::collections::BTreeMap;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::http::{AuthScheme, HttpClient, encode_file_path, encode_segment, resolve_token};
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

/// Gitea, Forgejo, and Codeberg REST v1 repository provider.
pub struct GiteaRepository {
    http: HttpClient,
    repo_ref: RepoRef,
}

impl GiteaRepository {
    pub fn new(repo_ref: RepoRef, opts: &ClientOptions) -> Result<Self> {
        let token = resolve_token(
            ForgeKind::Gitea,
            &repo_ref.host,
            repo_ref.is_default_host,
            opts,
        );
        let http = HttpClient::new(
            &repo_ref.api_base_url,
            AuthScheme::Token,
            token,
            HeaderMap::new(),
            opts,
        )?;
        Ok(Self { http, repo_ref })
    }

    fn repo_path(&self, suffix: &str) -> String {
        format!(
            "/repos/{}/{}{suffix}",
            encode_segment(&self.repo_ref.owner),
            encode_segment(&self.repo_ref.name)
        )
    }

    async fn resolve_default_branch(&self) -> Result<String> {
        Ok(self.get_info().await?.default_branch)
    }
}

#[async_trait]
impl ForgeRepository for GiteaRepository {
    fn forge(&self) -> ForgeKind {
        ForgeKind::Gitea
    }

    fn owner(&self) -> &str {
        &self.repo_ref.owner
    }

    fn name(&self) -> &str {
        &self.repo_ref.name
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            workflows: false,
            commit_search: true,
            code_search: false,
            review_comments: true,
            releases: true,
            languages: true,
            diff_to_pr: cfg!(feature = "diff"),
        }
    }

    async fn get_info(&self) -> Result<RepoInfo> {
        let raw: GtRepo = self.http.get_json(&self.repo_path(""), &[]).await?;
        Ok(raw.into_model())
    }

    async fn get_owner_user(&self) -> Result<User> {
        let path = format!("/users/{}", encode_segment(&self.repo_ref.owner));
        let raw: GtUser = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn get_languages(&self) -> Result<LanguageStats> {
        let raw: BTreeMap<String, u64> = self
            .http
            .get_json(&self.repo_path("/languages"), &[])
            .await?;
        let languages = raw.into_iter().map(|(k, v)| (k, v as f64)).collect();
        Ok(LanguageStats {
            unit: LanguageUnit::Bytes,
            languages,
        })
    }

    async fn get_contributors(&self, opts: &ListContributorsOpts) -> Result<Vec<User>> {
        let commits = self
            .list_commits(&ListCommitsOpts {
                limit: Some(200),
                ..Default::default()
            })
            .await?;
        let mut counts: BTreeMap<String, (User, usize)> = BTreeMap::new();
        for c in commits {
            if let Some(author) = c.author {
                let key = author.username.to_ascii_lowercase();
                counts
                    .entry(key)
                    .and_modify(|(_, count)| *count += 1)
                    .or_insert((author, 1));
            }
        }
        let mut list: Vec<(User, usize)> = counts.into_values().collect();
        match opts.sort_by {
            ContributorSort::Commits => list.sort_by_key(|a| std::cmp::Reverse(a.1)),
            ContributorSort::Name => list.sort_by(|a, b| {
                a.0.username
                    .to_ascii_lowercase()
                    .cmp(&b.0.username.to_ascii_lowercase())
            }),
        }
        let mut users: Vec<User> = list.into_iter().map(|(u, _)| u).collect();
        if let Some(max) = opts.limit {
            users.truncate(max);
        }
        Ok(users)
    }

    async fn get_rate_limit(&self) -> Result<Option<RateLimit>> {
        Ok(self.http.last_rate_limit())
    }

    async fn get_commit_status(&self, git_ref: &str) -> Result<CommitStatus> {
        #[derive(Deserialize)]
        struct GtCombinedStatus {
            sha: String,
            state: String,
            statuses: Option<Vec<GtStatusEntry>>,
        }
        #[derive(Deserialize)]
        struct GtStatusEntry {
            context: String,
            status: String,
            description: Option<String>,
            target_url: Option<String>,
            created_at: Option<DateTime<Utc>>,
            updated_at: Option<DateTime<Utc>>,
        }
        let path = self.repo_path(&format!("/commits/{}/status", encode_segment(git_ref)));
        let raw: GtCombinedStatus = self.http.get_json(&path, &[]).await?;
        Ok(CommitStatus {
            sha: raw.sha,
            state: CommitStatusState::parse_loose(&raw.state),
            checks: raw
                .statuses
                .unwrap_or_default()
                .into_iter()
                .map(|s| StatusCheck {
                    context: s.context,
                    state: CommitStatusState::parse_loose(&s.status),
                    description: s.description,
                    target_url: s.target_url,
                    created_at: s.created_at,
                    updated_at: s.updated_at,
                })
                .collect(),
        })
    }

    async fn get_branch(&self, name: &str) -> Result<Branch> {
        let path = self.repo_path(&format!("/branches/{}", encode_segment(name)));
        let raw: GtBranch = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model(false))
    }

    async fn list_branches(&self) -> Result<Vec<Branch>> {
        let default_branch = self.resolve_default_branch().await.ok();
        let query = vec![("limit", "50".to_string())];
        let raw: Vec<GtBranch> = self
            .http
            .paginate_link(&self.repo_path("/branches"), &query, None)
            .await?;
        Ok(raw
            .into_iter()
            .map(|b| {
                let is_def = default_branch.as_deref() == Some(b.name.as_str());
                b.into_model(is_def)
            })
            .collect())
    }

    async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch> {
        #[derive(Serialize)]
        struct Body<'a> {
            new_branch_name: &'a str,
            old_ref_name: &'a str,
        }
        let body = Body {
            new_branch_name: name,
            old_ref_name: base_commit,
        };
        let raw: GtBranch = self
            .http
            .post_json(&self.repo_path("/branches"), &body)
            .await?;
        Ok(raw.into_model(false))
    }

    async fn compare_branches(&self, base: &str, head: &str) -> Result<CompareResult> {
        let path = self.repo_path(&format!(
            "/compare/{}...{}",
            encode_segment(base),
            encode_segment(head)
        ));
        let raw: GtCompare = self.http.get_json(&path, &[]).await?;
        let commits: Vec<Commit> = raw.commits.into_iter().map(GtCommit::into_model).collect();
        let mut total_additions = 0u64;
        let mut total_deletions = 0u64;
        let files = raw
            .files
            .unwrap_or_default()
            .into_iter()
            .map(|f| {
                total_additions += f.additions.unwrap_or(0);
                total_deletions += f.deletions.unwrap_or(0);
                DiffFile {
                    path: f.filename,
                    status: f.status.unwrap_or_else(|| "modified".to_string()),
                    additions: f.additions.unwrap_or(0),
                    deletions: f.deletions.unwrap_or(0),
                    patch: f.patch,
                }
            })
            .collect();

        Ok(CompareResult {
            base: base.to_string(),
            head: head.to_string(),
            ahead_by: raw.total_commits.or(Some(commits.len() as u64)),
            behind_by: None,
            commits,
            files,
            total_additions,
            total_deletions,
        })
    }

    async fn get_tag(&self, name: &str) -> Result<Tag> {
        let path = self.repo_path(&format!("/tags/{}", encode_segment(name)));
        let raw: GtTag = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_tags(&self) -> Result<Vec<Tag>> {
        let query = vec![("limit", "50".to_string())];
        let raw: Vec<GtTag> = self
            .http
            .paginate_link(&self.repo_path("/tags"), &query, None)
            .await?;
        Ok(raw.into_iter().map(GtTag::into_model).collect())
    }

    async fn get_commit(&self, sha: &str) -> Result<Commit> {
        let path = self.repo_path(&format!("/git/commits/{}", encode_segment(sha)));
        let raw: GtCommit = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_commits(&self, opts: &ListCommitsOpts) -> Result<Vec<Commit>> {
        let mut query = vec![("limit", "50".to_string())];
        if let Some(ref branch) = opts.branch {
            query.push(("sha", branch.clone()));
        }
        if let Some(ref path) = opts.path {
            query.push(("path", path.clone()));
        }
        let raw: Vec<GtCommit> = self
            .http
            .paginate_link(&self.repo_path("/commits"), &query, None)
            .await?;
        let mut commits: Vec<Commit> = raw
            .into_iter()
            .map(GtCommit::into_model)
            .filter(|c| {
                if let Some(since) = opts.since
                    && c.created_at.is_some_and(|d| d < since)
                {
                    return false;
                }
                if let Some(until) = opts.until
                    && c.created_at.is_some_and(|d| d > until)
                {
                    return false;
                }
                if let Some(ref author) = opts.author {
                    let needle = author.to_ascii_lowercase();
                    let matches = c.author.as_ref().is_some_and(|u| {
                        u.username.to_ascii_lowercase().contains(&needle)
                            || u.name
                                .as_deref()
                                .is_some_and(|n| n.to_ascii_lowercase().contains(&needle))
                            || u.email
                                .as_deref()
                                .is_some_and(|e| e.to_ascii_lowercase().contains(&needle))
                    });
                    if !matches {
                        return false;
                    }
                }
                true
            })
            .collect();
        if let Some(max) = opts.limit {
            commits.truncate(max);
        }
        Ok(commits)
    }

    async fn search_commits(
        &self,
        query_str: &str,
        opts: &SearchCommitsOpts,
    ) -> Result<Vec<Commit>> {
        let needle = query_str.to_ascii_lowercase();
        let all = self
            .list_commits(&ListCommitsOpts {
                branch: opts.branch.clone(),
                path: opts.path.clone(),
                ..Default::default()
            })
            .await?;
        let mut matched: Vec<Commit> = all
            .into_iter()
            .filter(|c| c.message.to_ascii_lowercase().contains(&needle))
            .collect();
        if let Some(max) = opts.limit {
            matched.truncate(max);
        }
        Ok(matched)
    }

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        let api_path = self.repo_path(&format!("/contents/{}", encode_file_path(path)));
        let mut query = Vec::new();
        if let Some(r) = git_ref {
            query.push(("ref", r.to_string()));
        }
        let raw: GtContentFile = self.http.get_json(&api_path, &query).await?;
        let bytes = if let Some(encoded) = raw.content {
            let cleaned: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
            BASE64.decode(cleaned).map_err(|e| Error::Decode {
                context: format!("base64 content for '{path}'"),
                message: e.to_string(),
            })?
        } else if let Some(dl) = raw.download_url {
            self.http.get_bytes(&dl, &[]).await?
        } else {
            Vec::new()
        };
        Ok(FileContent {
            path: raw.path,
            sha: Some(raw.sha),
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
        let prefix = path.trim_matches('/');
        if recursive {
            let target_ref = match git_ref {
                Some(r) => r.to_string(),
                None => self.resolve_default_branch().await?,
            };
            let api_path = self.repo_path(&format!("/git/trees/{}", encode_segment(&target_ref)));
            let query = vec![("recursive", "true".to_string())];
            let resp: GtGitTreeResp = self.http.get_json(&api_path, &query).await?;
            return Ok(resp
                .tree
                .into_iter()
                .filter(|e| {
                    prefix.is_empty()
                        || e.path == prefix
                        || e.path.starts_with(&format!("{prefix}/"))
                })
                .map(|e| {
                    let name = e
                        .path
                        .rsplit('/')
                        .next()
                        .unwrap_or(e.path.as_str())
                        .to_string();
                    let kind = match e.kind.as_str() {
                        "tree" => FileKind::Dir,
                        "commit" => FileKind::Submodule,
                        _ => FileKind::File,
                    };
                    FileEntry {
                        path: e.path,
                        name,
                        kind,
                        sha: Some(e.sha),
                        size: e.size,
                        download_url: None,
                    }
                })
                .collect());
        }

        let api_path = if prefix.is_empty() {
            self.repo_path("/contents")
        } else {
            self.repo_path(&format!("/contents/{}", encode_file_path(prefix)))
        };
        let mut query = Vec::new();
        if let Some(r) = git_ref {
            query.push(("ref", r.to_string()));
        }
        let raw: Vec<GtContentEntry> = self.http.get_json(&api_path, &query).await?;
        Ok(raw
            .into_iter()
            .map(|e| {
                let kind = match e.kind.as_str() {
                    "dir" => FileKind::Dir,
                    "symlink" => FileKind::Symlink,
                    "submodule" => FileKind::Submodule,
                    _ => FileKind::File,
                };
                FileEntry {
                    path: e.path,
                    name: e.name,
                    kind,
                    sha: Some(e.sha),
                    size: e.size,
                    download_url: e.download_url,
                }
            })
            .collect())
    }

    async fn search_code(
        &self,
        _query: &str,
        _opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>> {
        Err(Error::NotSupported {
            feature: "code_search",
            forge: ForgeKind::Gitea,
        })
    }

    async fn get_issue(&self, number: u64) -> Result<Issue> {
        let path = self.repo_path(&format!("/issues/{number}"));
        let raw: GtIssue = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        let state = match opts.state {
            IssueStateFilter::Open => "open",
            IssueStateFilter::Closed => "closed",
            IssueStateFilter::All => "all",
        };
        let mut query = vec![
            ("type", "issues".to_string()),
            ("state", state.to_string()),
            ("limit", "50".to_string()),
        ];
        if !opts.labels.is_empty() {
            query.push(("labels", opts.labels.join(",")));
        }
        let raw: Vec<GtIssue> = self
            .http
            .paginate_link(&self.repo_path("/issues"), &query, opts.limit)
            .await?;
        Ok(raw.into_iter().map(GtIssue::into_model).collect())
    }

    async fn search_issues(&self, query: &str, opts: &SearchIssuesOpts) -> Result<Vec<Issue>> {
        let state = match opts.state.unwrap_or(IssueStateFilter::All) {
            IssueStateFilter::Open => "open",
            IssueStateFilter::Closed => "closed",
            IssueStateFilter::All => "all",
        };
        let mut params = vec![
            ("type", "issues".to_string()),
            ("q", query.trim().to_string()),
            ("state", state.to_string()),
            ("limit", "50".to_string()),
        ];
        if !opts.labels.is_empty() {
            params.push(("labels", opts.labels.join(",")));
        }
        let raw: Vec<GtIssue> = self
            .http
            .paginate_link(&self.repo_path("/issues"), &params, opts.limit)
            .await?;
        Ok(raw.into_iter().map(GtIssue::into_model).collect())
    }

    async fn create_issue(&self, req: &CreateIssue) -> Result<Issue> {
        #[derive(Serialize)]
        struct Body<'a> {
            title: &'a str,
            body: &'a str,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            assignees: &'a Vec<String>,
        }
        let body = Body {
            title: &req.title,
            body: &req.body,
            assignees: &req.assignees,
        };
        let raw: GtIssue = self
            .http
            .post_json(&self.repo_path("/issues"), &body)
            .await?;
        Ok(raw.into_model())
    }

    async fn update_issue(&self, number: u64, req: &UpdateIssue) -> Result<Issue> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            title: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            body: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            state: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            assignees: Option<&'a Vec<String>>,
        }
        let body = Body {
            title: req.title.as_deref(),
            body: req.body.as_deref(),
            state: req.state.map(|s| match s {
                IssueState::Open => "open",
                IssueState::Closed => "closed",
            }),
            assignees: req.assignees.as_ref(),
        };
        let path = self.repo_path(&format!("/issues/{number}"));
        let raw: GtIssue = self.http.patch_json(&path, &body).await?;
        Ok(raw.into_model())
    }

    async fn list_issue_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let path = self.repo_path(&format!("/issues/{number}/comments"));
        let query = vec![("limit", "50".to_string())];
        let raw: Vec<GtComment> = self.http.paginate_link(&path, &query, None).await?;
        Ok(raw.into_iter().map(GtComment::into_model).collect())
    }

    async fn add_issue_comment(&self, number: u64, body_text: &str) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let path = self.repo_path(&format!("/issues/{number}/comments"));
        let raw: GtComment = self
            .http
            .post_json(&path, &Body { body: body_text })
            .await?;
        Ok(raw.into_model())
    }

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        let path = self.repo_path(&format!("/pulls/{number}"));
        let raw: GtPullRequest = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>> {
        let state = match opts.state {
            PullRequestStateFilter::Open => "open",
            PullRequestStateFilter::Closed => "closed",
            PullRequestStateFilter::All => "all",
        };
        let query = vec![("state", state.to_string()), ("limit", "50".to_string())];
        let raw: Vec<GtPullRequest> = self
            .http
            .paginate_link_filtered(
                &self.repo_path("/pulls"),
                &query,
                opts.limit,
                |pr: &GtPullRequest| match opts.head_branch.as_deref() {
                    Some(branch) => pr.head.git_ref == branch,
                    None => true,
                },
            )
            .await?;
        Ok(raw.into_iter().map(GtPullRequest::into_model).collect())
    }

    async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest> {
        #[derive(Serialize)]
        struct Body<'a> {
            title: String,
            body: &'a str,
            head: &'a str,
            base: &'a str,
        }
        let title = if req.draft && !req.title.starts_with("WIP:") {
            format!("WIP: {}", req.title)
        } else {
            req.title.clone()
        };
        let body = Body {
            title,
            body: &req.body,
            head: &req.head_branch,
            base: &req.base_branch,
        };
        let raw: GtPullRequest = self
            .http
            .post_json(&self.repo_path("/pulls"), &body)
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
            body: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            state: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            base: Option<&'a str>,
        }
        let body = Body {
            title: req.title.as_deref(),
            body: req.body.as_deref(),
            state: req.state.map(|s| match s {
                IssueState::Open => "open",
                IssueState::Closed => "closed",
            }),
            base: req.base_branch.as_deref(),
        };
        let path = self.repo_path(&format!("/pulls/{number}"));
        let raw: GtPullRequest = self.http.patch_json(&path, &body).await?;
        Ok(raw.into_model())
    }

    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        let path = self.repo_path(&format!("/pulls/{number}/files"));
        let query = vec![("limit", "50".to_string())];
        let raw: Vec<GtCompareFile> = self.http.paginate_link(&path, &query, None).await?;
        Ok(raw
            .into_iter()
            .map(|f| DiffFile {
                path: f.filename,
                status: f.status.unwrap_or_else(|| "modified".to_string()),
                additions: f.additions.unwrap_or(0),
                deletions: f.deletions.unwrap_or(0),
                patch: f.patch,
            })
            .collect())
    }

    async fn get_pr_diff(&self, number: u64) -> Result<String> {
        let path = self.repo_path(&format!("/pulls/{number}.diff"));
        self.http.get_text_with_accept(&path, None).await
    }

    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        self.list_issue_comments(number).await
    }

    async fn add_pr_comment(&self, number: u64, body: &str) -> Result<Comment> {
        self.add_issue_comment(number, body).await
    }

    async fn add_pr_review_comment(&self, req: &CreatePullRequestReviewComment) -> Result<Comment> {
        #[derive(Serialize)]
        struct ReviewLine<'a> {
            body: &'a str,
            path: &'a str,
            new_position: u64,
        }
        #[derive(Serialize)]
        struct Body<'a> {
            commit_id: &'a str,
            event: &'static str,
            comments: Vec<ReviewLine<'a>>,
        }
        #[derive(Deserialize)]
        struct ReviewResp {
            id: u64,
            body: Option<String>,
            user: GtUser,
            submitted_at: Option<DateTime<Utc>>,
            html_url: Option<String>,
        }
        let path = self.repo_path(&format!("/pulls/{}/reviews", req.number));
        let body = Body {
            commit_id: &req.commit_id,
            event: "COMMENT",
            comments: vec![ReviewLine {
                body: &req.body,
                path: &req.path,
                new_position: req.line,
            }],
        };
        let resp: ReviewResp = self.http.post_json(&path, &body).await?;
        Ok(Comment {
            id: resp.id.to_string(),
            body: resp
                .body
                .filter(|b| !b.is_empty())
                .unwrap_or_else(|| req.body.clone()),
            author: resp.user.into_model(),
            created_at: resp.submitted_at.unwrap_or_else(Utc::now),
            updated_at: None,
            reply_to: None,
            url: resp.html_url,
        })
    }

    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            event: &'static str,
            body: &'a str,
        }
        #[derive(Deserialize)]
        struct ReviewResp {
            id: u64,
            body: Option<String>,
            user: GtUser,
            submitted_at: Option<DateTime<Utc>>,
            html_url: Option<String>,
        }
        let event = match req.event {
            ReviewEvent::Approve => "APPROVED",
            ReviewEvent::RequestChanges => "REQUEST_CHANGES",
            ReviewEvent::Comment => "COMMENT",
        };
        let path = self.repo_path(&format!("/pulls/{number}/reviews"));
        let resp: ReviewResp = self
            .http
            .post_json(
                &path,
                &Body {
                    event,
                    body: &req.body,
                },
            )
            .await?;
        Ok(Comment {
            id: resp.id.to_string(),
            body: resp.body.unwrap_or_else(|| req.body.clone()),
            author: resp.user.into_model(),
            created_at: resp.submitted_at.unwrap_or_else(Utc::now),
            updated_at: None,
            reply_to: None,
            url: resp.html_url,
        })
    }

    async fn merge_pull_request(&self, number: u64, req: &MergePullRequest) -> Result<()> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(rename = "Do")]
            action: &'static str,
            #[serde(rename = "MergeTitleField", skip_serializing_if = "Option::is_none")]
            title: Option<&'a str>,
            #[serde(rename = "MergeMessageField", skip_serializing_if = "Option::is_none")]
            message: Option<&'a str>,
            delete_branch_after_merge: bool,
        }
        let action = match req.method {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        };
        let path = self.repo_path(&format!("/pulls/{number}/merge"));
        let val = serde_json::to_value(Body {
            action,
            title: req.commit_title.as_deref(),
            message: req.commit_message.as_deref(),
            delete_branch_after_merge: req.delete_branch,
        })
        .map_err(|e| Error::Decode {
            context: path.clone(),
            message: e.to_string(),
        })?;
        self.http.post_empty(&path, Some(&val)).await
    }

    async fn get_release(&self, tag: &str) -> Result<Release> {
        let path = self.repo_path(&format!("/releases/tags/{}", encode_segment(tag)));
        let raw: GtRelease = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn get_latest_release(&self, opts: &GetLatestReleaseOpts) -> Result<Release> {
        if !opts.include_drafts && !opts.include_prereleases {
            let raw: GtRelease = self
                .http
                .get_json(&self.repo_path("/releases/latest"), &[])
                .await?;
            return Ok(raw.into_model());
        }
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
        let query = vec![("limit", "50".to_string())];
        let raw: Vec<GtRelease> = self
            .http
            .paginate_link_filtered(
                &self.repo_path("/releases"),
                &query,
                opts.limit,
                |r: &GtRelease| {
                    (opts.include_drafts || !r.draft) && (opts.include_prereleases || !r.prerelease)
                },
            )
            .await?;
        Ok(raw.into_iter().map(GtRelease::into_model).collect())
    }

    async fn create_release(&self, req: &CreateRelease) -> Result<Release> {
        #[derive(Serialize)]
        struct Body<'a> {
            tag_name: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            name: Option<&'a str>,
            body: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            target_commitish: Option<&'a str>,
            draft: bool,
            prerelease: bool,
        }
        let body = Body {
            tag_name: &req.tag_name,
            name: req.name.as_deref(),
            body: &req.body,
            target_commitish: req.target_commitish.as_deref(),
            draft: req.draft,
            prerelease: req.prerelease,
        };
        let raw: GtRelease = self
            .http
            .post_json(&self.repo_path("/releases"), &body)
            .await?;
        Ok(raw.into_model())
    }

    async fn upload_release_asset(&self, req: &UploadReleaseAsset) -> Result<Asset> {
        let rel_path = self.repo_path(&format!("/releases/tags/{}", encode_segment(&req.tag_name)));
        let release: GtRelease = self.http.get_json(&rel_path, &[]).await?;
        let id = release.id.ok_or_else(|| Error::Decode {
            context: rel_path,
            message: "release response missing numeric id".into(),
        })?;
        let upload_path = self.repo_path(&format!("/releases/{id}/assets"));
        let ct = req
            .content_type
            .as_deref()
            .unwrap_or("application/octet-stream");
        let query = vec![("name", req.name.clone())];
        let raw: GtAsset = self
            .http
            .post_multipart_file(
                &upload_path,
                &query,
                "attachment",
                &req.name,
                ct,
                &req.bytes,
            )
            .await?;
        Ok(raw.into_model())
    }

    async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea,
        })
    }

    async fn get_workflow(&self, _workflow_id: &str) -> Result<Workflow> {
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea,
        })
    }

    async fn get_workflow_run(&self, _run_id: &str) -> Result<WorkflowRun> {
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea,
        })
    }

    async fn list_workflow_runs(&self, _opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea,
        })
    }

    async fn list_workflow_jobs(&self, _run_id: &str) -> Result<Vec<WorkflowJob>> {
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea,
        })
    }

    async fn get_job_logs(&self, _job_id: &str) -> Result<String> {
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea,
        })
    }

    async fn dispatch_workflow(&self, _req: &DispatchWorkflow) -> Result<()> {
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea,
        })
    }

    async fn rerun_workflow_run(&self, _run_id: &str, _failed_only: bool) -> Result<()> {
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea,
        })
    }

    async fn cancel_workflow_run(&self, _run_id: &str) -> Result<()> {
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea,
        })
    }

    async fn list_labels(&self) -> Result<Vec<Label>> {
        let query = vec![("limit", "50".to_string())];
        let raw: Vec<GtLabel> = self
            .http
            .paginate_link(&self.repo_path("/labels"), &query, None)
            .await?;
        Ok(raw.into_iter().map(GtLabel::into_model).collect())
    }

    async fn create_label(&self, req: &CreateLabel) -> Result<Label> {
        #[derive(Serialize)]
        struct Body<'a> {
            name: &'a str,
            color: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            description: Option<&'a str>,
        }
        let color = format!("#{}", req.color.trim().trim_start_matches('#'));
        let raw: GtLabel = self
            .http
            .post_json(
                &self.repo_path("/labels"),
                &Body {
                    name: &req.name,
                    color,
                    description: req.description.as_deref(),
                },
            )
            .await?;
        Ok(raw.into_model())
    }

    async fn delete_label(&self, name: &str) -> Result<()> {
        let query = vec![("limit", "50".to_string())];
        let raw: Vec<GtLabel> = self
            .http
            .paginate_link(&self.repo_path("/labels"), &query, None)
            .await?;
        let id = raw
            .into_iter()
            .find(|l| l.name == name)
            .and_then(|l| l.id)
            .ok_or_else(|| Error::NotFound(format!("label '{name}' not found")))?;
        let path = self.repo_path(&format!("/labels/{id}"));
        self.http.delete(&path).await
    }

    async fn list_milestones(&self, state: IssueStateFilter) -> Result<Vec<Milestone>> {
        #[derive(Deserialize)]
        struct GtMilestone {
            id: u64,
            title: String,
            description: Option<String>,
            state: String,
            open_issues: Option<u64>,
            closed_issues: Option<u64>,
            due_on: Option<DateTime<Utc>>,
        }
        let state_str = match state {
            IssueStateFilter::Open => "open",
            IssueStateFilter::Closed => "closed",
            IssueStateFilter::All => "all",
        };
        let query = vec![
            ("state", state_str.to_string()),
            ("limit", "50".to_string()),
        ];
        let raw: Vec<GtMilestone> = self
            .http
            .paginate_link(&self.repo_path("/milestones"), &query, None)
            .await?;
        Ok(raw
            .into_iter()
            .map(|m| Milestone {
                number: m.id,
                title: m.title,
                description: m.description.unwrap_or_default(),
                state: m.state,
                open_issues: m.open_issues,
                closed_issues: m.closed_issues,
                due_on: m.due_on,
                url: None,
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
            due_on: Option<String>,
        }
        #[derive(Deserialize)]
        struct GtMilestone {
            id: u64,
            title: String,
            description: Option<String>,
            state: String,
            open_issues: Option<u64>,
            closed_issues: Option<u64>,
            due_on: Option<DateTime<Utc>>,
        }
        let raw: GtMilestone = self
            .http
            .post_json(
                &self.repo_path("/milestones"),
                &Body {
                    title: &req.title,
                    description: req.description.as_deref(),
                    due_on: req.due_on.map(|d| d.to_rfc3339()),
                },
            )
            .await?;
        Ok(Milestone {
            number: raw.id,
            title: raw.title,
            description: raw.description.unwrap_or_default(),
            state: raw.state,
            open_issues: raw.open_issues,
            closed_issues: raw.closed_issues,
            due_on: raw.due_on,
            url: None,
        })
    }

    async fn list_issue_reactions(&self, number: u64) -> Result<Vec<Reaction>> {
        #[derive(Deserialize)]
        struct GtReaction {
            user: Option<GtUser>,
            content: String,
            created_at: Option<DateTime<Utc>>,
        }
        let path = self.repo_path(&format!("/issues/{number}/reactions"));
        let raw: Vec<GtReaction> = self.http.get_json(&path, &[]).await?;
        Ok(raw
            .into_iter()
            .map(|r| Reaction {
                id: None,
                content: normalize_reaction_content(&r.content),
                user: r.user.map(GtUser::into_model),
                created_at: r.created_at,
            })
            .collect())
    }

    async fn add_issue_reaction(&self, number: u64, content: &str) -> Result<Reaction> {
        #[derive(Serialize)]
        struct Body {
            content: String,
        }
        #[derive(Deserialize)]
        struct GtReaction {
            user: Option<GtUser>,
            content: String,
            created_at: Option<DateTime<Utc>>,
        }
        let path = self.repo_path(&format!("/issues/{number}/reactions"));
        let raw: GtReaction = self
            .http
            .post_json(
                &path,
                &Body {
                    content: normalize_reaction_content(content),
                },
            )
            .await?;
        Ok(Reaction {
            id: None,
            content: normalize_reaction_content(&raw.content),
            user: raw.user.map(GtUser::into_model),
            created_at: raw.created_at,
        })
    }

    async fn remove_issue_reaction(&self, number: u64, reaction: &str) -> Result<()> {
        #[derive(Serialize)]
        struct Body {
            content: String,
        }
        let path = self.repo_path(&format!("/issues/{number}/reactions"));
        let body = Body {
            content: normalize_reaction_content(reaction),
        };
        self.http.delete_with_body(&path, Some(&body)).await
    }

    async fn list_pr_reactions(&self, number: u64) -> Result<Vec<Reaction>> {
        self.list_issue_reactions(number).await
    }

    async fn add_pr_reaction(&self, number: u64, content: &str) -> Result<Reaction> {
        self.add_issue_reaction(number, content).await
    }

    async fn remove_pr_reaction(&self, number: u64, reaction: &str) -> Result<()> {
        self.remove_issue_reaction(number, reaction).await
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
            message: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            sha: Option<&'a str>,
        }
        let api_path = self.repo_path(&format!("/contents/{}", encode_file_path(path)));
        let body = Body {
            branch,
            content: BASE64.encode(content),
            message,
            sha: existing_sha,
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
        existing_sha: Option<&str>,
    ) -> Result<()> {
        let sha = match existing_sha {
            Some(s) => s.to_string(),
            None => self
                .get_file(path, Some(branch))
                .await?
                .sha
                .ok_or_else(|| Error::Validation(format!("missing sha for '{path}'")))?,
        };
        #[derive(Serialize)]
        struct Body<'a> {
            branch: &'a str,
            message: &'a str,
            sha: &'a str,
        }
        let api_path = self.repo_path(&format!("/contents/{}", encode_file_path(path)));
        self.http
            .delete_with_body(
                &api_path,
                Some(&Body {
                    branch,
                    message,
                    sha: &sha,
                }),
            )
            .await
    }
}

/// Gitea / Forgejo / Codeberg user or organization owner provider.
pub struct GiteaOwner {
    http: HttpClient,
    owner_ref: OwnerRef,
}

impl GiteaOwner {
    pub fn new(owner_ref: OwnerRef, opts: &ClientOptions) -> Result<Self> {
        let token = resolve_token(
            ForgeKind::Gitea,
            &owner_ref.host,
            owner_ref.is_default_host,
            opts,
        );
        let http = HttpClient::new(
            &owner_ref.api_base_url,
            AuthScheme::Token,
            token,
            HeaderMap::new(),
            opts,
        )?;
        Ok(Self { http, owner_ref })
    }
}

#[async_trait]
impl ForgeOwner for GiteaOwner {
    fn forge(&self) -> ForgeKind {
        ForgeKind::Gitea
    }

    fn name(&self) -> &str {
        &self.owner_ref.name
    }

    async fn get_user(&self) -> Result<User> {
        let path = format!("/users/{}", encode_segment(&self.owner_ref.name));
        let raw: GtUser = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        let user_path = format!("/users/{}/repos", encode_segment(&self.owner_ref.name));
        let query = vec![("limit", "50".to_string())];
        match self
            .http
            .paginate_link::<GtRepo>(&user_path, &query, opts.limit)
            .await
        {
            Ok(repos) => Ok(repos.into_iter().map(GtRepo::into_model).collect()),
            Err(Error::NotFound(_)) => {
                let org_path = format!("/orgs/{}/repos", encode_segment(&self.owner_ref.name));
                let repos: Vec<GtRepo> = self
                    .http
                    .paginate_link(&org_path, &query, opts.limit)
                    .await?;
                Ok(repos.into_iter().map(GtRepo::into_model).collect())
            }
            Err(e) => Err(e),
        }
    }

    async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo> {
        #[derive(Serialize)]
        struct Body<'a> {
            name: &'a str,
            description: &'a str,
            private: bool,
        }
        let body = Body {
            name: &req.name,
            description: &req.description,
            private: req.private,
        };
        let raw: GtRepo = self.http.post_json("/user/repos", &body).await?;
        Ok(raw.into_model())
    }

    async fn delete_repository(&self, name: &str) -> Result<()> {
        let path = format!(
            "/repos/{}/{}",
            encode_segment(&self.owner_ref.name),
            encode_segment(name)
        );
        self.http.delete(&path).await
    }
}

// ---------------------------------------------------------------------------
// Private minimal Gitea / Forgejo REST v1 DTOs
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct GtUser {
    login: String,
    full_name: Option<String>,
    email: Option<String>,
    avatar_url: Option<String>,
    description: Option<String>,
    location: Option<String>,
    website: Option<String>,
    html_url: Option<String>,
    is_admin: Option<bool>,
    followers_count: Option<u64>,
    following_count: Option<u64>,
    created: Option<DateTime<Utc>>,
}

impl GtUser {
    fn into_model(self) -> User {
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
struct GtRepo {
    name: String,
    full_name: String,
    owner: GtUser,
    description: Option<String>,
    default_branch: Option<String>,
    private: Option<bool>,
    archived: Option<bool>,
    fork: Option<bool>,
    stars_count: Option<u64>,
    forks_count: Option<u64>,
    open_issues_count: Option<u64>,
    language: Option<String>,
    html_url: String,
    clone_url: Option<String>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

impl GtRepo {
    fn into_model(self) -> RepoInfo {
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
struct GtPayloadCommit {
    id: String,
    message: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    timestamp: Option<DateTime<Utc>>,
    author: Option<GtGitActor>,
}

#[derive(Deserialize)]
struct GtBranch {
    name: String,
    protected: Option<bool>,
    commit: GtPayloadCommit,
}

impl GtBranch {
    fn into_model(self, default: bool) -> Branch {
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
struct GtGitActor {
    name: Option<String>,
    email: Option<String>,
    username: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    date: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct GtCommitInner {
    message: String,
    author: Option<GtGitActor>,
    committer: Option<GtGitActor>,
}

#[derive(Deserialize)]
struct GtShaRef {
    sha: String,
}

#[derive(Deserialize)]
struct GtCommitStats {
    additions: u64,
    deletions: u64,
    total: u64,
}

#[derive(Deserialize)]
struct GtCommitFile {
    filename: String,
}

#[derive(Deserialize)]
struct GtCommit {
    sha: String,
    commit: GtCommitInner,
    author: Option<GtUser>,
    committer: Option<GtUser>,
    parents: Option<Vec<GtShaRef>>,
    html_url: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    created: Option<DateTime<Utc>>,
    stats: Option<GtCommitStats>,
    files: Option<Vec<GtCommitFile>>,
}

impl GtCommit {
    fn into_model(self) -> Commit {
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
struct GtCompare {
    total_commits: Option<u64>,
    commits: Vec<GtCommit>,
    files: Option<Vec<GtCompareFile>>,
}

#[derive(Deserialize)]
struct GtCompareFile {
    filename: String,
    status: Option<String>,
    additions: Option<u64>,
    deletions: Option<u64>,
    patch: Option<String>,
}

#[derive(Deserialize)]
struct GtTagCommit {
    sha: String,
    created: Option<DateTime<Utc>>,
    url: Option<String>,
}

#[derive(Deserialize)]
struct GtTag {
    name: String,
    message: Option<String>,
    commit: GtTagCommit,
}

impl GtTag {
    fn into_model(self) -> Tag {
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
struct GtContentFile {
    path: String,
    sha: String,
    size: Option<u64>,
    content: Option<String>,
    download_url: Option<String>,
}

#[derive(Deserialize)]
struct GtContentEntry {
    name: String,
    path: String,
    sha: String,
    size: Option<u64>,
    #[serde(rename = "type")]
    kind: String,
    download_url: Option<String>,
}

#[derive(Deserialize)]
struct GtGitTreeResp {
    tree: Vec<GtGitTreeEntry>,
}

#[derive(Deserialize)]
struct GtGitTreeEntry {
    path: String,
    sha: String,
    size: Option<u64>,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct GtLabel {
    #[serde(default)]
    id: Option<u64>,
    name: String,
    color: Option<String>,
    description: Option<String>,
    url: Option<String>,
}

impl GtLabel {
    fn into_model(self) -> Label {
        Label {
            name: self.name,
            color: self.color.unwrap_or_default(),
            description: self.description.unwrap_or_default(),
            url: self.url,
        }
    }
}

#[derive(Deserialize)]
struct GtMilestone {
    title: String,
}

#[derive(Deserialize)]
struct GtIssue {
    number: u64,
    title: String,
    body: Option<String>,
    state: String,
    user: Option<GtUser>,
    assignees: Option<Vec<GtUser>>,
    labels: Option<Vec<GtLabel>>,
    milestone: Option<GtMilestone>,
    comments: Option<u64>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    html_url: Option<String>,
}

impl GtIssue {
    fn into_model(self) -> Issue {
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
        }
    }
}

#[derive(Deserialize)]
struct GtPrBranch {
    #[serde(rename = "ref")]
    git_ref: String,
}

#[derive(Deserialize)]
struct GtPullRequest {
    number: u64,
    title: String,
    body: Option<String>,
    state: String,
    draft: Option<bool>,
    head: GtPrBranch,
    base: GtPrBranch,
    user: Option<GtUser>,
    assignees: Option<Vec<GtUser>>,
    labels: Option<Vec<GtLabel>>,
    merged_by: Option<GtUser>,
    mergeable: Option<bool>,
    merged: Option<bool>,
    comments: Option<u64>,
    additions: Option<u64>,
    deletions: Option<u64>,
    changed_files: Option<u64>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    merged_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    html_url: Option<String>,
}

impl GtPullRequest {
    fn into_model(self) -> PullRequest {
        let state = if self.merged.unwrap_or(false) || self.merged_at.is_some() {
            PullRequestState::Merged
        } else if self.state.eq_ignore_ascii_case("closed") {
            PullRequestState::Closed
        } else {
            PullRequestState::Open
        };
        PullRequest {
            number: self.number,
            title: self.title,
            body: self.body.unwrap_or_default(),
            state,
            draft: self.draft.unwrap_or(false),
            source_branch: self.head.git_ref,
            target_branch: self.base.git_ref,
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
        }
    }
}

#[derive(Deserialize)]
struct GtComment {
    id: u64,
    body: Option<String>,
    user: GtUser,
    created_at: DateTime<Utc>,
    updated_at: Option<DateTime<Utc>>,
    html_url: Option<String>,
}

impl GtComment {
    fn into_model(self) -> Comment {
        Comment {
            id: self.id.to_string(),
            body: self.body.unwrap_or_default(),
            author: self.user.into_model(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            reply_to: None,
            url: self.html_url,
        }
    }
}

#[derive(Deserialize)]
struct GtAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    download_count: Option<u64>,
    created_at: Option<DateTime<Utc>>,
}

impl GtAsset {
    fn into_model(self) -> Asset {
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
struct GtRelease {
    id: Option<u64>,
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    target_commitish: Option<String>,
    author: Option<GtUser>,
    assets: Option<Vec<GtAsset>>,
    created_at: Option<DateTime<Utc>>,
    published_at: Option<DateTime<Utc>>,
    html_url: Option<String>,
}

impl GtRelease {
    fn into_model(self) -> Release {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open_url;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn gitea_codeberg_info_languages_compare_and_workflows_not_supported() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/forgejo/forgejo"))
            .and(header("Authorization", "token gt_tok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "forgejo",
                "full_name": "forgejo/forgejo",
                "owner": {"login": "forgejo"},
                "default_branch": "forgejo",
                "stars_count": 99,
                "forks_count": 10,
                "open_issues_count": 4,
                "html_url": "https://codeberg.org/forgejo/forgejo"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/forgejo/forgejo/languages"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"Go": 50000})),
            )
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/forgejo/forgejo/compare/main...feat"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "total_commits": 1,
                "commits": [{
                    "sha": "deadbeef",
                    "commit": {"message": "feat: add thing"}
                }],
                "files": [{
                    "filename": "src/main.rs",
                    "status": "modified",
                    "additions": 3,
                    "deletions": 1
                }]
            })))
            .mount(&server)
            .await;

        let opts = ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("gt_tok");
        let repo = open_url("https://codeberg.org/forgejo/forgejo", opts).unwrap();

        assert!(!repo.capabilities().workflows);
        assert!(matches!(
            repo.list_workflows().await,
            Err(Error::NotSupported {
                feature: "workflows",
                forge: ForgeKind::Gitea
            })
        ));

        let info = repo.get_info().await.unwrap();
        assert_eq!(info.stars, 99);
        assert_eq!(info.edit_base_uri, "_edit/forgejo/");

        let langs = repo.get_languages().await.unwrap();
        assert_eq!(langs.unit, LanguageUnit::Bytes);
        assert_eq!(langs.languages.get("Go"), Some(&50000.0));

        let cmp = repo.compare_branches("main", "feat").await.unwrap();
        assert_eq!(cmp.total_additions, 3);
        assert_eq!(cmp.commits.len(), 1);
    }

    #[tokio::test]
    async fn gitea_upload_release_asset_and_search() {
        use wiremock::matchers::query_param;

        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/forgejo/forgejo/releases/tags/v1.0.0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": 77,
                "tag_name": "v1.0.0",
                "name": "v1.0.0",
                "draft": false,
                "prerelease": false
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/forgejo/forgejo/releases/77/assets"))
            .and(query_param("name", "forgejo.bin"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "name": "forgejo.bin",
                "browser_download_url": "https://codeberg.org/forgejo/forgejo/releases/download/v1.0.0/forgejo.bin",
                "size": 5,
                "download_count": 0
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/forgejo/forgejo/issues"))
            .and(query_param("type", "issues"))
            .and(query_param("q", "sync"))
            .and(query_param("state", "all"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "number": 21,
                    "title": "Mirror sync fails",
                    "body": "details",
                    "state": "closed"
                }
            ])))
            .mount(&server)
            .await;

        let opts = ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("gt_tok");
        let repo = open_url("https://codeberg.org/forgejo/forgejo", opts).unwrap();

        assert!(!repo.capabilities().code_search);
        assert!(matches!(
            repo.search_code("main", &SearchCodeOpts::default()).await,
            Err(Error::NotSupported {
                feature: "code_search",
                forge: ForgeKind::Gitea
            })
        ));

        let asset = repo
            .upload_release_asset(&UploadReleaseAsset {
                tag_name: "v1.0.0".into(),
                name: "forgejo.bin".into(),
                label: None,
                content_type: None,
                bytes: b"hello".to_vec(),
            })
            .await
            .unwrap();
        assert_eq!(asset.name, "forgejo.bin");
        assert_eq!(asset.size, 5);

        let issues = repo
            .search_issues("sync", &SearchIssuesOpts::default())
            .await
            .unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].number, 21);
    }

    #[tokio::test]
    async fn gitea_labels_and_milestones_crud() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/v1/repos/phil65/repo/labels"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "id": 7,
                "name": "triage",
                "color": "0075ca"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/repos/phil65/repo/labels"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "id": 7,
                    "name": "triage",
                    "color": "0075ca"
                }])),
            )
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/api/v1/repos/phil65/repo/labels/7"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v1/repos/phil65/repo/milestones"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "id": 4,
                "title": "0.3",
                "state": "open"
            })))
            .mount(&server)
            .await;

        let repo = crate::open(
            "https://codeberg.org/phil65/repo",
            ClientOptions::default()
                .with_base_url(format!("{}/api/v1", server.uri()))
                .with_token("gtok"),
        )
        .unwrap();

        let lbl = repo
            .create_label(&CreateLabel {
                name: "triage".into(),
                color: "0075ca".into(),
                description: None,
            })
            .await
            .unwrap();
        assert_eq!(lbl.name, "triage");
        repo.delete_label("triage").await.unwrap();

        let ms = repo
            .create_milestone(&CreateMilestone {
                title: "0.3".into(),
                description: None,
                due_on: None,
            })
            .await
            .unwrap();
        assert_eq!(ms.number, 4);
    }

    #[tokio::test]
    async fn gitea_issue_and_pr_reactions() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/api/v1/repos/phil65/repo/issues/3/reactions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "user": { "login": "phil65" },
                    "content": "+1",
                    "created_at": "2026-01-01T00:00:00Z"
                }
            ])))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v1/repos/phil65/repo/issues/3/reactions"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "user": { "login": "phil65" },
                "content": "heart",
                "created_at": "2026-01-02T00:00:00Z"
            })))
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/api/v1/repos/phil65/repo/issues/3/reactions"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let repo = crate::open(
            "https://codeberg.org/phil65/repo",
            ClientOptions::default()
                .with_base_url(format!("{}/api/v1", server.uri()))
                .with_token("gtok"),
        )
        .unwrap();

        let list = repo.list_issue_reactions(3).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].content, "+1");
        assert!(list[0].id.is_none());

        let added = repo.add_pr_reaction(3, "heart").await.unwrap();
        assert_eq!(added.content, "heart");

        repo.remove_pr_reaction(3, "heart").await.unwrap();
    }
}
