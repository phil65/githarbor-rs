use std::collections::BTreeMap;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::http::{
    AuthScheme, HttpClient, encode_file_path, encode_segment, header_map, resolve_token,
};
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
    WorkflowJob, WorkflowRun, WorkflowStep, normalize_reaction_content,
};
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};

fn github_headers() -> reqwest::header::HeaderMap {
    header_map(&[
        ("accept", "application/vnd.github+json"),
        ("x-github-api-version", "2022-11-28"),
    ])
}

/// GitHub & GitHub Enterprise REST v3 repository provider.
pub struct GitHubRepository {
    http: HttpClient,
    repo_ref: RepoRef,
}

impl GitHubRepository {
    pub fn new(repo_ref: RepoRef, opts: &ClientOptions) -> Result<Self> {
        let token = resolve_token(
            ForgeKind::GitHub,
            &repo_ref.host,
            repo_ref.is_default_host,
            opts,
        );
        let http = HttpClient::new(
            &repo_ref.api_base_url,
            AuthScheme::Bearer,
            token,
            github_headers(),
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
impl ForgeRepository for GitHubRepository {
    fn forge(&self) -> ForgeKind {
        ForgeKind::GitHub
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
        let raw: GhRepo = self.http.get_json(&self.repo_path(""), &[]).await?;
        Ok(raw.into_model())
    }

    async fn get_owner_user(&self) -> Result<User> {
        let path = format!("/users/{}", encode_segment(&self.repo_ref.owner));
        let raw: GhUser = self.http.get_json(&path, &[]).await?;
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
        let query = vec![("per_page", "100".to_string())];
        let mut raw: Vec<GhContributor> = self
            .http
            .paginate_link(&self.repo_path("/contributors"), &query, opts.limit)
            .await?;

        match opts.sort_by {
            ContributorSort::Commits => {
                raw.sort_by_key(|a| std::cmp::Reverse(a.contributions));
            }
            ContributorSort::Name => {
                raw.sort_by(|a, b| {
                    a.login
                        .to_ascii_lowercase()
                        .cmp(&b.login.to_ascii_lowercase())
                });
            }
        }
        Ok(raw.into_iter().map(GhContributor::into_model).collect())
    }

    async fn get_rate_limit(&self) -> Result<Option<RateLimit>> {
        let raw: GhRateLimitResponse = self.http.get_json("/rate_limit", &[]).await?;
        Ok(Some(RateLimit {
            limit: raw.resources.core.limit,
            remaining: raw.resources.core.remaining,
            reset_at: DateTime::from_timestamp(raw.resources.core.reset, 0),
        }))
    }

    async fn get_commit_status(&self, git_ref: &str) -> Result<CommitStatus> {
        let path = self.repo_path(&format!("/commits/{}/status", encode_segment(git_ref)));
        let raw: GhCombinedStatus = self.http.get_json(&path, &[]).await?;
        Ok(CommitStatus {
            sha: raw.sha,
            state: CommitStatusState::parse_loose(&raw.state),
            checks: raw
                .statuses
                .into_iter()
                .map(|s| StatusCheck {
                    context: s.context,
                    state: CommitStatusState::parse_loose(&s.state),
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
        let raw: GhBranchDetail = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model(false))
    }

    async fn list_branches(&self) -> Result<Vec<Branch>> {
        let default_branch = self.resolve_default_branch().await.ok();
        let query = vec![("per_page", "100".to_string())];
        let raw: Vec<GhBranchSummary> = self
            .http
            .paginate_link(&self.repo_path("/branches"), &query, None)
            .await?;
        Ok(raw
            .into_iter()
            .map(|b| {
                let is_def = default_branch.as_deref() == Some(b.name.as_str());
                Branch {
                    name: b.name,
                    sha: b.commit.sha,
                    protected: b.protected.unwrap_or(false),
                    default: is_def,
                    last_commit_date: None,
                    last_commit_message: None,
                    last_commit_author: None,
                }
            })
            .collect())
    }

    async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch> {
        #[derive(Serialize)]
        struct Body<'a> {
            r#ref: String,
            sha: &'a str,
        }
        #[derive(Deserialize)]
        struct Resp {
            object: GhRefObject,
        }
        #[derive(Deserialize)]
        struct GhRefObject {
            sha: String,
        }

        let body = Body {
            r#ref: format!("refs/heads/{name}"),
            sha: base_commit,
        };
        let resp: Resp = self
            .http
            .post_json(&self.repo_path("/git/refs"), &body)
            .await?;
        Ok(Branch {
            name: name.to_string(),
            sha: resp.object.sha,
            protected: false,
            default: false,
            last_commit_date: None,
            last_commit_message: None,
            last_commit_author: None,
        })
    }

    async fn compare_branches(&self, base: &str, head: &str) -> Result<CompareResult> {
        let path = self.repo_path(&format!(
            "/compare/{}...{}",
            encode_segment(base),
            encode_segment(head)
        ));
        let raw: GhCompare = self.http.get_json(&path, &[]).await?;
        let commits = raw.commits.into_iter().map(GhCommit::into_model).collect();
        let mut total_additions = 0u64;
        let mut total_deletions = 0u64;
        let files = raw
            .files
            .unwrap_or_default()
            .into_iter()
            .map(|f| {
                total_additions += f.additions;
                total_deletions += f.deletions;
                DiffFile {
                    path: f.filename,
                    status: f.status,
                    additions: f.additions,
                    deletions: f.deletions,
                    patch: f.patch,
                }
            })
            .collect();

        Ok(CompareResult {
            base: base.to_string(),
            head: head.to_string(),
            ahead_by: Some(raw.ahead_by),
            behind_by: Some(raw.behind_by),
            commits,
            files,
            total_additions,
            total_deletions,
        })
    }

    async fn get_tag(&self, name: &str) -> Result<Tag> {
        let tags = self.list_tags().await?;
        tags.into_iter()
            .find(|t| t.name == name)
            .ok_or_else(|| Error::NotFound(format!("tag '{name}'")))
    }

    async fn list_tags(&self) -> Result<Vec<Tag>> {
        let query = vec![("per_page", "100".to_string())];
        let raw: Vec<GhTag> = self
            .http
            .paginate_link(&self.repo_path("/tags"), &query, None)
            .await?;
        Ok(raw
            .into_iter()
            .map(|t| Tag {
                name: t.name,
                sha: t.commit.sha,
                message: None,
                created_at: None,
                author: None,
                url: t.commit.url,
                verified: false,
            })
            .collect())
    }

    async fn get_commit(&self, sha: &str) -> Result<Commit> {
        let path = self.repo_path(&format!("/commits/{}", encode_segment(sha)));
        let raw: GhCommit = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_commits(&self, opts: &ListCommitsOpts) -> Result<Vec<Commit>> {
        let mut query = vec![("per_page", "100".to_string())];
        if let Some(ref branch) = opts.branch {
            query.push(("sha", branch.clone()));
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

        let raw: Vec<GhCommit> = self
            .http
            .paginate_link(&self.repo_path("/commits"), &query, opts.limit)
            .await?;
        Ok(raw.into_iter().map(GhCommit::into_model).collect())
    }

    async fn search_commits(
        &self,
        query_str: &str,
        opts: &SearchCommitsOpts,
    ) -> Result<Vec<Commit>> {
        let q = format!(
            "{query_str} repo:{}/{}",
            self.repo_ref.owner, self.repo_ref.name
        );
        let per_page = opts.limit.unwrap_or(30).min(100).to_string();
        let query = vec![("q", q), ("per_page", per_page)];
        let resp: GhSearchCommitsResp = self.http.get_json("/search/commits", &query).await?;
        let mut commits: Vec<Commit> = resp.items.into_iter().map(GhCommit::into_model).collect();
        if let Some(max) = opts.limit {
            commits.truncate(max);
        }
        Ok(commits)
    }

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        let api_path = self.repo_path(&format!("/contents/{}", encode_file_path(path)));
        let mut query = Vec::new();
        if let Some(r) = git_ref {
            query.push(("ref", r.to_string()));
        }
        let raw: GhContentFile = self.http.get_json(&api_path, &query).await?;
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
            let query = vec![("recursive", "1".to_string())];
            let resp: GhGitTreeResp = self.http.get_json(&api_path, &query).await?;
            let entries = resp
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
                .collect();
            return Ok(entries);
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
        let raw: Vec<GhContentEntry> = self.http.get_json(&api_path, &query).await?;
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
        query: &str,
        opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>> {
        let mut q = format!(
            "{} repo:{}/{}",
            query.trim(),
            self.repo_ref.owner,
            self.repo_ref.name
        );
        if let Some(ref p) = opts.path {
            let p = p.trim();
            if !p.is_empty() {
                q.push_str(&format!(" path:{p}"));
            }
        }
        if let Some(ref ext) = opts.extension {
            let ext = ext.trim().trim_start_matches('.');
            if !ext.is_empty() {
                q.push_str(&format!(" extension:{ext}"));
            }
        }
        let per_page = opts.limit.unwrap_or(30).min(100);
        let params = vec![("q", q), ("per_page", per_page.to_string())];
        let resp: GhCodeSearchResp = self
            .http
            .get_json_with_accept(
                "/search/code",
                &params,
                "application/vnd.github.text-match+json",
            )
            .await?;
        let mut results: Vec<CodeSearchResult> = resp
            .items
            .into_iter()
            .map(|item| {
                let snippet = item
                    .text_matches
                    .and_then(|ms| ms.into_iter().find_map(|m| m.fragment));
                CodeSearchResult {
                    path: item.path,
                    name: item.name,
                    sha: item.sha,
                    git_ref: opts.git_ref.clone(),
                    line: None,
                    snippet,
                    url: item.html_url,
                }
            })
            .collect();
        if let Some(max) = opts.limit {
            results.truncate(max);
        }
        Ok(results)
    }

    async fn get_issue(&self, number: u64) -> Result<Issue> {
        let path = self.repo_path(&format!("/issues/{number}"));
        let raw: GhIssue = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        let state = match opts.state {
            IssueStateFilter::Open => "open",
            IssueStateFilter::Closed => "closed",
            IssueStateFilter::All => "all",
        };
        let mut query = vec![
            ("state", state.to_string()),
            ("per_page", "100".to_string()),
        ];
        if !opts.labels.is_empty() {
            query.push(("labels", opts.labels.join(",")));
        }

        // GitHub's /issues endpoint includes PRs; filter in-flight per page so we stop as soon as
        // `opts.limit` real issues have been collected.
        let raw: Vec<GhIssue> = self
            .http
            .paginate_link_filtered(
                &self.repo_path("/issues"),
                &query,
                opts.limit,
                |i: &GhIssue| i.pull_request.is_none(),
            )
            .await?;
        Ok(raw.into_iter().map(GhIssue::into_model).collect())
    }

    async fn search_issues(&self, query: &str, opts: &SearchIssuesOpts) -> Result<Vec<Issue>> {
        let mut q = format!(
            "{} repo:{}/{} is:issue",
            query.trim(),
            self.repo_ref.owner,
            self.repo_ref.name
        );
        match opts.state {
            Some(IssueStateFilter::Open) => q.push_str(" is:open"),
            Some(IssueStateFilter::Closed) => q.push_str(" is:closed"),
            Some(IssueStateFilter::All) | None => {}
        }
        for label in &opts.labels {
            let l = label.trim();
            if !l.is_empty() {
                if l.contains(' ') {
                    q.push_str(&format!(" label:\"{l}\""));
                } else {
                    q.push_str(&format!(" label:{l}"));
                }
            }
        }
        let per_page = opts.limit.unwrap_or(30).min(100);
        let params = vec![("q", q), ("per_page", per_page.to_string())];
        let resp: GhIssueSearchResp = self.http.get_json("/search/issues", &params).await?;
        let mut issues: Vec<Issue> = resp
            .items
            .into_iter()
            .filter(|i| i.pull_request.is_none())
            .map(GhIssue::into_model)
            .collect();
        if let Some(max) = opts.limit {
            issues.truncate(max);
        }
        Ok(issues)
    }

    async fn create_issue(&self, req: &CreateIssue) -> Result<Issue> {
        #[derive(Serialize)]
        struct Body<'a> {
            title: &'a str,
            body: &'a str,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            labels: &'a Vec<String>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            assignees: &'a Vec<String>,
        }
        let body = Body {
            title: &req.title,
            body: &req.body,
            labels: &req.labels,
            assignees: &req.assignees,
        };
        let raw: GhIssue = self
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
            labels: Option<&'a Vec<String>>,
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
            labels: req.labels.as_ref(),
            assignees: req.assignees.as_ref(),
        };
        let path = self.repo_path(&format!("/issues/{number}"));
        let raw: GhIssue = self.http.patch_json(&path, &body).await?;
        Ok(raw.into_model())
    }

    async fn list_issue_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let path = self.repo_path(&format!("/issues/{number}/comments"));
        let query = vec![("per_page", "100".to_string())];
        let raw: Vec<GhComment> = self.http.paginate_link(&path, &query, None).await?;
        Ok(raw.into_iter().map(GhComment::into_model).collect())
    }

    async fn add_issue_comment(&self, number: u64, body_text: &str) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let path = self.repo_path(&format!("/issues/{number}/comments"));
        let raw: GhComment = self
            .http
            .post_json(&path, &Body { body: body_text })
            .await?;
        Ok(raw.into_model())
    }

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        let path = self.repo_path(&format!("/pulls/{number}"));
        let raw: GhPullRequest = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>> {
        let state = match opts.state {
            PullRequestStateFilter::Open => "open",
            PullRequestStateFilter::Closed => "closed",
            PullRequestStateFilter::All => "all",
        };
        let mut query = vec![
            ("state", state.to_string()),
            ("per_page", "100".to_string()),
        ];
        if let Some(ref branch) = opts.head_branch {
            let head = if branch.contains(':') {
                branch.clone()
            } else {
                format!("{}:{branch}", self.repo_ref.owner)
            };
            query.push(("head", head));
        }
        let raw: Vec<GhPullRequest> = self
            .http
            .paginate_link(&self.repo_path("/pulls"), &query, opts.limit)
            .await?;
        Ok(raw.into_iter().map(GhPullRequest::into_model).collect())
    }

    async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest> {
        #[derive(Serialize)]
        struct Body<'a> {
            title: &'a str,
            body: &'a str,
            head: &'a str,
            base: &'a str,
            draft: bool,
        }
        let body = Body {
            title: &req.title,
            body: &req.body,
            head: &req.head_branch,
            base: &req.base_branch,
            draft: req.draft,
        };
        let raw: GhPullRequest = self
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
        let raw: GhPullRequest = self.http.patch_json(&path, &body).await?;
        Ok(raw.into_model())
    }

    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        let path = self.repo_path(&format!("/pulls/{number}/files"));
        let query = vec![("per_page", "100".to_string())];
        let raw: Vec<GhCompareFile> = self.http.paginate_link(&path, &query, None).await?;
        Ok(raw
            .into_iter()
            .map(|f| DiffFile {
                path: f.filename,
                status: f.status,
                additions: f.additions,
                deletions: f.deletions,
                patch: f.patch,
            })
            .collect())
    }

    async fn get_pr_diff(&self, number: u64) -> Result<String> {
        let path = self.repo_path(&format!("/pulls/{number}"));
        self.http
            .get_text_with_accept(&path, Some("application/vnd.github.v3.diff"))
            .await
    }

    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        self.list_issue_comments(number).await
    }

    async fn add_pr_comment(&self, number: u64, body: &str) -> Result<Comment> {
        self.add_issue_comment(number, body).await
    }

    async fn add_pr_review_comment(&self, req: &CreatePullRequestReviewComment) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
            commit_id: &'a str,
            path: &'a str,
            line: u64,
            side: &'static str,
        }
        let path = self.repo_path(&format!("/pulls/{}/comments", req.number));
        let body = Body {
            body: &req.body,
            commit_id: &req.commit_id,
            path: &req.path,
            line: req.line,
            side: "RIGHT",
        };
        let raw: GhComment = self.http.post_json(&path, &body).await?;
        Ok(raw.into_model())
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
            user: GhUserLite,
            submitted_at: Option<DateTime<Utc>>,
            html_url: Option<String>,
        }
        let event = match req.event {
            ReviewEvent::Approve => "APPROVE",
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
            merge_method: &'static str,
            #[serde(skip_serializing_if = "Option::is_none")]
            commit_title: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            commit_message: Option<&'a str>,
        }
        let merge_method = match req.method {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        };
        let path = self.repo_path(&format!("/pulls/{number}/merge"));
        self.http
            .put_empty(
                &path,
                &Body {
                    merge_method,
                    commit_title: req.commit_title.as_deref(),
                    commit_message: req.commit_message.as_deref(),
                },
            )
            .await
    }

    async fn get_release(&self, tag: &str) -> Result<Release> {
        let path = self.repo_path(&format!("/releases/tags/{}", encode_segment(tag)));
        let raw: GhRelease = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn get_latest_release(&self, opts: &GetLatestReleaseOpts) -> Result<Release> {
        if !opts.include_drafts && !opts.include_prereleases {
            let raw: GhRelease = self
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
        let query = vec![("per_page", "100".to_string())];
        let raw: Vec<GhRelease> = self
            .http
            .paginate_link_filtered(
                &self.repo_path("/releases"),
                &query,
                opts.limit,
                |r: &GhRelease| {
                    (opts.include_drafts || !r.draft) && (opts.include_prereleases || !r.prerelease)
                },
            )
            .await?;
        Ok(raw.into_iter().map(GhRelease::into_model).collect())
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
        let raw: GhRelease = self
            .http
            .post_json(&self.repo_path("/releases"), &body)
            .await?;
        Ok(raw.into_model())
    }

    async fn upload_release_asset(&self, req: &UploadReleaseAsset) -> Result<Asset> {
        let rel_path = self.repo_path(&format!("/releases/tags/{}", encode_segment(&req.tag_name)));
        let release: GhRelease = self.http.get_json(&rel_path, &[]).await?;
        let upload_base = if let Some(ref tpl) = release.upload_url
            && !tpl.trim().is_empty()
        {
            tpl.split('{').next().unwrap_or(tpl).to_string()
        } else if let Some(id) = release.id {
            self.repo_path(&format!("/releases/{id}/assets"))
        } else {
            return Err(Error::Decode {
                context: rel_path,
                message: "release response missing both upload_url and id".into(),
            });
        };

        let mut query = vec![("name", req.name.clone())];
        if let Some(ref label) = req.label
            && !label.trim().is_empty()
        {
            query.push(("label", label.clone()));
        }
        let ct = req
            .content_type
            .as_deref()
            .unwrap_or("application/octet-stream");
        let raw: GhAsset = self
            .http
            .post_bytes(&upload_base, &query, ct, req.bytes.clone())
            .await?;
        Ok(raw.into_model())
    }

    async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        let resp: GhWorkflowsResp = self
            .http
            .get_json(&self.repo_path("/actions/workflows"), &[])
            .await?;
        Ok(resp
            .workflows
            .into_iter()
            .map(GhWorkflow::into_model)
            .collect())
    }

    async fn get_workflow(&self, workflow_id: &str) -> Result<Workflow> {
        let path = self.repo_path(&format!(
            "/actions/workflows/{}",
            encode_segment(workflow_id)
        ));
        let raw: GhWorkflow = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun> {
        let path = self.repo_path(&format!("/actions/runs/{}", encode_segment(run_id)));
        let raw: GhWorkflowRun = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_workflow_runs(&self, opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        #[derive(Deserialize)]
        struct RunsResp {
            workflow_runs: Vec<GhWorkflowRun>,
        }
        let path = match opts.workflow_id.as_deref() {
            Some(wf) if !wf.trim().is_empty() => {
                self.repo_path(&format!("/actions/workflows/{}/runs", encode_segment(wf)))
            }
            _ => self.repo_path("/actions/runs"),
        };
        let mut query = vec![("per_page", opts.limit.unwrap_or(30).min(100).to_string())];
        if let Some(ref branch) = opts.branch {
            query.push(("branch", branch.clone()));
        }
        if let Some(ref status) = opts.status {
            query.push(("status", status.clone()));
        }
        let resp: RunsResp = self.http.get_json(&path, &query).await?;
        let mut runs: Vec<WorkflowRun> = resp
            .workflow_runs
            .into_iter()
            .map(GhWorkflowRun::into_model)
            .collect();
        if let Some(max) = opts.limit {
            runs.truncate(max);
        }
        Ok(runs)
    }

    async fn list_workflow_jobs(&self, run_id: &str) -> Result<Vec<WorkflowJob>> {
        #[derive(Deserialize)]
        struct GhStep {
            name: String,
            status: Option<String>,
            conclusion: Option<String>,
            number: Option<u64>,
        }
        #[derive(Deserialize)]
        struct GhJob {
            id: u64,
            run_id: Option<u64>,
            name: String,
            status: Option<String>,
            conclusion: Option<String>,
            runner_name: Option<String>,
            html_url: Option<String>,
            started_at: Option<DateTime<Utc>>,
            completed_at: Option<DateTime<Utc>>,
            #[serde(default)]
            steps: Vec<GhStep>,
        }
        #[derive(Deserialize)]
        struct JobsResp {
            jobs: Vec<GhJob>,
        }
        let path = self.repo_path(&format!("/actions/runs/{}/jobs", encode_segment(run_id)));
        let resp: JobsResp = self
            .http
            .get_json(&path, &[("per_page", "100".to_string())])
            .await?;
        Ok(resp
            .jobs
            .into_iter()
            .map(|j| WorkflowJob {
                id: j.id.to_string(),
                run_id: j
                    .run_id
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| run_id.to_string()),
                name: j.name,
                status: j.status.unwrap_or_default(),
                conclusion: j.conclusion,
                runner_name: j.runner_name,
                url: j.html_url,
                started_at: j.started_at,
                completed_at: j.completed_at,
                steps: j
                    .steps
                    .into_iter()
                    .map(|s| WorkflowStep {
                        name: s.name,
                        status: s.status.unwrap_or_default(),
                        conclusion: s.conclusion,
                        number: s.number,
                    })
                    .collect(),
            })
            .collect())
    }

    async fn get_job_logs(&self, job_id: &str) -> Result<String> {
        let path = self.repo_path(&format!("/actions/jobs/{}/logs", encode_segment(job_id)));
        self.http.get_text_with_accept(&path, None).await
    }

    async fn dispatch_workflow(&self, req: &DispatchWorkflow) -> Result<()> {
        let path = self.repo_path(&format!(
            "/actions/workflows/{}/dispatches",
            encode_segment(&req.workflow_id)
        ));
        let mut payload = serde_json::json!({ "ref": req.git_ref });
        if !req.inputs.is_empty() {
            payload["inputs"] = serde_json::json!(req.inputs);
        }
        self.http.post_empty(&path, Some(&payload)).await
    }

    async fn rerun_workflow_run(&self, run_id: &str, failed_only: bool) -> Result<()> {
        let suffix = if failed_only {
            "rerun-failed-jobs"
        } else {
            "rerun"
        };
        let path = self.repo_path(&format!(
            "/actions/runs/{}/{suffix}",
            encode_segment(run_id)
        ));
        self.http.post_empty(&path, None).await
    }

    async fn cancel_workflow_run(&self, run_id: &str) -> Result<()> {
        let path = self.repo_path(&format!("/actions/runs/{}/cancel", encode_segment(run_id)));
        self.http.post_empty(&path, None).await
    }

    async fn list_labels(&self) -> Result<Vec<Label>> {
        let query = vec![("per_page", "100".to_string())];
        let raw: Vec<GhLabel> = self
            .http
            .paginate_link(&self.repo_path("/labels"), &query, None)
            .await?;
        Ok(raw.into_iter().map(GhLabel::into_model).collect())
    }

    async fn create_label(&self, req: &CreateLabel) -> Result<Label> {
        #[derive(Serialize)]
        struct Body<'a> {
            name: &'a str,
            color: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            description: Option<&'a str>,
        }
        let color = req.color.trim().trim_start_matches('#');
        let raw: GhLabel = self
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
        let path = self.repo_path(&format!("/labels/{}", encode_segment(name)));
        self.http.delete(&path).await
    }

    async fn list_milestones(&self, state: IssueStateFilter) -> Result<Vec<Milestone>> {
        #[derive(Deserialize)]
        struct GhMilestone {
            number: u64,
            title: String,
            description: Option<String>,
            state: String,
            open_issues: Option<u64>,
            closed_issues: Option<u64>,
            due_on: Option<DateTime<Utc>>,
            html_url: Option<String>,
        }
        let state_str = match state {
            IssueStateFilter::Open => "open",
            IssueStateFilter::Closed => "closed",
            IssueStateFilter::All => "all",
        };
        let query = vec![
            ("state", state_str.to_string()),
            ("per_page", "100".to_string()),
        ];
        let raw: Vec<GhMilestone> = self
            .http
            .paginate_link(&self.repo_path("/milestones"), &query, None)
            .await?;
        Ok(raw
            .into_iter()
            .map(|m| Milestone {
                number: m.number,
                title: m.title,
                description: m.description.unwrap_or_default(),
                state: m.state,
                open_issues: m.open_issues,
                closed_issues: m.closed_issues,
                due_on: m.due_on,
                url: m.html_url,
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
        struct GhMilestone {
            number: u64,
            title: String,
            description: Option<String>,
            state: String,
            open_issues: Option<u64>,
            closed_issues: Option<u64>,
            due_on: Option<DateTime<Utc>>,
            html_url: Option<String>,
        }
        let raw: GhMilestone = self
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
            number: raw.number,
            title: raw.title,
            description: raw.description.unwrap_or_default(),
            state: raw.state,
            open_issues: raw.open_issues,
            closed_issues: raw.closed_issues,
            due_on: raw.due_on,
            url: raw.html_url,
        })
    }

    async fn list_issue_reactions(&self, number: u64) -> Result<Vec<Reaction>> {
        #[derive(Deserialize)]
        struct GhReaction {
            id: u64,
            content: String,
            user: Option<GhUser>,
            created_at: Option<DateTime<Utc>>,
        }
        let path = self.repo_path(&format!("/issues/{number}/reactions"));
        let query = vec![("per_page", "100".to_string())];
        let raw: Vec<GhReaction> = self.http.paginate_link(&path, &query, None).await?;
        Ok(raw
            .into_iter()
            .map(|r| Reaction {
                id: Some(r.id.to_string()),
                content: normalize_reaction_content(&r.content),
                user: r.user.map(GhUser::into_model),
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
        struct GhReaction {
            id: u64,
            content: String,
            user: Option<GhUser>,
            created_at: Option<DateTime<Utc>>,
        }
        let normalized = normalize_reaction_content(content);
        let path = self.repo_path(&format!("/issues/{number}/reactions"));
        let raw: GhReaction = self
            .http
            .post_json(
                &path,
                &Body {
                    content: normalized,
                },
            )
            .await?;
        Ok(Reaction {
            id: Some(raw.id.to_string()),
            content: normalize_reaction_content(&raw.content),
            user: raw.user.map(GhUser::into_model),
            created_at: raw.created_at,
        })
    }

    async fn remove_issue_reaction(&self, number: u64, reaction: &str) -> Result<()> {
        let trimmed = reaction.trim();
        let reaction_id = if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
            trimmed.to_string()
        } else {
            let target = normalize_reaction_content(trimmed);
            let reactions = self.list_issue_reactions(number).await?;
            let matches: Vec<Reaction> = reactions
                .into_iter()
                .filter(|r| r.content == target)
                .collect();
            let chosen = if matches.len() > 1 {
                let me: Option<GhUser> = self.http.get_json("/user", &[]).await.ok();
                let my_login = me.map(|u| u.login);
                matches
                    .iter()
                    .find(|r| {
                        my_login.as_deref().is_some_and(|login| {
                            r.user.as_ref().is_some_and(|u| u.username == login)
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
        let path = self.repo_path(&format!(
            "/issues/{number}/reactions/{}",
            encode_segment(&reaction_id)
        ));
        self.http.delete(&path).await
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
            message: &'a str,
            content: String,
            branch: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            sha: Option<&'a str>,
        }
        let api_path = self.repo_path(&format!("/contents/{}", encode_file_path(path)));
        let body = Body {
            message,
            content: BASE64.encode(content),
            branch,
            sha: existing_sha,
        };
        let _: serde_json::Value = self.http.put_json(&api_path, &body).await?;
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
            message: &'a str,
            branch: &'a str,
            sha: &'a str,
        }
        let api_path = self.repo_path(&format!("/contents/{}", encode_file_path(path)));
        self.http
            .delete_with_body(
                &api_path,
                Some(&Body {
                    message,
                    branch,
                    sha: &sha,
                }),
            )
            .await
    }
}

/// GitHub user / organization owner provider.
pub struct GitHubOwner {
    http: HttpClient,
    owner_ref: OwnerRef,
}

impl GitHubOwner {
    pub fn new(owner_ref: OwnerRef, opts: &ClientOptions) -> Result<Self> {
        let token = resolve_token(
            ForgeKind::GitHub,
            &owner_ref.host,
            owner_ref.is_default_host,
            opts,
        );
        let http = HttpClient::new(
            &owner_ref.api_base_url,
            AuthScheme::Bearer,
            token,
            github_headers(),
            opts,
        )?;
        Ok(Self { http, owner_ref })
    }
}

#[async_trait]
impl ForgeOwner for GitHubOwner {
    fn forge(&self) -> ForgeKind {
        ForgeKind::GitHub
    }

    fn name(&self) -> &str {
        &self.owner_ref.name
    }

    async fn get_user(&self) -> Result<User> {
        let path = format!("/users/{}", encode_segment(&self.owner_ref.name));
        let raw: GhUser = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        let path = format!("/users/{}/repos", encode_segment(&self.owner_ref.name));
        let query = vec![("per_page", "100".to_string())];
        let raw: Vec<GhRepo> = self.http.paginate_link(&path, &query, opts.limit).await?;
        Ok(raw.into_iter().map(GhRepo::into_model).collect())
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
        let user_path = format!("/users/{}", encode_segment(&self.owner_ref.name));
        let user: GhUser = self.http.get_json(&user_path, &[]).await?;
        let endpoint = if user.kind.as_deref() == Some("Organization") {
            format!("/orgs/{}/repos", encode_segment(&self.owner_ref.name))
        } else {
            "/user/repos".to_string()
        };
        let raw: GhRepo = self.http.post_json(&endpoint, &body).await?;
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
// Private minimal GitHub REST v3 DTOs
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct GhRepo {
    name: String,
    full_name: String,
    owner: GhUserLite,
    description: Option<String>,
    default_branch: Option<String>,
    private: Option<bool>,
    archived: Option<bool>,
    fork: Option<bool>,
    stargazers_count: Option<u64>,
    forks_count: Option<u64>,
    open_issues_count: Option<u64>,
    language: Option<String>,
    topics: Option<Vec<String>>,
    license: Option<GhLicense>,
    html_url: String,
    clone_url: Option<String>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    pushed_at: Option<DateTime<Utc>>,
}

impl GhRepo {
    fn into_model(self) -> RepoInfo {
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
struct GhLicense {
    spdx_id: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
struct GhUserLite {
    login: String,
    avatar_url: Option<String>,
    html_url: Option<String>,
    site_admin: Option<bool>,
}

impl GhUserLite {
    fn into_model(self) -> User {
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
struct GhUser {
    login: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    name: Option<String>,
    email: Option<String>,
    avatar_url: Option<String>,
    bio: Option<String>,
    location: Option<String>,
    company: Option<String>,
    blog: Option<String>,
    html_url: Option<String>,
    site_admin: Option<bool>,
    followers: Option<u64>,
    following: Option<u64>,
    public_repos: Option<u64>,
    created_at: Option<DateTime<Utc>>,
}

impl GhUser {
    fn into_model(self) -> User {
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
struct GhContributor {
    login: String,
    avatar_url: Option<String>,
    html_url: Option<String>,
    contributions: u64,
}

impl GhContributor {
    fn into_model(self) -> User {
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
struct GhCombinedStatus {
    sha: String,
    state: String,
    statuses: Vec<GhStatusEntry>,
}

#[derive(Deserialize)]
struct GhStatusEntry {
    context: String,
    state: String,
    description: Option<String>,
    target_url: Option<String>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct GhRateLimitResponse {
    resources: GhRateLimitResources,
}

#[derive(Deserialize)]
struct GhRateLimitResources {
    core: GhRateLimitCore,
}

#[derive(Deserialize)]
struct GhRateLimitCore {
    limit: u64,
    remaining: u64,
    reset: i64,
}

#[derive(Deserialize)]
struct GhBranchSummary {
    name: String,
    commit: GhShaRef,
    protected: Option<bool>,
}

#[derive(Deserialize)]
struct GhBranchDetail {
    name: String,
    commit: GhCommit,
    protected: Option<bool>,
}

impl GhBranchDetail {
    fn into_model(self, default: bool) -> Branch {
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
struct GhShaRef {
    sha: String,
    url: Option<String>,
}

#[derive(Deserialize)]
struct GhTag {
    name: String,
    commit: GhShaRef,
}

#[derive(Deserialize)]
struct GhCommit {
    sha: String,
    commit: GhCommitInner,
    author: Option<GhUserLite>,
    committer: Option<GhUserLite>,
    parents: Option<Vec<GhShaRef>>,
    html_url: Option<String>,
    stats: Option<GhCommitStats>,
    files: Option<Vec<GhFileRef>>,
}

#[derive(Deserialize)]
struct GhCommitInner {
    message: String,
    author: Option<GhGitActor>,
    committer: Option<GhGitActor>,
    verification: Option<GhVerification>,
}

#[derive(Deserialize)]
struct GhGitActor {
    name: Option<String>,
    email: Option<String>,
    #[serde(default, deserialize_with = "crate::http::deserialize_opt_datetime")]
    date: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct GhVerification {
    verified: bool,
}

#[derive(Deserialize)]
struct GhCommitStats {
    additions: u64,
    deletions: u64,
    total: u64,
}

#[derive(Deserialize)]
struct GhFileRef {
    filename: String,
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
    fn into_model(self) -> Commit {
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
struct GhSearchCommitsResp {
    items: Vec<GhCommit>,
}

#[derive(Deserialize)]
struct GhCompare {
    ahead_by: u64,
    behind_by: u64,
    commits: Vec<GhCommit>,
    files: Option<Vec<GhCompareFile>>,
}

#[derive(Deserialize)]
struct GhCompareFile {
    filename: String,
    status: String,
    additions: u64,
    deletions: u64,
    patch: Option<String>,
}

#[derive(Deserialize)]
struct GhContentFile {
    path: String,
    sha: String,
    size: Option<u64>,
    content: Option<String>,
    download_url: Option<String>,
}

#[derive(Deserialize)]
struct GhContentEntry {
    name: String,
    path: String,
    sha: String,
    size: Option<u64>,
    #[serde(rename = "type")]
    kind: String,
    download_url: Option<String>,
}

#[derive(Deserialize)]
struct GhGitTreeResp {
    tree: Vec<GhGitTreeEntry>,
}

#[derive(Deserialize)]
struct GhGitTreeEntry {
    path: String,
    sha: String,
    size: Option<u64>,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct GhLabel {
    name: String,
    color: Option<String>,
    description: Option<String>,
    url: Option<String>,
}

impl GhLabel {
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
struct GhMilestone {
    title: String,
}

#[derive(Deserialize)]
struct GhIssue {
    number: u64,
    title: String,
    body: Option<String>,
    state: String,
    user: Option<GhUserLite>,
    assignees: Option<Vec<GhUserLite>>,
    labels: Option<Vec<GhLabel>>,
    milestone: Option<GhMilestone>,
    comments: Option<u64>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    html_url: Option<String>,
    pull_request: Option<serde_json::Value>,
}

impl GhIssue {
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
        }
    }
}

#[derive(Deserialize)]
struct GhPrBranch {
    #[serde(rename = "ref")]
    git_ref: String,
}

#[derive(Deserialize)]
struct GhPullRequest {
    number: u64,
    title: String,
    body: Option<String>,
    state: String,
    draft: Option<bool>,
    head: GhPrBranch,
    base: GhPrBranch,
    user: Option<GhUserLite>,
    assignees: Option<Vec<GhUserLite>>,
    labels: Option<Vec<GhLabel>>,
    merged_by: Option<GhUserLite>,
    mergeable: Option<bool>,
    commits: Option<u64>,
    review_comments: Option<u64>,
    additions: Option<u64>,
    deletions: Option<u64>,
    changed_files: Option<u64>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    merged_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    html_url: Option<String>,
}

impl GhPullRequest {
    fn into_model(self) -> PullRequest {
        let state = if self.merged_at.is_some() {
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
        }
    }
}

#[derive(Deserialize)]
struct GhComment {
    id: u64,
    body: Option<String>,
    user: GhUserLite,
    created_at: DateTime<Utc>,
    updated_at: Option<DateTime<Utc>>,
    in_reply_to_id: Option<u64>,
    html_url: Option<String>,
}

impl GhComment {
    fn into_model(self) -> Comment {
        Comment {
            id: self.id.to_string(),
            body: self.body.unwrap_or_default(),
            author: self.user.into_model(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            reply_to: self.in_reply_to_id.map(|id| id.to_string()),
            url: self.html_url,
        }
    }
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    download_count: Option<u64>,
    content_type: Option<String>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

impl GhAsset {
    fn into_model(self) -> Asset {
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
struct GhRelease {
    id: Option<u64>,
    upload_url: Option<String>,
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    target_commitish: Option<String>,
    author: Option<GhUserLite>,
    assets: Option<Vec<GhAsset>>,
    created_at: Option<DateTime<Utc>>,
    published_at: Option<DateTime<Utc>>,
    html_url: Option<String>,
}

impl GhRelease {
    fn into_model(self) -> Release {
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
struct GhIssueSearchResp {
    items: Vec<GhIssue>,
}

#[derive(Deserialize)]
struct GhTextMatch {
    fragment: Option<String>,
}

#[derive(Deserialize)]
struct GhCodeSearchItem {
    name: String,
    path: String,
    sha: Option<String>,
    html_url: Option<String>,
    text_matches: Option<Vec<GhTextMatch>>,
}

#[derive(Deserialize)]
struct GhCodeSearchResp {
    items: Vec<GhCodeSearchItem>,
}

#[derive(Deserialize)]
struct GhWorkflowsResp {
    workflows: Vec<GhWorkflow>,
}

#[derive(Deserialize)]
struct GhWorkflow {
    id: u64,
    name: String,
    path: String,
    state: String,
    badge_url: Option<String>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

impl GhWorkflow {
    fn into_model(self) -> Workflow {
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
struct GhWorkflowRun {
    id: u64,
    workflow_id: u64,
    name: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    head_branch: Option<String>,
    head_sha: Option<String>,
    run_number: Option<u64>,
    html_url: Option<String>,
    logs_url: Option<String>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    run_started_at: Option<DateTime<Utc>>,
}

impl GhWorkflowRun {
    fn into_model(self) -> WorkflowRun {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open_url;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn github_repo_info_issues_prs_file_and_releases() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor"))
            .and(header("x-github-api-version", "2022-11-28"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "githarbor",
                "full_name": "phil65/githarbor",
                "owner": {"login": "phil65"},
                "description": "Unified client",
                "default_branch": "main",
                "private": false,
                "archived": false,
                "fork": false,
                "stargazers_count": 42,
                "forks_count": 5,
                "open_issues_count": 3,
                "language": "Rust",
                "topics": ["git", "rust"],
                "license": {"spdx_id": "MIT"},
                "html_url": "https://github.com/phil65/githarbor"
            })))
            .mount(&server)
            .await;

        // Issues endpoint returns 1 real issue + 1 PR (which must be filtered out)
        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/issues"))
            .and(query_param("state", "open"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "number": 1,
                    "title": "Real issue",
                    "body": "Details",
                    "state": "open",
                    "user": {"login": "alice"},
                    "labels": [{"name": "bug", "color": "ff0000"}]
                },
                {
                    "number": 2,
                    "title": "Actually a PR",
                    "state": "open",
                    "pull_request": {"url": "https://api.github.com/repos/phil65/githarbor/pulls/2"}
                }
            ])))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/contents/README.md"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "path": "README.md",
                "sha": "abc123",
                "size": 5,
                "content": "aGVsbG8=\n"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/releases/latest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tag_name": "v1.0.0",
                "name": "v1.0.0",
                "body": "Initial release",
                "draft": false,
                "prerelease": false,
                "assets": [{
                    "name": "bin.tar.gz",
                    "browser_download_url": "https://example.com/bin.tar.gz",
                    "size": 1024,
                    "download_count": 7
                }]
            })))
            .mount(&server)
            .await;

        let opts = ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("ghp_test");
        let repo = open_url("https://github.com/phil65/githarbor", opts).unwrap();

        let info = repo.get_info().await.unwrap();
        assert_eq!(info.stars, 42);
        assert_eq!(info.license.as_deref(), Some("MIT"));
        assert_eq!(info.edit_base_uri, "edit/main/");

        let issues = repo.list_issues(&ListIssuesOpts::default()).await.unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].number, 1);
        assert_eq!(issues[0].title, "Real issue");

        let file = repo.get_file("README.md", None).await.unwrap();
        assert_eq!(file.text().unwrap(), "hello");

        let rel = repo
            .get_latest_release(&GetLatestReleaseOpts::default())
            .await
            .unwrap();
        assert_eq!(rel.tag_name, "v1.0.0");
        assert_eq!(rel.assets.len(), 1);
    }

    #[tokio::test]
    async fn github_upload_release_asset_and_search() {
        let server = MockServer::start().await;
        let upload_url = format!(
            "{}/uploads/repos/phil65/githarbor/releases/42/assets{{?name,label}}",
            server.uri()
        );

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/releases/tags/v0.2.0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": 42,
                "upload_url": upload_url,
                "tag_name": "v0.2.0",
                "name": "v0.2.0",
                "draft": false,
                "prerelease": false
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/uploads/repos/phil65/githarbor/releases/42/assets"))
            .and(query_param("name", "githarbor.tar.gz"))
            .and(query_param("label", "Linux binary"))
            .and(header("content-type", "application/gzip"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "name": "githarbor.tar.gz",
                "browser_download_url": "https://github.com/phil65/githarbor/releases/download/v0.2.0/githarbor.tar.gz",
                "size": 11,
                "download_count": 0,
                "content_type": "application/gzip"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/search/issues"))
            .and(query_param(
                "q",
                "timeout repo:phil65/githarbor is:issue is:open label:bug",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "total_count": 1,
                "items": [{
                    "number": 15,
                    "title": "Fix request timeout",
                    "body": "Details",
                    "state": "open",
                    "user": {"login": "alice"},
                    "labels": [{"name": "bug", "color": "d73a4a"}]
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/search/code"))
            .and(header("accept", "application/vnd.github.text-match+json"))
            .and(query_param(
                "q",
                "resolve_token repo:phil65/githarbor path:src extension:rs",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "total_count": 1,
                "items": [{
                    "name": "http.rs",
                    "path": "crates/githarbor/src/http.rs",
                    "sha": "abc123",
                    "html_url": "https://github.com/phil65/githarbor/blob/main/crates/githarbor/src/http.rs",
                    "text_matches": [{"fragment": "pub fn resolve_token(...)"}]
                }]
            })))
            .mount(&server)
            .await;

        let opts = ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("ghp_test");
        let repo = open_url("https://github.com/phil65/githarbor", opts).unwrap();
        assert!(repo.capabilities().code_search);

        let asset = repo
            .upload_release_asset(&UploadReleaseAsset {
                tag_name: "v0.2.0".into(),
                name: "githarbor.tar.gz".into(),
                label: Some("Linux binary".into()),
                content_type: Some("application/gzip".into()),
                bytes: b"binary-data".to_vec(),
            })
            .await
            .unwrap();
        assert_eq!(asset.name, "githarbor.tar.gz");
        assert_eq!(asset.size, 11);

        let issues = repo
            .search_issues(
                "timeout",
                &SearchIssuesOpts {
                    state: Some(IssueStateFilter::Open),
                    labels: vec!["bug".into()],
                    limit: Some(10),
                },
            )
            .await
            .unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].number, 15);

        let hits = repo
            .search_code(
                "resolve_token",
                &SearchCodeOpts {
                    git_ref: None,
                    path: Some("src".into()),
                    extension: Some("rs".into()),
                    limit: Some(10),
                },
            )
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "crates/githarbor/src/http.rs");
        assert_eq!(
            hits[0].snippet.as_deref(),
            Some("pub fn resolve_token(...)")
        );
    }

    #[tokio::test]
    async fn github_ci_debugging_loop_and_labels_milestones() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/runs"))
            .and(query_param("branch", "main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "workflow_runs": [{
                    "id": 4200,
                    "workflow_id": 99,
                    "name": "CI",
                    "status": "completed",
                    "conclusion": "failure",
                    "head_branch": "main",
                    "head_sha": "abc123",
                    "run_number": 12
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/runs/4200/jobs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jobs": [{
                    "id": 777,
                    "run_id": 4200,
                    "name": "test (ubuntu)",
                    "status": "completed",
                    "conclusion": "failure",
                    "runner_name": "GitHub Actions 4",
                    "steps": [{"name": "Run pytest", "status": "completed", "conclusion": "failure", "number": 3}]
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/jobs/777/logs"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string("FAILED tests/test_foo.py::test_bar\n"),
            )
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path(
                "/repos/phil65/githarbor/actions/workflows/ci.yml/dispatches",
            ))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path(
                "/repos/phil65/githarbor/actions/runs/4200/rerun-failed-jobs",
            ))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/phil65/githarbor/actions/runs/4200/cancel"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/phil65/githarbor/labels"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "name": "v0.3",
                "color": "0e8a16",
                "description": "Release 0.3"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/labels"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "name": "v0.3",
                    "color": "0e8a16",
                    "description": "Release 0.3"
                }])),
            )
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/repos/phil65/githarbor/labels/v0.3"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/phil65/githarbor/milestones"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "number": 3,
                "title": "v0.3.0",
                "description": "CI loop",
                "state": "open",
                "open_issues": 2,
                "closed_issues": 5
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/milestones"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "number": 3,
                    "title": "v0.3.0",
                    "description": "CI loop",
                    "state": "open"
                }])),
            )
            .mount(&server)
            .await;

        let repo = crate::open(
            "https://github.com/phil65/githarbor",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("tok"),
        )
        .unwrap();

        let runs = repo
            .list_workflow_runs(&ListWorkflowRunsOpts {
                branch: Some("main".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].id, "4200");

        let jobs = repo.list_workflow_jobs("4200").await.unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].steps[0].name, "Run pytest");

        let logs = repo.get_job_logs("777").await.unwrap();
        assert!(logs.contains("FAILED tests/test_foo.py"));

        repo.dispatch_workflow(&DispatchWorkflow {
            workflow_id: "ci.yml".into(),
            git_ref: "main".into(),
            inputs: BTreeMap::from([("env".into(), "staging".into())]),
        })
        .await
        .unwrap();
        repo.rerun_workflow_run("4200", true).await.unwrap();
        repo.cancel_workflow_run("4200").await.unwrap();

        let created_lbl = repo
            .create_label(&CreateLabel {
                name: "v0.3".into(),
                color: "#0e8a16".into(),
                description: Some("Release 0.3".into()),
            })
            .await
            .unwrap();
        assert_eq!(created_lbl.name, "v0.3");
        assert_eq!(repo.list_labels().await.unwrap().len(), 1);
        repo.delete_label("v0.3").await.unwrap();

        let ms = repo
            .create_milestone(&CreateMilestone {
                title: "v0.3.0".into(),
                description: Some("CI loop".into()),
                due_on: None,
            })
            .await
            .unwrap();
        assert_eq!(ms.number, 3);
        assert_eq!(
            repo.list_milestones(IssueStateFilter::Open)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn github_issue_and_pr_reactions() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/issues/12/reactions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "id": 77,
                    "content": "+1",
                    "user": { "login": "phil65" },
                    "created_at": "2026-01-01T00:00:00Z"
                }
            ])))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/phil65/githarbor/issues/12/reactions"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "id": 88,
                "content": "rocket",
                "user": { "login": "phil65" },
                "created_at": "2026-01-02T00:00:00Z"
            })))
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/repos/phil65/githarbor/issues/12/reactions/77"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/repos/phil65/githarbor/issues/12/reactions/88"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let repo = crate::open(
            "https://github.com/phil65/githarbor",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("tok"),
        )
        .unwrap();

        let list = repo.list_issue_reactions(12).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id.as_deref(), Some("77"));
        assert_eq!(list[0].content, "+1");

        let added = repo.add_pr_reaction(12, "rocket").await.unwrap();
        assert_eq!(added.id.as_deref(), Some("88"));
        assert_eq!(added.content, "rocket");

        // Remove by content (resolves id 77 via list) and by explicit id (88).
        repo.remove_issue_reaction(12, "thumbsup").await.unwrap();
        repo.remove_pr_reaction(12, "88").await.unwrap();
    }
}
