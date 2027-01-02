use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::commit_files::confirm_branch;
use crate::commit_search;
use crate::concurrent::map_concurrent;
use crate::error::{Error, Result};
use crate::events::{Changes, EventLog, EventSources, ForgeEvent, LogPage, MAX_ITEMS, last_change};
use crate::head::{confirm_if_expected, explain_refusal};
use crate::http::{
    AuthScheme, HttpClient, attribute_graphql_errors, encode_file_path, encode_segment,
    graphql_errors, header_map, resolve_token, retry_at_from_headers, search_value,
};
use crate::model::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitFiles,
    CommitStatus, CommitStatusState, CompareResult, ContributorSort, CreateIssue, CreateLabel,
    CreateMilestone, CreatePullRequest, CreatePullRequestReviewComment, CreateRelease,
    CreateRepoRequest, DiffFile, DispatchWorkflow, DispatchedRun, FileChange, FileContent,
    FileEntry, FileKind, ForgeKind, GetLatestReleaseOpts, Issue, IssueState, IssueStateFilter,
    JobAnnotation, Label, LanguageStats, LanguageUnit, ListCommitsOpts, ListContributorsOpts,
    ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts,
    ListWorkflowRunsOpts, MergeMethod, MergePullRequest, Milestone, PullRequest,
    PullRequestStateFilter, RateLimit, Reaction, Release, RepoInfo, Review, ReviewEvent,
    ReviewLineComment, ReviewThread, SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts,
    StatusCheck, SubmitReview, Tag, UpdateIssue, UpdatePullRequest, UploadReleaseAsset, User,
    Workflow, WorkflowArtifact, WorkflowJob, WorkflowRun, WorkflowStep, normalize_reaction_content,
};
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};
use types::*;

/// Bytes of text that go into the request for a tree. Everything else is uploaded file by file.
const MAX_INLINE: usize = 5 * 1024 * 1024;
/// How GitHub refuses to move a branch to a commit that is not on top of it.
const NOT_FAST_FORWARD: &str = "not a fast forward";

/// Entries that `/contents` gives for a directory. It does not say that there are more.
const MAX_CONTENTS: usize = 1000;

/// Validate a GitHub release asset `upload_url` before sending credentials and bytes.
///
/// Allows relative paths, origins matching `api_base`, `https://uploads.github.com` for default
/// `github.com`, and `uploads.<host>` (or `uploads.<rest>` for `api.<rest>`) on the same scheme
/// and port for GitHub Enterprise. Returns `Ok(Some(origin))` when an allowed alternate origin
/// needs [`HttpClient::for_base_url`].
fn validate_upload_url(api_base: &str, upload_base: &str) -> Result<Option<String>> {
    let trimmed = upload_base.trim();
    if trimmed.is_empty() {
        return Err(Error::Validation("release upload_url is empty".into()));
    }
    if trimmed.starts_with('/') && !trimmed.starts_with("//") && !trimmed.contains("://") {
        return Ok(None);
    }
    let base = url::Url::parse(api_base)
        .map_err(|e| Error::InvalidUrl(format!("invalid API base URL: {e}")))?;
    let target = url::Url::parse(trimmed)
        .map_err(|e| Error::Validation(format!("invalid release upload_url '{trimmed}': {e}")))?;
    if !matches!(target.scheme(), "http" | "https") {
        return Err(Error::Validation(format!(
            "refusing release upload_url with unsupported scheme '{}'",
            target.scheme()
        )));
    }
    if !target.username().is_empty() || target.password().is_some() {
        return Err(Error::Validation(
            "refusing release upload_url with embedded credentials".into(),
        ));
    }
    if target.origin() == base.origin() {
        return Ok(None);
    }
    let same_scheme_and_port = target.scheme() == base.scheme()
        && target.port_or_known_default() == base.port_or_known_default();
    if same_scheme_and_port
        && let (Some(url::Host::Domain(base_host)), Some(url::Host::Domain(target_host))) =
            (base.host(), target.host())
    {
        let base_host = base_host.to_ascii_lowercase();
        let target_host = target_host.to_ascii_lowercase();
        let is_default_uploads = base_host == "api.github.com"
            && base.scheme() == "https"
            && base.port().is_none()
            && target_host == "uploads.github.com";
        let is_ghe_uploads = target_host == format!("uploads.{base_host}")
            || base_host
                .strip_prefix("api.")
                .is_some_and(|rest| rest.contains('.') && target_host == format!("uploads.{rest}"));
        if is_default_uploads || is_ghe_uploads {
            return Ok(Some(target.origin().ascii_serialization()));
        }
    }
    Err(Error::Validation(format!(
        "refusing release asset upload to untrusted origin '{}'",
        target.origin().ascii_serialization()
    )))
}

fn github_headers() -> reqwest::header::HeaderMap {
    header_map(&[
        ("accept", "application/vnd.github+json"),
        ("x-github-api-version", "2022-11-28"),
    ])
}

/// Map the `errors` GitHub reports with HTTP 200 onto [`Error`].
fn graphql_error(
    operation: &str,
    errors: &[serde_json::Value],
    headers: &reqwest::header::HeaderMap,
) -> Error {
    let has_type = |wanted: &str| {
        errors
            .iter()
            .any(|e| e.get("type").and_then(|t| t.as_str()) == Some(wanted))
    };
    let message = errors
        .iter()
        .filter_map(|e| e.get("message").and_then(|m| m.as_str()))
        .collect::<Vec<_>>()
        .join("; ");
    if has_type("RATE_LIMITED") || message.to_ascii_lowercase().contains("rate limit") {
        Error::RateLimited {
            reset_at: retry_at_from_headers(headers),
            message,
        }
    } else if has_type("NOT_FOUND") {
        Error::NotFound(message)
    } else if ["FORBIDDEN", "INSUFFICIENT_SCOPES", "UNAUTHORIZED"]
        .into_iter()
        .any(has_type)
    {
        Error::Auth(message)
    } else {
        Error::Decode {
            context: format!("github graphql {operation}"),
            message,
        }
    }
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

    fn supports_return_run_details(&self) -> bool {
        let host = self.repo_ref.host.to_ascii_lowercase();
        host == "github.com"
            || host
                .strip_suffix(".ghe.com")
                .is_some_and(|prefix| !prefix.is_empty())
    }

    pub(crate) fn from_http(http: HttpClient, repo_ref: RepoRef) -> Self {
        Self { http, repo_ref }
    }

    /// Send a GraphQL request, mapping the `errors` GitHub reports with HTTP 200 onto [`Error`].
    async fn graphql(
        &self,
        operation: &str,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let path = self
            .repo_ref
            .api_base_url
            .strip_suffix("/api/v3")
            .map(|prefix| format!("{prefix}/api/graphql"))
            .unwrap_or_else(|| "/graphql".to_string());
        let (resp, headers): (serde_json::Value, _) =
            self.http.post_json_with_headers(&path, payload).await?;
        match graphql_errors(&resp) {
            Some(errors) => Err(graphql_error(operation, errors, &headers)),
            None => Ok(resp),
        }
    }

    /// Name of the account that the token belongs to.
    async fn viewer(&self) -> Result<String> {
        match self.http.get_json::<GhUser>("/user", &[]).await {
            Ok(user) => Ok(user.login),
            // The token of an app, such as the one in GitHub Actions, may not read `/user`.
            Err(Error::Auth(refused)) => {
                let query = serde_json::json!({ "query": "query { viewer { login } }" });
                let viewer = self.graphql("viewer", &query).await.ok();
                let login = viewer
                    .as_ref()
                    .and_then(|v| v.pointer("/data/viewer/login")?.as_str());
                login.map(str::to_string).ok_or(Error::Auth(refused))
            }
            Err(e) => Err(e),
        }
    }

    /// Id of the caller's own reaction with this name: others may have the same one, and some tokens
    /// can delete those, too.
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
        let viewer = self.viewer().await?;
        let mine = reactions.into_iter().find(|r| {
            let user = r.user.as_ref();
            user.is_some_and(|user| user.username.eq_ignore_ascii_case(&viewer))
        });
        mine.and_then(|r| r.id).ok_or_else(missing)
    }

    /// Kind and mode of what is at `path`, read directory by directory: a recursive listing is cut
    /// for large repositories.
    async fn tree_entry(
        &self,
        trees: &mut HashMap<String, Vec<GhGitTreeEntry>>,
        root: &str,
        path: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        let mut tree = root.to_string();
        let mut names = path.split('/').peekable();
        while let Some(name) = names.next() {
            if !trees.contains_key(&tree) {
                let api_path = self.repo_path(&format!("/git/trees/{tree}"));
                let resp: GhGitTreeResp = self.http.get_json(&api_path, &[]).await?;
                if resp.truncated {
                    return Err(Error::Validation(format!(
                        "the directory of '{path}' has too many files for GitHub to list"
                    )));
                }
                trees.insert(tree.clone(), resp.tree);
            }
            let Some(entry) = trees[&tree].iter().find(|e| e.path == name) else {
                return Ok(None);
            };
            if names.peek().is_none() {
                return Ok(Some((entry.kind.clone(), entry.mode.clone())));
            }
            if entry.kind != "tree" {
                return Err(Error::Validation(format!(
                    "'{path}' is inside of '{name}', which is not a directory"
                )));
            }
            tree = entry.sha.clone();
        }
        Ok(None)
    }

    /// What is in a directory with more entries than `/contents` gives, read directory by directory
    /// from the root.
    async fn list_large_directory(
        &self,
        git_ref: Option<&str>,
        directory: &str,
    ) -> Result<Vec<FileEntry>> {
        let mut tree = match git_ref {
            Some(git_ref) => git_ref.to_string(),
            None => self.resolve_default_branch().await?,
        };
        let mut names = directory.split('/').filter(|name| !name.is_empty());
        loop {
            let path = self.repo_path(&format!("/git/trees/{}", encode_segment(&tree)));
            let listed: GhGitTreeResp = self.http.get_json(&path, &[]).await?;
            if listed.truncated {
                return Err(Error::Validation(format!(
                    "'/{directory}' has too many files for GitHub to list"
                )));
            }
            let Some(name) = names.next() else {
                let entries = listed.tree.into_iter().map(|entry| {
                    let path = match directory {
                        "" => entry.path.clone(),
                        _ => format!("{directory}/{}", entry.path),
                    };
                    gh_tree_entry_to_model(path, entry)
                });
                return Ok(entries.collect());
            };
            let found = listed.tree.into_iter().find(|entry| entry.path == name);
            tree = found
                .ok_or_else(|| Error::NotFound(format!("directory '{directory}'")))?
                .sha;
        }
    }

    /// Walk subtrees when GitHub's recursive tree response was truncated.
    ///
    /// If `prefix` is non-empty, walks directly down to that path first and tries a recursive fetch
    /// of that subtree before falling back to level-by-level traversal. Returns `Error::Validation`
    /// if a single directory itself is truncated or the traversal exceeds the request budget.
    async fn walk_truncated_tree(&self, target_ref: &str, prefix: &str) -> Result<Vec<FileEntry>> {
        const MAX_TREE_REQUESTS: usize = 100;
        let mut requests = 0usize;
        let mut bump = || -> Result<()> {
            requests += 1;
            if requests > MAX_TREE_REQUESTS {
                return Err(Error::Validation(format!(
                    "GitHub truncated the tree response for '{}' and subtree traversal exceeded {MAX_TREE_REQUESTS} requests; pass a narrower path or recursive = false",
                    if prefix.is_empty() { "/" } else { prefix }
                )));
            }
            Ok(())
        };

        let (start_sha, try_recursive_first) = if prefix.is_empty() {
            (target_ref.to_string(), false)
        } else {
            let mut current_sha = target_ref.to_string();
            let mut segments = prefix.split('/').peekable();
            let mut found_sha = None;
            while let Some(seg) = segments.next() {
                bump()?;
                let api_path =
                    self.repo_path(&format!("/git/trees/{}", encode_segment(&current_sha)));
                let resp: GhGitTreeResp = self.http.get_json(&api_path, &[]).await?;
                if resp.truncated {
                    return Err(Error::Validation(format!(
                        "GitHub truncated the directory tree while resolving '{prefix}'"
                    )));
                }
                let Some(entry) = resp.tree.into_iter().find(|e| e.path == seg) else {
                    return Ok(Vec::new());
                };
                if segments.peek().is_none() {
                    if entry.kind == "tree" {
                        found_sha = Some(entry.sha);
                        break;
                    }
                    return Ok(vec![gh_tree_entry_to_model(prefix.to_string(), entry)]);
                }
                if entry.kind != "tree" {
                    return Ok(Vec::new());
                }
                current_sha = entry.sha;
            }
            match found_sha {
                Some(sha) => (sha, true),
                None => return Ok(Vec::new()),
            }
        };

        let mut entries = Vec::new();
        let mut queue = std::collections::VecDeque::new();
        queue.push_back((prefix.to_string(), start_sha, try_recursive_first));

        while let Some((dir_prefix, sha, try_recursive)) = queue.pop_front() {
            let api_path = self.repo_path(&format!("/git/trees/{}", encode_segment(&sha)));
            if try_recursive {
                bump()?;
                let query = vec![("recursive", "1".to_string())];
                let resp: GhGitTreeResp = self.http.get_json(&api_path, &query).await?;
                if !resp.truncated {
                    for e in resp.tree {
                        let full_path = if dir_prefix.is_empty() {
                            e.path.clone()
                        } else {
                            format!("{dir_prefix}/{}", e.path)
                        };
                        entries.push(gh_tree_entry_to_model(full_path, e));
                    }
                    continue;
                }
            }

            bump()?;
            let resp: GhGitTreeResp = self.http.get_json(&api_path, &[]).await?;
            if resp.truncated {
                return Err(Error::Validation(format!(
                    "GitHub truncated the directory tree at '{}'; pass a narrower path or recursive = false",
                    if dir_prefix.is_empty() {
                        "/"
                    } else {
                        &dir_prefix
                    }
                )));
            }
            for e in resp.tree {
                let full_path = if dir_prefix.is_empty() {
                    e.path.clone()
                } else {
                    format!("{dir_prefix}/{}", e.path)
                };
                if e.kind == "tree" {
                    queue.push_back((full_path.clone(), e.sha.clone(), true));
                }
                entries.push(gh_tree_entry_to_model(full_path, e));
            }
        }

        Ok(entries)
    }

    /// Comments of a list of the whole repository, by creation.
    async fn new_comments(
        &self,
        list: &str,
        since: Option<DateTime<Utc>>,
        max: usize,
    ) -> Result<LogPage> {
        #[derive(Deserialize)]
        struct Listed {
            /// Of a pull request too, unless it is on the diff.
            issue_url: Option<String>,
            pull_request_url: Option<String>,
            #[serde(flatten)]
            comment: GhComment,
        }
        // Without `since`, as the same URL is answered from the cache while nothing changes.
        let query = [
            ("sort", "created".to_string()),
            ("direction", "desc".to_string()),
            ("per_page", "50".to_string()),
        ];
        let (raw, truncated) = self
            .http
            .paginate_link_while(
                &self.repo_path(list),
                &query,
                max,
                |page: Vec<Listed>| page,
                |page| {
                    page.last()
                        .is_some_and(|c| Some(c.comment.created_at) >= since)
                },
                |_| true,
            )
            .await?;
        let event = |listed: Listed| {
            let on_diff = listed.pull_request_url.is_some();
            let url = listed.pull_request_url.or(listed.issue_url)?;
            let number = url.rsplit('/').next()?.parse().ok()?;
            let comment = listed.comment.into_model();
            let on_pull = comment.url.as_deref().is_some_and(|url| {
                let page = url.split('#').next().unwrap_or_default();
                page.rsplit('/').nth(1) == Some("pull")
            });
            // The two lists count their ids apart.
            let id = format!(
                "{}:{}",
                if on_diff { "diff_comment" } else { "comment" },
                comment.id
            );
            Some(ForgeEvent::comment(
                id,
                on_diff || on_pull,
                number,
                comment.created_at,
                comment,
            ))
        };
        Ok(LogPage {
            newest: raw.iter().map(|listed| listed.comment.created_at).max(),
            events: raw.into_iter().filter_map(event).collect(),
            truncated,
            ..Default::default()
        })
    }

    /// Send a request about a comment. On pull requests, the comments on lines of the diff have a list
    /// and ids of their own, which is tried when the other one does not have the comment.
    async fn on_comment<T, F>(
        &self,
        number: u64,
        comment_id: &str,
        is_pr: bool,
        send: impl Fn(String) -> F + Send,
    ) -> Result<T>
    where
        T: Send,
        F: Future<Output = Result<T>> + Send,
    {
        #[derive(Deserialize)]
        struct ReviewComment {
            pull_request_url: String,
        }
        let id = encode_segment(comment_id);
        let sent = send(self.repo_path(&format!("/issues/comments/{id}"))).await;
        if !is_pr || !matches!(sent, Err(Error::NotFound(_))) {
            return sent;
        }
        let path = self.repo_path(&format!("/pulls/comments/{id}"));
        match self.http.get_json::<ReviewComment>(&path, &[]).await {
            Ok(found) if found.pull_request_url.ends_with(&format!("/{number}")) => {
                send(path).await
            }
            Ok(_) | Err(Error::NotFound(_)) => sent,
            // Not known whether there is such a comment.
            Err(e) => Err(e),
        }
    }

    /// The repository for the text of a search and for its results.
    fn here(&self) -> Here {
        Here {
            name: format!("{}/{}", self.repo_ref.owner, self.repo_ref.name),
            elsewhere: AtomicUsize::new(0),
        }
    }

    /// Whether to search again: GitHub finds a renamed repository by its old name, but the results
    /// have the new one. Asked only when all results were of other repositories.
    async fn has_new_name(&self, here: &mut Here, found_nothing: bool) -> Result<bool> {
        if !found_nothing || *here.elsewhere.get_mut() == 0 {
            return Ok(false);
        }
        let repo: GhFoundIn = self.http.get_json(&self.repo_path(""), &[]).await?;
        if repo.full_name.eq_ignore_ascii_case(&here.name) {
            return Ok(false);
        }
        here.name = repo.full_name;
        *here.elsewhere.get_mut() = 0;
        Ok(true)
    }

    fn repo_path(&self, suffix: &str) -> String {
        format!(
            "/repos/{}/{}{suffix}",
            encode_segment(&self.repo_ref.owner),
            encode_segment(&self.repo_ref.name)
        )
    }

    /// GitHub's search has no filter for paths and covers the default branch only.
    async fn search_listed_commits(
        &self,
        query: &str,
        branch: Option<String>,
        path: Option<String>,
        limit: Option<usize>,
    ) -> Result<Vec<Commit>> {
        if limit == Some(0) {
            return Ok(Vec::new());
        }
        let mut params = vec![("per_page", "100".to_string())];
        params.extend(branch.map(|branch| ("sha", branch)));
        params.extend(path.map(|path| ("path", path)));
        let matching = AtomicUsize::new(0);
        let (read, beyond) = self
            .http
            .paginate_link_while(
                &self.repo_path("/commits"),
                &params,
                commit_search::MAX_COMMITS,
                |page: Vec<GhCommit>| page,
                |page| {
                    let matches = |c: &&GhCommit| commit_search::matches(&c.commit.message, query);
                    let new = page.iter().filter(matches).count();
                    let all = matching.fetch_add(new, Ordering::Relaxed) + new;
                    limit.is_none_or(|limit| all < limit)
                },
                |_| true,
            )
            .await?;
        let read = read.into_iter().map(GhCommit::into_model).collect();
        commit_search::found(read, query, limit, beyond)
    }

    /// The full SHA of a commit that may be given as the name of a branch or tag, or shortened.
    async fn commit_sha(&self, git_ref: &str) -> Result<String> {
        let is_full = matches!(git_ref.len(), 40 | 64);
        if is_full && git_ref.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(git_ref.to_string());
        }
        Ok(self.get_commit(git_ref).await?.sha)
    }

    /// A branch without `default`, which takes another request.
    async fn read_branch(&self, name: &str) -> Result<Branch> {
        let path = self.repo_path(&format!("/branches/{}", encode_segment(name)));
        let raw: GhBranchDetail = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model(false))
    }

    async fn resolve_default_branch(&self) -> Result<String> {
        Ok(self.get_info().await?.default_branch)
    }
}

/// The full name of the repository to search in, and how many results were of others. The text of a
/// search can have a `repo:` or `org:` of its own, from the title of an issue for example, and GitHub
/// then searches there, too.
struct Here {
    name: String,
    elsewhere: AtomicUsize,
}

impl Here {
    fn has(&self, full_name: Option<&str>) -> bool {
        let has = full_name.is_none_or(|found| found.eq_ignore_ascii_case(&self.name));
        self.elsewhere
            .fetch_add(usize::from(!has), Ordering::Relaxed);
        has
    }
}

/// A review comment without its commit. GitHub refuses lines that are not in the diff.
fn line_comment(comment: &ReviewLineComment) -> serde_json::Value {
    let side = if comment.is_old_side() {
        "LEFT"
    } else {
        "RIGHT"
    };
    let mut body = serde_json::json!({
        "path": comment.path,
        "line": comment.line,
        "side": side,
        "body": comment.body,
    });
    if let Some(start) = comment.range_start() {
        body["start_line"] = serde_json::json!(start);
        body["start_side"] = serde_json::json!(side);
    }
    body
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
        // GitHub returns contributors ordered by commit count; when sorting by name we must fetch
        // all pages before sorting and truncating to `opts.limit`.
        let fetch_limit = match opts.sort_by {
            ContributorSort::Commits => opts.limit,
            ContributorSort::Name => None,
        };
        let mut raw: Vec<GhContributor> = self
            .http
            .paginate_link(&self.repo_path("/contributors"), &query, fetch_limit)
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
                if let Some(max) = opts.limit {
                    raw.truncate(max);
                }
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
        #[derive(Deserialize)]
        struct GhCheckOutput {
            title: Option<String>,
        }
        #[derive(Deserialize)]
        struct GhCheckRun {
            name: String,
            status: Option<String>,
            conclusion: Option<String>,
            html_url: Option<String>,
            details_url: Option<String>,
            started_at: Option<DateTime<Utc>>,
            completed_at: Option<DateTime<Utc>>,
            output: Option<GhCheckOutput>,
        }
        #[derive(Deserialize)]
        struct GhCheckRunsResp {
            #[serde(default)]
            check_runs: Vec<GhCheckRun>,
        }

        let encoded = encode_segment(git_ref);
        let status_path = self.repo_path(&format!("/commits/{encoded}/status"));
        let per_page = [("per_page", "100".to_string())];
        let mut sha = String::new();
        let mut combined_state = String::new();
        let statuses = self
            .http
            .paginate_link_envelope(&status_path, &per_page, None, |page: GhCombinedStatus| {
                sha = page.sha;
                combined_state = page.state;
                page.statuses
            })
            .await?;
        let mut checks: Vec<StatusCheck> = statuses
            .into_iter()
            .map(|s| StatusCheck {
                context: s.context,
                state: CommitStatusState::parse_loose(&s.state),
                description: s.description,
                target_url: s.target_url,
                created_at: s.created_at,
                updated_at: s.updated_at,
            })
            .collect();

        let check_runs_path = self.repo_path(&format!("/commits/{encoded}/check-runs"));
        let check_runs: Vec<GhCheckRun> = match self
            .http
            .paginate_link_envelope(
                &check_runs_path,
                &per_page,
                None,
                |page: GhCheckRunsResp| page.check_runs,
            )
            .await
        {
            Ok(runs) => runs,
            Err(Error::NotFound(_)) => Vec::new(),
            Err(err) => return Err(err),
        };
        for cr in check_runs {
            let status_str = cr.status.as_deref().unwrap_or("");
            let state = if !status_str.eq_ignore_ascii_case("completed") {
                CommitStatusState::Pending
            } else {
                match cr.conclusion.as_deref() {
                    Some("success" | "neutral" | "skipped") => CommitStatusState::Success,
                    Some("failure" | "timed_out" | "action_required" | "startup_failure") => {
                        CommitStatusState::Failure
                    }
                    Some("cancelled" | "canceled" | "stale") => CommitStatusState::Error,
                    _ => CommitStatusState::Unknown,
                }
            };
            checks.push(StatusCheck {
                context: cr.name,
                state,
                description: cr.output.and_then(|o| o.title).or(cr.conclusion),
                target_url: cr.html_url.or(cr.details_url),
                created_at: cr.started_at,
                updated_at: cr.completed_at,
            });
        }

        let state = if checks.is_empty() {
            CommitStatusState::parse_loose(&combined_state)
        } else if checks.iter().any(|c| c.state == CommitStatusState::Error) {
            CommitStatusState::Error
        } else if checks.iter().any(|c| c.state == CommitStatusState::Failure) {
            CommitStatusState::Failure
        } else if checks.iter().any(|c| c.state == CommitStatusState::Pending) {
            CommitStatusState::Pending
        } else if checks.iter().all(|c| c.state == CommitStatusState::Success) {
            CommitStatusState::Success
        } else {
            CommitStatusState::Unknown
        };

        Ok(CommitStatus { sha, state, checks })
    }

    async fn get_branch(&self, name: &str) -> Result<Branch> {
        let (branch, default) = tokio::join!(self.read_branch(name), self.resolve_default_branch());
        let mut branch = branch?;
        branch.default = default.is_ok_and(|default| default == branch.name);
        Ok(branch)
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

        let base_commit = self.commit_sha(base_commit).await?;
        let body = Body {
            r#ref: format!("refs/heads/{name}"),
            sha: &base_commit,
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
        let base_path = self.repo_path(&format!(
            "/compare/{}...{}",
            encode_segment(base),
            encode_segment(head)
        ));
        let query = vec![("per_page", "100".to_string()), ("page", "1".to_string())];
        let (first, mut headers): (GhCompare, _) =
            self.http.get_json_with_headers(&base_path, &query).await?;
        let ahead_by = first.ahead_by;
        let behind_by = first.behind_by;
        let expected_commits = first.total_commits.unwrap_or(ahead_by);

        let mut total_additions = 0u64;
        let mut total_deletions = 0u64;
        let files: Vec<DiffFile> = first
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
        if files.len() >= 300 {
            tracing::warn!(
                repo = %format!("{}/{}", self.repo_ref.owner, self.repo_ref.name),
                base,
                head,
                "GitHub compare API caps returned files at 300; file list and line totals may be incomplete"
            );
        }

        let mut commits: Vec<Commit> = first
            .commits
            .into_iter()
            .map(GhCommit::into_model)
            .collect();
        let mut seen_shas: std::collections::HashSet<String> =
            commits.iter().map(|c| c.sha.clone()).collect();
        let mut seen_urls: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut page: usize = 1;
        let mut last_page_len = commits.len();

        loop {
            let next_req: Option<(String, Vec<(&str, String)>)> =
                if let Some(next_url) = crate::http::parse_next_link(&headers) {
                    let resolved = self.http.resolve_next_link(&next_url)?;
                    if !seen_urls.insert(resolved.clone()) {
                        return Err(Error::Validation(format!(
                            "server returned a repeated pagination link: '{resolved}'"
                        )));
                    }
                    Some((resolved, Vec::new()))
                } else if last_page_len >= 100 && (commits.len() as u64) < expected_commits {
                    page += 1;
                    Some((
                        base_path.clone(),
                        vec![("per_page", "100".to_string()), ("page", page.to_string())],
                    ))
                } else {
                    None
                };

            let Some((next_path, next_query)) = next_req else {
                break;
            };
            let (raw, next_headers): (GhCompare, _) = self
                .http
                .get_json_with_headers(&next_path, &next_query)
                .await?;
            headers = next_headers;
            last_page_len = raw.commits.len();
            if last_page_len == 0 {
                break;
            }
            let mut added = 0usize;
            for c in raw.commits {
                let commit = c.into_model();
                if seen_shas.insert(commit.sha.clone()) {
                    commits.push(commit);
                    added += 1;
                }
            }
            if added == 0 {
                break;
            }
        }

        Ok(CompareResult {
            base: base.to_string(),
            head: head.to_string(),
            ahead_by: Some(ahead_by),
            behind_by: Some(behind_by),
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
        // The same commit on every page, with 300 of its files.
        let mut commit = None;
        let files = self
            .http
            .paginate_link_envelope(&path, &[], None, |mut page: GhCommit| {
                let files = page.files.take().unwrap_or_default();
                commit.get_or_insert(page);
                files
            })
            .await?;
        let mut commit = commit.ok_or_else(|| Error::NotFound(format!("commit '{sha}'")))?;
        commit.files = Some(files);
        Ok(commit.into_model())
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
        let given = |filter: &Option<String>| filter.clone().filter(|f| !f.is_empty());
        let (branch, path) = (given(&opts.branch), given(&opts.path));
        let by_forge = match (&branch, &path) {
            (None, None) => true,
            (Some(branch), None) => self
                .resolve_default_branch()
                .await
                .is_ok_and(|default| default == *branch),
            _ => false,
        };
        if !by_forge {
            return self
                .search_listed_commits(query_str, branch, path, opts.limit)
                .await;
        }
        let per_page = opts.limit.unwrap_or(100).clamp(1, 100).to_string();
        let mut here = self.here();
        let raw: Vec<GhCommit> = loop {
            let q = format!("{query_str} repo:{}", here.name);
            let found: Vec<GhCommit> = self
                .http
                .paginate_link_envelope(
                    "/search/commits",
                    &[("q", q), ("per_page", per_page.clone())],
                    opts.limit,
                    |mut resp: GhSearchCommitsResp| {
                        let found_in =
                            |c: &GhCommit| Some(c.repository.as_ref()?.full_name.clone());
                        resp.items.retain(|c| here.has(found_in(c).as_deref()));
                        resp.items
                    },
                )
                .await?;
            if !self.has_new_name(&mut here, found.is_empty()).await? {
                break found;
            }
        };
        Ok(raw.into_iter().map(GhCommit::into_model).collect())
    }

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        let api_path = self.repo_path(&format!("/contents/{}", encode_file_path(path)));
        let mut query = Vec::new();
        if let Some(r) = git_ref {
            query.push(("ref", r.to_string()));
        }
        let raw: GhContentFile = self.http.get_json(&api_path, &query).await?;
        if raw.kind.as_deref() == Some("submodule") || raw.submodule_git_url.is_some() {
            return Err(Error::Validation(format!(
                "'{path}' is a submodule, not a file: commit {} of {}",
                raw.sha,
                raw.submodule_git_url
                    .as_deref()
                    .unwrap_or("another repository")
            )));
        }
        let has_inline_base64 = raw.encoding.as_deref() != Some("none")
            && raw
                .content
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty() || raw.size == Some(0));

        let bytes = if has_inline_base64 && let Some(encoded) = raw.content {
            let cleaned: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
            BASE64.decode(cleaned).map_err(|e| Error::Decode {
                context: format!("base64 content for '{path}'"),
                message: e.to_string(),
            })?
        } else if raw.size.unwrap_or(0) > 0 || raw.download_url.is_some() {
            // Files > 1 MB return `encoding: "none", content: ""` from `/contents/{path}`.
            // Request raw bytes from the API origin directly (keeps auth on-origin, up to 100 MB)
            // and fall back to `download_url` (which never receives API credentials cross-origin).
            match self
                .http
                .get_bytes_with_accept(&api_path, &query, "application/vnd.github.raw+json")
                .await
            {
                Ok(b) => b,
                Err(_) if raw.download_url.is_some() => {
                    self.http
                        .get_bytes(raw.download_url.as_deref().unwrap(), &[])
                        .await?
                }
                Err(e) => return Err(e),
            }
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
            if resp.truncated {
                return self.walk_truncated_tree(&target_ref, prefix).await;
            }
            let prefix_with_slash = format!("{prefix}/");
            let entries = resp
                .tree
                .into_iter()
                .filter(|e| {
                    if prefix.is_empty() {
                        true
                    } else if e.path == prefix {
                        e.kind != "tree"
                    } else {
                        e.path.starts_with(&prefix_with_slash)
                    }
                })
                .map(|e| {
                    let full_path = e.path.clone();
                    gh_tree_entry_to_model(full_path, e)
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
        if raw.len() >= MAX_CONTENTS {
            return self.list_large_directory(git_ref, prefix).await;
        }
        Ok(raw
            .into_iter()
            .map(|e| {
                let kind = match e.kind.as_str() {
                    _ if e.is_submodule() => FileKind::Submodule,
                    "dir" => FileKind::Dir,
                    "symlink" => FileKind::Symlink,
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
        if opts.limit == Some(0) {
            return Ok(Vec::new());
        }
        if let Some(git_ref) = opts
            .git_ref
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
        {
            let default = self.resolve_default_branch().await?;
            if default != git_ref.trim_start_matches("refs/heads/") {
                return Err(Error::NotSupported {
                    feature: "code_search on a ref other than the default branch",
                    forge: ForgeKind::GitHub,
                });
            }
        }
        let mut filters = String::new();
        if let Some(ref p) = opts.path {
            let p = p.trim();
            if !p.is_empty() {
                filters.push_str(&format!(" path:{}", search_value(p)));
            }
        }
        if let Some(ref ext) = opts.extension {
            let ext = ext.trim().trim_start_matches('.');
            if !ext.is_empty() {
                filters.push_str(&format!(" extension:{}", search_value(ext)));
            }
        }
        let per_page = opts.limit.unwrap_or(100).clamp(1, 100);
        let mut here = self.here();
        let items: Vec<GhCodeSearchItem> = loop {
            let q = format!("{} repo:{}{filters}", query.trim(), here.name);
            let found: Vec<GhCodeSearchItem> = self
                .http
                .paginate_link_envelope_with_accept(
                    "/search/code",
                    &[("q", q), ("per_page", per_page.to_string())],
                    "application/vnd.github.text-match+json",
                    opts.limit,
                    |mut resp: GhCodeSearchResp| {
                        resp.items.retain(|item| {
                            here.has(item.repository.as_ref().map(|r| r.full_name.as_str()))
                        });
                        resp.items
                    },
                )
                .await?;
            if !self.has_new_name(&mut here, found.is_empty()).await? {
                break found;
            }
        };
        let results: Vec<CodeSearchResult> = items
            .into_iter()
            .map(|item| {
                let snippet = item
                    .text_matches
                    .and_then(|ms| ms.into_iter().find_map(|m| m.fragment));
                CodeSearchResult {
                    path: item.path,
                    name: item.name,
                    sha: item.sha,
                    // GitHub code search always searches the default branch, not an arbitrary ref.
                    git_ref: None,
                    line: None,
                    snippet,
                    url: item.html_url,
                }
            })
            .collect();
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
        let mut filters = " is:issue".to_string();
        match opts.state {
            Some(IssueStateFilter::Open) => filters.push_str(" is:open"),
            Some(IssueStateFilter::Closed) => filters.push_str(" is:closed"),
            Some(IssueStateFilter::All) | None => {}
        }
        for label in &opts.labels {
            let l = label.trim();
            if !l.is_empty() {
                filters.push_str(&format!(" label:{}", search_value(l)));
            }
        }
        let per_page = opts.limit.unwrap_or(100).clamp(1, 100);
        let mut here = self.here();
        let raw: Vec<GhIssue> = loop {
            let q = format!("{} repo:{}{filters}", query.trim(), here.name);
            let found: Vec<GhIssue> = self
                .http
                .paginate_link_envelope(
                    "/search/issues",
                    &[("q", q), ("per_page", per_page.to_string())],
                    opts.limit,
                    |resp: GhIssueSearchResp| {
                        resp.items
                            .into_iter()
                            .filter(|i| i.pull_request.is_none())
                            .filter(|i| {
                                let url = i.repository_url.as_deref();
                                here.has(url.and_then(|u| Some(u.rsplit_once("/repos/")?.1)))
                            })
                            .collect()
                    },
                )
                .await?;
            if !self.has_new_name(&mut here, found.is_empty()).await? {
                break found;
            }
        };
        Ok(raw.into_iter().map(GhIssue::into_model).collect())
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
        let path = self.repo_path(&format!("/pulls/{}/comments", req.number));
        let mut body = line_comment(&req.line_comment());
        body["commit_id"] = serde_json::json!(req.commit_id);
        let raw: GhComment = self.http.post_json(&path, &body).await?;
        Ok(raw.into_model())
    }

    /// GitHub has no check of the head for a review: `commit_id` only says which commit it is
    /// about. So the head is read right before the write, and a push in between is not noticed.
    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            event: &'static str,
            body: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            commit_id: Option<&'a str>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            comments: Vec<serde_json::Value>,
        }
        #[derive(Deserialize)]
        struct ReviewResp {
            id: u64,
            body: Option<String>,
            user: Option<GhUserLite>,
            submitted_at: Option<DateTime<Utc>>,
            html_url: Option<String>,
        }
        let event = match req.event {
            ReviewEvent::Approve => "APPROVE",
            ReviewEvent::RequestChanges => "REQUEST_CHANGES",
            ReviewEvent::Comment => "COMMENT",
        };
        let commit_id = match req.expected_head_sha {
            // The lines count in one commit, so name it.
            None if !req.comments.is_empty() => self.get_pr_head_sha(number).await?,
            ref expected => {
                let head = self.get_pr_head_sha(number);
                confirm_if_expected(expected.as_deref(), number, head).await?
            }
        };
        let path = self.repo_path(&format!("/pulls/{number}/reviews"));
        let sent: Result<ReviewResp> = self
            .http
            .post_json(
                &path,
                &Body {
                    event,
                    body: &req.body,
                    commit_id: commit_id.as_deref(),
                    comments: req.comments.iter().map(line_comment).collect(),
                },
            )
            .await;
        let pinned = commit_id
            .as_deref()
            .filter(|_| req.expected_head_sha.is_some());
        let resp = explain_refusal(sent, pinned, None, self.get_pr_head_sha(number)).await?;
        Ok(Comment {
            id: resp.id.to_string(),
            body: resp.body.unwrap_or_else(|| req.body.clone()),
            author: resp
                .user
                .map(GhUserLite::into_model)
                .unwrap_or_else(ghost_user),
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
            #[serde(skip_serializing_if = "Option::is_none")]
            sha: Option<&'a str>,
        }
        #[derive(Deserialize)]
        struct PrBranches {
            head: GhPrBranch,
            base: GhPrBranch,
        }

        let sha = confirm_if_expected(
            req.expected_head_sha.as_deref(),
            number,
            self.get_pr_head_sha(number),
        )
        .await?;
        let head_branch_to_delete = if req.delete_branch {
            let pr_path = self.repo_path(&format!("/pulls/{number}"));
            let pr: PrBranches = self.http.get_json(&pr_path, &[]).await?;
            // Delete only a branch known to live here: a deleted fork reports no head repository,
            // and its branch name can match an unrelated branch of this one.
            (is_from_fork(&pr.head, &pr.base) == Some(false)).then_some(pr.head.git_ref)
        } else {
            None
        };

        let merge_method = match req.method {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        };
        let path = self.repo_path(&format!("/pulls/{number}/merge"));
        let merged = self
            .http
            .put_empty(
                &path,
                &Body {
                    merge_method,
                    commit_title: req.commit_title.as_deref(),
                    commit_message: req.commit_message.as_deref(),
                    sha: sha.as_deref(),
                },
            )
            .await;
        explain_refusal(
            merged,
            sha.as_deref(),
            Some("head branch was modified"),
            self.get_pr_head_sha(number),
        )
        .await?;

        if let Some(head_ref) = head_branch_to_delete {
            let ref_path =
                self.repo_path(&format!("/git/refs/heads/{}", encode_file_path(&head_ref)));
            match self.http.delete(&ref_path).await {
                Ok(()) | Err(Error::NotFound(_)) | Err(Error::Validation(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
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
        let release: GhRelease = match self.http.get_json(&rel_path, &[]).await {
            Ok(r) => r,
            Err(Error::NotFound(_)) => {
                // Draft releases are omitted from `/releases/tags/{tag}` on GitHub; scan `/releases`.
                let all: Vec<GhRelease> = self
                    .http
                    .paginate_link(
                        &self.repo_path("/releases"),
                        &[("per_page", "100".to_string())],
                        None,
                    )
                    .await?;
                all.into_iter()
                    .find(|r| r.tag_name == req.tag_name)
                    .ok_or_else(|| Error::NotFound(format!("release tag '{}'", req.tag_name)))?
            }
            Err(e) => return Err(e),
        };
        let upload_base = if let Some(ref tpl) = release.upload_url
            && !tpl.trim().is_empty()
        {
            tpl.split('{').next().unwrap_or(tpl).trim().to_string()
        } else if let Some(id) = release.id {
            self.repo_path(&format!("/releases/{id}/assets"))
        } else {
            return Err(Error::Decode {
                context: rel_path,
                message: "release response missing both upload_url and id".into(),
            });
        };
        let upload_http = match validate_upload_url(self.http.base_url(), &upload_base)? {
            Some(origin) => self.http.for_base_url(origin),
            None => self.http.clone(),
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
        let raw: GhAsset = upload_http
            .post_bytes(&upload_base, &query, ct, req.bytes.clone())
            .await?;
        Ok(raw.into_model())
    }

    async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        let raw: Vec<GhWorkflow> = self
            .http
            .paginate_link_envelope(
                &self.repo_path("/actions/workflows"),
                &[("per_page", "100".to_string())],
                None,
                |resp: GhWorkflowsResp| resp.workflows,
            )
            .await?;
        Ok(raw.into_iter().map(GhWorkflow::into_model).collect())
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
        let per_page = opts.limit.unwrap_or(100).clamp(1, 100);
        let mut query = vec![("per_page", per_page.to_string())];
        if let Some(ref branch) = opts.branch {
            query.push(("branch", branch.clone()));
        }
        if let Some(ref status) = opts.status {
            query.push(("status", status.clone()));
        }
        let raw: Vec<GhWorkflowRun> = self
            .http
            .paginate_link_envelope(&path, &query, opts.limit, |resp: RunsResp| {
                resp.workflow_runs
            })
            .await?;
        Ok(raw.into_iter().map(GhWorkflowRun::into_model).collect())
    }

    fn event_sources(&self) -> EventSources {
        EventSources {
            pull_requests: true,
            workflow_runs: true,
            comments: true,
            reviews: true,
            releases: true,
            pushes: true,
        }
    }

    async fn changed_pull_requests(
        &self,
        since: Option<DateTime<Utc>>,
        max: usize,
    ) -> Result<Changes<PullRequest>> {
        let query = [
            ("state", "all".to_string()),
            ("sort", "updated".to_string()),
            ("direction", "desc".to_string()),
            ("per_page", "50".to_string()),
        ];
        let (raw, truncated) = self
            .http
            .paginate_link_while(
                &self.repo_path("/pulls"),
                &query,
                max,
                |page: Vec<GhPullRequest>| page,
                |page| page.last().is_some_and(|pr| pr.updated_at >= since),
                |_| true,
            )
            .await?;
        Ok(Changes {
            items: raw.into_iter().map(GhPullRequest::into_model).collect(),
            truncated,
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
        #[derive(Deserialize)]
        struct RunsResp {
            workflow_runs: Vec<GhWorkflowRun>,
        }
        let path = self.repo_path("/actions/runs");
        let list = async {
            let query = [("per_page", "50".to_string())];
            let more =
                |page: &[GhWorkflowRun]| page.last().is_some_and(|run| run.created_at >= since);
            let runs = |resp: RunsResp| resp.workflow_runs;
            self.http
                .paginate_link_while(&path, &query, max, runs, more, |_| true)
                .await
        };
        // The list is sorted by creation: a run that is started again stays where it was.
        let with_status = async |status: &str| {
            let query = [
                ("status", status.to_string()),
                ("per_page", "100".to_string()),
            ];
            let runs = |resp: RunsResp| resp.workflow_runs;
            self.http
                .paginate_link_while(&path, &query, MAX_ITEMS, runs, |_| true, |_| true)
                .await
        };
        let ((raw, truncated), (running, _), (queued, _)) =
            tokio::try_join!(list, with_status("in_progress"), with_status("queued"))?;
        let items: Vec<WorkflowRun> = raw.into_iter().map(GhWorkflowRun::into_model).collect();
        // A job waits for a runner for a day at most. Some runs stay queued forever.
        let stuck = Some(Utc::now() - chrono::Duration::days(2));
        let queued = queued.into_iter().map(GhWorkflowRun::into_model);
        let queued = queued.filter(|run| last_change(run) >= stuck);
        let running = running.into_iter().map(GhWorkflowRun::into_model);
        Ok(Changes {
            older: running.chain(queued).collect(),
            older_until: None,
            items,
            truncated,
            complete: false,
        })
    }

    async fn event_log(
        &self,
        log: EventLog,
        since: Option<DateTime<Utc>>,
        start: bool,
    ) -> Result<LogPage> {
        // At the start the first page has all that is needed.
        let max = if start { 1 } else { MAX_ITEMS };
        match log {
            EventLog::Comments => {
                let (talk, on_diff) = tokio::try_join!(
                    self.new_comments("/issues/comments", since, max),
                    self.new_comments("/pulls/comments", since, max),
                )?;
                Ok(LogPage {
                    events: talk.events.into_iter().chain(on_diff.events).collect(),
                    newest: talk.newest.max(on_diff.newest),
                    truncated: talk.truncated || on_diff.truncated,
                    ..Default::default()
                })
            }
            EventLog::Releases => {
                // Not in the order they were published. Few per page: they can be large, and only
                // an answer of less than 2 MB is kept for the next poll.
                let (raw, truncated) = self
                    .http
                    .paginate_link_while(
                        &self.repo_path("/releases"),
                        &[("per_page", "20".to_string())],
                        max,
                        |page: Vec<GhRelease>| page,
                        |page| page.iter().any(|release| release.published_at >= since),
                        |release| !release.draft && release.published_at.is_some(),
                    )
                    .await?;
                Ok(LogPage {
                    newest: raw.iter().filter_map(|release| release.published_at).max(),
                    events: raw
                        .into_iter()
                        .filter_map(|release| {
                            Some(ForgeEvent::release(
                                release.id?.to_string(),
                                release.published_at?,
                                release.into_model(),
                            ))
                        })
                        .collect(),
                    truncated,
                    ..Default::default()
                })
            }
            EventLog::Pushes => {
                let (raw, truncated) = self
                    .http
                    .paginate_link_while(
                        &self.repo_path("/activity"),
                        &[("per_page", "50".to_string())],
                        max,
                        |page: Vec<GhActivity>| page,
                        |page| page.last().is_some_and(|a| Some(a.timestamp) >= since),
                        |_| true,
                    )
                    .await?;
                Ok(LogPage {
                    newest: raw.iter().map(|activity| activity.timestamp).max(),
                    events: raw.into_iter().filter_map(GhActivity::into_event).collect(),
                    truncated,
                    ..Default::default()
                })
            }
        }
    }

    async fn list_pr_reviews(&self, number: u64) -> Result<Vec<Review>> {
        let path = self.repo_path(&format!("/pulls/{number}/reviews"));
        let query = [("per_page", "100".to_string())];
        let raw: Vec<GhReview> = self.http.paginate_link(&path, &query, None).await?;
        let reviews = raw.into_iter().map(GhReview::into_model);
        // One's own that is not submitted yet.
        Ok(reviews.filter(|review| review.state != "pending").collect())
    }

    async fn list_workflow_jobs(&self, run_id: &str) -> Result<Vec<WorkflowJob>> {
        #[derive(Deserialize)]
        struct GhStep {
            name: String,
            status: Option<String>,
            conclusion: Option<String>,
            number: Option<u64>,
            started_at: Option<DateTime<Utc>>,
            completed_at: Option<DateTime<Utc>>,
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
        let raw: Vec<GhJob> = self
            .http
            .paginate_link_envelope(
                &path,
                &[("per_page", "100".to_string())],
                None,
                |resp: JobsResp| resp.jobs,
            )
            .await?;
        Ok(raw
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
                        started_at: s.started_at,
                        completed_at: s.completed_at,
                    })
                    .collect(),
            })
            .collect())
    }

    async fn get_job_logs(&self, job_id: &str) -> Result<String> {
        let path = self.repo_path(&format!("/actions/jobs/{}/logs", encode_segment(job_id)));
        self.http.get_text_with_accept(&path, None).await
    }

    async fn list_job_annotations(&self, job_id: &str) -> Result<Vec<JobAnnotation>> {
        #[derive(Deserialize)]
        struct GhAnnotation {
            path: Option<String>,
            start_line: Option<u64>,
            end_line: Option<u64>,
            annotation_level: Option<String>,
            title: Option<String>,
            #[serde(default)]
            message: String,
        }
        let path = self.repo_path(&format!(
            "/check-runs/{}/annotations",
            encode_segment(job_id)
        ));
        let raw: Vec<GhAnnotation> = self
            .http
            .paginate_link_max_pages(&path, &[("per_page", "50".to_string())], 2)
            .await?;
        Ok(raw
            .into_iter()
            .map(|a| JobAnnotation {
                path: a.path.filter(|s| !s.is_empty()),
                start_line: a.start_line,
                end_line: a.end_line,
                level: a.annotation_level.filter(|s| !s.is_empty()),
                title: a.title.filter(|s| !s.is_empty()),
                message: a.message,
            })
            .collect())
    }

    async fn dispatch_workflow(&self, req: &DispatchWorkflow) -> Result<DispatchedRun> {
        let path = self.repo_path(&format!(
            "/actions/workflows/{}/dispatches",
            encode_segment(&req.workflow_id)
        ));
        let mut payload = serde_json::json!({ "ref": req.git_ref });
        // Older GitHub Enterprise Server (<= 3.20) rejects `return_run_details` with HTTP 400.
        if self.supports_return_run_details() {
            payload["return_run_details"] = serde_json::json!(true);
        }
        if !req.inputs.is_empty() {
            payload["inputs"] = serde_json::json!(req.inputs);
        }
        let (_status, _headers, body) = self.http.post_json_raw(&path, &payload).await?;
        Ok(crate::providers::parse_dispatched_run(&body, |val| {
            DispatchedRun {
                run_id: val
                    .get("workflow_run_id")
                    .and_then(crate::providers::json_id_string),
                url: crate::providers::json_non_empty_str(val.get("html_url"))
                    .or_else(|| crate::providers::json_non_empty_str(val.get("run_url"))),
            }
        }))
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

    async fn list_workflow_artifacts(&self, run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        #[derive(Deserialize)]
        struct GhArtifact {
            id: u64,
            name: String,
            size_in_bytes: Option<u64>,
            #[serde(default)]
            expired: bool,
            archive_download_url: Option<String>,
            created_at: Option<DateTime<Utc>>,
            expires_at: Option<DateTime<Utc>>,
        }
        #[derive(Deserialize)]
        struct GhArtifactsResp {
            #[serde(default)]
            artifacts: Vec<GhArtifact>,
        }
        let path = self.repo_path(&format!(
            "/actions/runs/{}/artifacts",
            encode_segment(run_id)
        ));
        let raw: Vec<GhArtifact> = self
            .http
            .paginate_link_envelope(
                &path,
                &[("per_page", "100".to_string())],
                None,
                |resp: GhArtifactsResp| resp.artifacts,
            )
            .await?;
        Ok(raw
            .into_iter()
            .map(|a| WorkflowArtifact {
                id: a.id.to_string(),
                name: a.name,
                size_in_bytes: a.size_in_bytes,
                expired: a.expired,
                download_url: a.archive_download_url,
                created_at: a.created_at,
                expires_at: a.expires_at,
            })
            .collect())
    }

    async fn download_workflow_artifact(&self, artifact_id: &str) -> Result<Vec<u8>> {
        let path = self.repo_path(&format!(
            "/actions/artifacts/{}/zip",
            encode_segment(artifact_id)
        ));
        self.http.get_bytes(&path, &[]).await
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
            let reactions = self.list_issue_reactions(number).await?;
            self.own_reaction(reactions, trimmed, &format!("#{number}"))
                .await?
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

    async fn update_issue_comment(
        &self,
        _number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }
        let path = self.repo_path(&format!("/issues/comments/{}", encode_segment(comment_id)));
        let raw: GhComment = self.http.patch_json(&path, &Body { body }).await?;
        Ok(raw.into_model())
    }

    async fn delete_issue_comment(&self, _number: u64, comment_id: &str) -> Result<()> {
        let path = self.repo_path(&format!("/issues/comments/{}", encode_segment(comment_id)));
        self.http.delete(&path).await
    }

    async fn update_pr_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let body = &serde_json::json!({ "body": body });
        let raw: GhComment = self
            .on_comment(number, comment_id, true, |path| async move {
                self.http.patch_json(&path, body).await
            })
            .await?;
        Ok(raw.into_model())
    }

    async fn delete_pr_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        self.on_comment(number, comment_id, true, |path| async move {
            self.http.delete(&path).await
        })
        .await
    }

    async fn list_comment_reactions(
        &self,
        number: u64,
        comment_id: &str,
        is_pr: bool,
    ) -> Result<Vec<Reaction>> {
        #[derive(Deserialize)]
        struct GhReaction {
            id: u64,
            content: String,
            user: Option<GhUser>,
            created_at: Option<DateTime<Utc>>,
        }
        let query = &[("per_page", "100".to_string())];
        let raw: Vec<GhReaction> = self
            .on_comment(number, comment_id, is_pr, |comment| async move {
                let path = format!("{comment}/reactions");
                self.http.paginate_link(&path, query, None).await
            })
            .await?;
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

    async fn add_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        content: &str,
        is_pr: bool,
    ) -> Result<Reaction> {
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
        let body = &Body {
            content: normalize_reaction_content(content),
        };
        let raw: GhReaction = self
            .on_comment(number, comment_id, is_pr, |comment| async move {
                let path = format!("{comment}/reactions");
                self.http.post_json(&path, body).await
            })
            .await?;
        Ok(Reaction {
            id: Some(raw.id.to_string()),
            content: normalize_reaction_content(&raw.content),
            user: raw.user.map(GhUser::into_model),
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
        let trimmed = reaction.trim();
        let reaction_id = if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
            trimmed.to_string()
        } else {
            let reactions = self
                .list_comment_reactions(number, comment_id, is_pr)
                .await?;
            self.own_reaction(reactions, trimmed, &format!("comment {comment_id}"))
                .await?
        };
        let reaction_id = &encode_segment(&reaction_id);
        self.on_comment(number, comment_id, is_pr, |comment| async move {
            let path = format!("{comment}/reactions/{reaction_id}");
            self.http.delete(&path).await
        })
        .await
    }

    async fn list_pr_review_threads(&self, number: u64) -> Result<Vec<ReviewThread>> {
        let query = r#"query($owner: String!, $name: String!, $number: Int!, $after: String) {
            repository(owner: $owner, name: $name) {
                pullRequest(number: $number) {
                    reviewThreads(first: 100, after: $after) {
                        pageInfo { hasNextPage endCursor }
                        nodes {
                            id
                            isResolved
                            isOutdated
                            path
                            line
                            originalLine
                            comments(first: 100) {
                                nodes {
                                    databaseId
                                    id
                                    body
                                    createdAt
                                    updatedAt
                                    url
                                    author { login avatarUrl url }
                                }
                            }
                        }
                    }
                }
            }
        }"#;
        let mut threads = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors = std::collections::HashSet::new();
        loop {
            let payload = serde_json::json!({
                "query": query,
                "variables": {
                    "owner": self.repo_ref.owner,
                    "name": self.repo_ref.name,
                    "number": number,
                    "after": cursor,
                }
            });
            let resp = self.graphql("reviewThreads", &payload).await?;
            if resp
                .pointer("/data/repository/pullRequest")
                .is_some_and(serde_json::Value::is_null)
            {
                return Err(Error::NotFound(format!("pull request #{number}")));
            }
            let rt = resp.pointer("/data/repository/pullRequest/reviewThreads");
            let nodes = rt
                .and_then(|v| v.get("nodes"))
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for node in nodes {
                let id = node
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let path = node.get("path").and_then(|v| v.as_str()).map(String::from);
                let line = node
                    .get("line")
                    .and_then(|v| v.as_u64())
                    .or_else(|| node.get("originalLine").and_then(|v| v.as_u64()));
                let is_resolved = node
                    .get("isResolved")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let is_outdated = node
                    .get("isOutdated")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let comments = node
                    .pointer("/comments/nodes")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|c| {
                                let cid = c
                                    .get("databaseId")
                                    .and_then(|v| v.as_u64())
                                    .map(|n| n.to_string())
                                    .or_else(|| {
                                        c.get("id").and_then(|v| v.as_str()).map(String::from)
                                    })
                                    .unwrap_or_default();
                                let author_login = c
                                    .pointer("/author/login")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("ghost")
                                    .to_string();
                                let created_at = c
                                    .get("createdAt")
                                    .and_then(|v| v.as_str())
                                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                                    .map(|dt| dt.with_timezone(&Utc))
                                    .unwrap_or_else(Utc::now);
                                let updated_at = c
                                    .get("updatedAt")
                                    .and_then(|v| v.as_str())
                                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                                    .map(|dt| dt.with_timezone(&Utc));
                                Comment {
                                    id: cid,
                                    body: c
                                        .get("body")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or_default()
                                        .to_string(),
                                    author: User {
                                        username: author_login,
                                        name: None,
                                        email: None,
                                        avatar_url: c
                                            .pointer("/author/avatarUrl")
                                            .and_then(|v| v.as_str())
                                            .map(String::from),
                                        bio: None,
                                        location: None,
                                        company: None,
                                        blog: None,
                                        url: c
                                            .pointer("/author/url")
                                            .and_then(|v| v.as_str())
                                            .map(String::from),
                                        is_admin: None,
                                        followers: None,
                                        following: None,
                                        public_repos: None,
                                        created_at: None,
                                    },
                                    created_at,
                                    updated_at,
                                    reply_to: None,
                                    url: c.get("url").and_then(|v| v.as_str()).map(String::from),
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                threads.push(ReviewThread {
                    id,
                    path,
                    line,
                    is_resolved,
                    is_outdated,
                    comments,
                });
            }
            let has_next = rt
                .and_then(|v| v.pointer("/pageInfo/hasNextPage"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let next_cursor = rt
                .and_then(|v| v.pointer("/pageInfo/endCursor"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            match (has_next, next_cursor) {
                (true, Some(c)) if seen_cursors.insert(c.clone()) => cursor = Some(c),
                _ => break,
            }
        }
        Ok(threads)
    }

    async fn reply_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let trimmed = thread_id.trim();
        if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
            #[derive(Serialize)]
            struct Body<'a> {
                body: &'a str,
            }
            let path = self.repo_path(&format!(
                "/pulls/{number}/comments/{}/replies",
                encode_segment(trimmed)
            ));
            let raw: GhComment = self.http.post_json(&path, &Body { body }).await?;
            return Ok(raw.into_model());
        }
        let mutation = r#"mutation($threadId: ID!, $body: String!) {
            addPullRequestReviewThreadReply(input: { pullRequestReviewThreadId: $threadId, body: $body }) {
                comment {
                    databaseId
                    id
                    body
                    createdAt
                    updatedAt
                    url
                    author { login avatarUrl url }
                }
            }
        }"#;
        let payload = serde_json::json!({
            "query": mutation,
            "variables": { "threadId": trimmed, "body": body }
        });
        let resp = self
            .graphql("addPullRequestReviewThreadReply", &payload)
            .await?;
        let c = resp
            .pointer("/data/addPullRequestReviewThreadReply/comment")
            .ok_or_else(|| Error::Decode {
                context: "github graphql reply".to_string(),
                message: "missing comment in GraphQL response".to_string(),
            })?;
        let cid = c
            .get("databaseId")
            .and_then(|v| v.as_u64())
            .map(|n| n.to_string())
            .or_else(|| c.get("id").and_then(|v| v.as_str()).map(String::from))
            .unwrap_or_default();
        let created_at = c
            .get("createdAt")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now);
        let updated_at = c
            .get("updatedAt")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));
        Ok(Comment {
            id: cid,
            body: c
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or(body)
                .to_string(),
            author: User {
                username: c
                    .pointer("/author/login")
                    .and_then(|v| v.as_str())
                    .unwrap_or("ghost")
                    .to_string(),
                name: None,
                email: None,
                avatar_url: c
                    .pointer("/author/avatarUrl")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                bio: None,
                location: None,
                company: None,
                blog: None,
                url: c
                    .pointer("/author/url")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                is_admin: None,
                followers: None,
                following: None,
                public_repos: None,
                created_at: None,
            },
            created_at,
            updated_at,
            reply_to: Some(trimmed.to_string()),
            url: c.get("url").and_then(|v| v.as_str()).map(String::from),
        })
    }

    async fn resolve_pr_review_thread(
        &self,
        _number: u64,
        thread_id: &str,
        resolved: bool,
    ) -> Result<()> {
        let mutation = if resolved {
            r#"mutation($threadId: ID!) { resolveReviewThread(input: { threadId: $threadId }) { thread { isResolved } } }"#
        } else {
            r#"mutation($threadId: ID!) { unresolveReviewThread(input: { threadId: $threadId }) { thread { isResolved } } }"#
        };
        let payload = serde_json::json!({
            "query": mutation,
            "variables": { "threadId": thread_id }
        });
        self.graphql("resolveReviewThread", &payload).await?;
        Ok(())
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
        let head = confirm_branch(
            &req.expected_head_sha,
            &self.read_branch(&req.branch).await?,
        )?;
        let parent: GhGitCommit = self
            .http
            .get_json(&self.repo_path(&format!("/git/commits/{head}")), &[])
            .await?;

        // The API replaces whatever is at a path, a whole directory too, and takes the mode from us.
        let mut trees = HashMap::new();
        let mut entries = Vec::with_capacity(req.changes.len());
        let mut blobs = Vec::new();
        let mut inline = 0;
        for change in &req.changes {
            let path = change.path();
            let existing = self.tree_entry(&mut trees, &parent.tree.sha, path).await?;
            if let Some((kind, _)) = &existing
                && kind != "blob"
            {
                return Err(Error::Validation(format!(
                    "'{path}' is a directory or submodule, not a file"
                )));
            }
            let mut entry = GhNewTreeEntry {
                path: path.to_string(),
                mode: "100644",
                r#type: "blob",
                data: GhNewTreeData::Sha { sha: None },
            };
            match change {
                FileChange::Delete { .. } if existing.is_none() => {
                    return Err(Error::Validation(format!(
                        "cannot delete '{path}': there is no such file"
                    )));
                }
                FileChange::Delete { .. } => {}
                FileChange::Write { content, .. } => {
                    if existing.is_some_and(|(_, mode)| mode.as_deref() == Some("100755")) {
                        entry.mode = "100755";
                    }
                    match std::str::from_utf8(content) {
                        Ok(text) if inline + text.len() <= MAX_INLINE && !text.contains('\0') => {
                            inline += text.len();
                            entry.data = GhNewTreeData::Content {
                                content: text.to_string(),
                            };
                        }
                        _ => blobs.push((entries.len(), BASE64.encode(content))),
                    }
                }
            }
            entries.push(entry);
        }

        let blobs = map_concurrent(blobs, |(index, content)| {
            let http = self.http.clone();
            let path = self.repo_path("/git/blobs");
            async move {
                let body = serde_json::json!({ "content": content, "encoding": "base64" });
                let blob: GhShaRef = http.post_json(&path, &body).await?;
                Ok((index, blob.sha))
            }
        })
        .await?;
        for (index, sha) in blobs {
            entries[index].data = GhNewTreeData::Sha { sha: Some(sha) };
        }

        let tree: GhShaRef = self
            .http
            .post_json(
                &self.repo_path("/git/trees"),
                &serde_json::json!({ "base_tree": parent.tree.sha, "tree": entries }),
            )
            .await?;
        let commit: GhGitCommit = self
            .http
            .post_json(
                &self.repo_path("/git/commits"),
                &serde_json::json!({
                    "message": req.message, "tree": tree.sha, "parents": [&head]
                }),
            )
            .await?;

        // Nothing is visible before this. Without `force` the branch only moves to a descendant of
        // its head, and the parent of the commit is the head it is meant for.
        let ref_path = self.repo_path(&format!(
            "/git/refs/heads/{}",
            encode_file_path(&req.branch)
        ));
        let moved: Result<serde_json::Value> = self
            .http
            .patch_json(
                &ref_path,
                &serde_json::json!({ "sha": commit.sha, "force": false }),
            )
            .await;
        let current = async { self.read_branch(&req.branch).await.map(|b| Some(b.sha)) };
        match moved {
            Ok(_) => {}
            // No answer: the branch says whether it worked.
            Err(err @ (Error::Http(_) | Error::Decode { .. })) => {
                if current.await.ok().flatten().as_deref() != Some(commit.sha.as_str()) {
                    return Err(err);
                }
            }
            refused => {
                explain_refusal(refused, Some(&head), Some(NOT_FAST_FORWARD), current).await?;
            }
        }
        Ok(commit.into_model())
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

    fn open_repository(&self, owner: &str, name: &str) -> Result<crate::repository::Repository> {
        let repo_ref = self.owner_ref.repo_ref_with_owner(owner, name);
        let provider = GitHubRepository::from_http(self.http.clone(), repo_ref);
        Ok(crate::repository::Repository::new(std::sync::Arc::new(
            provider,
        )))
    }

    async fn list_repository_summaries(
        &self,
        opts: &crate::model::ListRepoSummariesOpts,
    ) -> Result<Vec<crate::model::RepoSummary>> {
        let use_viewer = matches!(
            self.http.get_json::<GhUser>("/user", &[]).await,
            Ok(me) if me.login.eq_ignore_ascii_case(&self.owner_ref.name)
        );

        let gql_path = self
            .owner_ref
            .api_base_url
            .strip_suffix("/api/v3")
            .map(|prefix| format!("{prefix}/api/graphql"))
            .unwrap_or_else(|| "/graphql".to_string());

        let prs_limit = opts.max_prs_per_repo.clamp(0, 25);
        let issues_limit = opts.max_issues_per_repo.clamp(0, 25);
        let suites_limit = opts.max_workflows_per_repo.clamp(1, 20);
        let is_fork_filter: Option<bool> = if opts.exclude_forks {
            Some(false)
        } else {
            None
        };

        let repo_selection = format!(
            r#"
            pageInfo {{ hasNextPage endCursor }}
            nodes {{
                name
                nameWithOwner
                owner {{ login }}
                description
                url
                isPrivate
                isArchived
                isFork
                stargazerCount
                forkCount
                createdAt
                updatedAt
                pushedAt
                licenseInfo {{ spdxId }}
                primaryLanguage {{ name }}
                languages(first: 6, orderBy: {{ field: SIZE, direction: DESC }}) {{
                    nodes {{ name }}
                }}
                repositoryTopics(first: 12) {{
                    nodes {{ topic {{ name }} }}
                }}
                latestRelease {{
                    tagName
                    name
                    publishedAt
                    url
                    isPrerelease
                    tagCommit {{ oid }}
                }}
                openIssues: issues(first: {issues_limit}, states: OPEN, orderBy: {{ field: UPDATED_AT, direction: DESC }}) {{
                    totalCount
                    nodes {{
                        number
                        title
                        url
                        updatedAt
                        author {{ login }}
                        labels(first: 5) {{
                            nodes {{ name color description }}
                        }}
                    }}
                }}
                pullRequests(first: {prs_limit}, states: OPEN, orderBy: {{ field: UPDATED_AT, direction: DESC }}) {{
                    totalCount
                    nodes {{
                        number
                        title
                        url
                        isDraft
                        updatedAt
                        author {{ login }}
                        reviewDecision
                        commits(last: 1) {{
                            nodes {{
                                commit {{
                                    statusCheckRollup {{ state }}
                                }}
                            }}
                        }}
                    }}
                }}
                defaultBranchRef {{
                    name
                    target {{
                        ... on Commit {{
                            oid
                            committedDate
                            messageHeadline
                            url
                            author {{ name }}
                            statusCheckRollup {{ state }}
                            history(first: 20) {{
                                nodes {{ oid }}
                            }}
                            checkSuites(last: {suites_limit}) {{
                                nodes {{
                                    status
                                    conclusion
                                    updatedAt
                                    workflowRun {{
                                        databaseId
                                        runNumber
                                        url
                                        workflow {{ id name }}
                                    }}
                                }}
                            }}
                        }}
                    }}
                }}
            }}"#
        );

        let query = if use_viewer {
            format!(
                r#"query($first: Int!, $after: String, $isFork: Boolean) {{
                    viewer {{
                        repositories(first: $first, after: $after, ownerAffiliations: OWNER, isFork: $isFork, orderBy: {{ field: PUSHED_AT, direction: DESC }}) {{
                            {repo_selection}
                        }}
                    }}
                }}"#
            )
        } else {
            format!(
                r#"query($login: String!, $first: Int!, $after: String, $isFork: Boolean) {{
                    repositoryOwner(login: $login) {{
                        repositories(first: $first, after: $after, ownerAffiliations: OWNER, isFork: $isFork, orderBy: {{ field: PUSHED_AT, direction: DESC }}) {{
                            {repo_selection}
                        }}
                    }}
                }}"#
            )
        };

        let mut summaries = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors = std::collections::HashSet::new();
        let page_size = opts.limit.map(|l| l.clamp(1, 20)).unwrap_or(20);

        loop {
            let mut vars = serde_json::json!({
                "first": page_size,
                "after": cursor,
                "isFork": is_fork_filter,
            });
            if !use_viewer {
                vars["login"] = serde_json::Value::String(self.owner_ref.name.clone());
            }
            let payload = serde_json::json!({
                "query": query,
                "variables": vars,
            });

            // Retry transient 502/503/504 responses on idempotent GraphQL reads
            let mut last_err = None;
            let mut resp_opt = None;
            for attempt in 0..3u64 {
                match self
                    .http
                    .post_json_with_headers::<_, serde_json::Value>(&gql_path, &payload)
                    .await
                {
                    Ok(v) => {
                        resp_opt = Some(v);
                        break;
                    }
                    Err(Error::Decode { context, .. })
                        if attempt < 2
                            && ["HTTP 502", "HTTP 503", "HTTP 504"]
                                .iter()
                                .any(|status| context.starts_with(status)) =>
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(400 * (attempt + 1)))
                            .await;
                    }
                    Err(e) => {
                        last_err = Some(e);
                        break;
                    }
                }
            }
            let (resp, headers) = match resp_opt {
                Some(v) => v,
                None => {
                    return Err(last_err.unwrap_or_else(|| Error::Decode {
                        context: "github graphql summaries".to_string(),
                        message: "request failed after retries".to_string(),
                    }));
                }
            };

            let errors = graphql_errors(&resp);
            let root = if use_viewer {
                "viewer"
            } else {
                "repositoryOwner"
            };
            let conn = resp
                .pointer(&format!("/data/{root}/repositories"))
                .filter(|conn| !conn.is_null());
            let Some(conn) = conn else {
                return Err(match errors {
                    Some(errors) => graphql_error("summaries", errors, &headers),
                    None => Error::NotFound(format!("GitHub owner '{}'", self.owner_ref.name)),
                });
            };

            let nodes = conn
                .get("nodes")
                .and_then(|n| n.as_array())
                .cloned()
                .unwrap_or_default();
            // Such as an organization that wants a single sign-on for this token.
            if let Some(errors) = errors
                && nodes.iter().all(serde_json::Value::is_null)
            {
                return Err(graphql_error("summaries", errors, &headers));
            }

            for (index, node) in nodes.into_iter().enumerate() {
                if node.is_null() {
                    tracing::warn!(owner = %self.owner_ref.name, index, ?errors, "unreadable repository left out");
                    continue;
                }
                if let Some(mut summary) =
                    parse_github_gql_repo_summary(&node, &self.owner_ref.web_base_url)
                {
                    if let Some(errors) = errors {
                        attribute_graphql_errors(errors, root, index, &mut summary.warnings);
                    }
                    if !opts.include_archived && summary.info.archived {
                        continue;
                    }
                    summaries.push(summary);
                    if let Some(limit) = opts.limit
                        && summaries.len() >= limit
                    {
                        return Ok(summaries);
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

        Ok(summaries)
    }

    async fn get_user(&self) -> Result<User> {
        let path = format!("/users/{}", encode_segment(&self.owner_ref.name));
        let raw: GhUser = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        let query = vec![("per_page", "100".to_string())];
        // Prefer `/orgs/{name}/repos` for organizations (includes private repos when authorized)
        // and `/user/repos?affiliation=owner` when authenticated as this user, falling back to
        // `/users/{name}/repos`.
        let org_path = format!("/orgs/{}/repos", encode_segment(&self.owner_ref.name));
        match self
            .http
            .paginate_link::<GhRepo>(&org_path, &query, opts.limit)
            .await
        {
            Ok(raw) => return Ok(raw.into_iter().map(GhRepo::into_model).collect()),
            Err(Error::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
        if let Ok(me) = self.http.get_json::<GhUser>("/user", &[]).await
            && me.login.eq_ignore_ascii_case(&self.owner_ref.name)
        {
            let auth_query = vec![
                ("per_page", "100".to_string()),
                ("affiliation", "owner".to_string()),
            ];
            if let Ok(raw) = self
                .http
                .paginate_link::<GhRepo>("/user/repos", &auth_query, opts.limit)
                .await
            {
                return Ok(raw.into_iter().map(GhRepo::into_model).collect());
            }
        }
        let path = format!("/users/{}/repos", encode_segment(&self.owner_ref.name));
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
            let me: GhUser = self.http.get_json("/user", &[]).await?;
            if !me.login.eq_ignore_ascii_case(&self.owner_ref.name) {
                return Err(Error::Validation(format!(
                    "cannot create repository under user '{}': authenticated as '{}'",
                    self.owner_ref.name, me.login
                )));
            }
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

#[cfg(test)]
mod tests;
mod types;

fn gh_tree_entry_to_model(full_path: String, e: GhGitTreeEntry) -> FileEntry {
    let name = full_path
        .rsplit('/')
        .next()
        .unwrap_or(full_path.as_str())
        .to_string();
    let kind = match (e.kind.as_str(), e.mode.as_deref()) {
        ("tree", _) => FileKind::Dir,
        ("commit", _) => FileKind::Submodule,
        (_, Some("120000")) => FileKind::Symlink,
        _ => FileKind::File,
    };
    FileEntry {
        path: full_path,
        name,
        kind,
        sha: Some(e.sha),
        size: e.size,
        download_url: None,
    }
}

fn parse_rfc3339_opt(v: Option<&serde_json::Value>) -> Option<chrono::DateTime<chrono::Utc>> {
    v.and_then(|x| x.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&chrono::Utc))
}

fn parse_github_gql_repo_summary(
    node: &serde_json::Value,
    web_base_url: &str,
) -> Option<crate::model::RepoSummary> {
    use crate::model::{
        CommitBrief, CommitStatusState, IssueBrief, Label, PullRequestBrief, ReleaseBrief,
        RepoInfo, RepoSummary, WorkflowRun,
    };

    let name = node.get("name")?.as_str()?.to_string();
    let full_name = node.get("nameWithOwner")?.as_str()?.to_string();
    let owner = node
        .pointer("/owner/login")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| full_name.split('/').next().unwrap_or_default().to_string());
    let html_url = node
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{web_base_url}/{full_name}"));
    let default_branch = node
        .pointer("/defaultBranchRef/name")
        .and_then(|v| v.as_str())
        .unwrap_or("main")
        .to_string();
    let primary_language = node
        .pointer("/primaryLanguage/name")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let languages: Vec<String> = node
        .pointer("/languages/nodes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|l| l.get("name").and_then(|n| n.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let topics: Vec<String> = node
        .pointer("/repositoryTopics/nodes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    t.pointer("/topic/name")
                        .and_then(|n| n.as_str())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let open_issue_count = node
        .pointer("/openIssues/totalCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let info = RepoInfo {
        owner: owner.clone(),
        name: name.clone(),
        full_name: full_name.clone(),
        description: node
            .get("description")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        default_branch: default_branch.clone(),
        private: node
            .get("isPrivate")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        archived: node
            .get("isArchived")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        fork: node
            .get("isFork")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        stars: node
            .get("stargazerCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0),
        forks: node.get("forkCount").and_then(|v| v.as_u64()).unwrap_or(0),
        open_issues_count: open_issue_count,
        language: primary_language,
        topics,
        license: node
            .pointer("/licenseInfo/spdxId")
            .and_then(|v| v.as_str())
            .filter(|s| *s != "NOASSERTION")
            .map(str::to_string),
        html_url: html_url.clone(),
        clone_url: Some(format!("{html_url}.git")),
        edit_base_uri: format!("{html_url}/blob/{default_branch}"),
        created_at: parse_rfc3339_opt(node.get("createdAt")),
        updated_at: parse_rfc3339_opt(node.get("updatedAt")),
        pushed_at: parse_rfc3339_opt(node.get("pushedAt")),
    };

    let target = node.pointer("/defaultBranchRef/target");
    let head_commit = target.and_then(|t| {
        let sha = t.get("oid")?.as_str()?.to_string();
        Some(CommitBrief {
            sha,
            headline: t
                .get("messageHeadline")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            author: t
                .pointer("/author/name")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            committed_at: parse_rfc3339_opt(t.get("committedDate")),
            url: t.get("url").and_then(|v| v.as_str()).map(str::to_string),
        })
    });

    let latest_release = node
        .get("latestRelease")
        .filter(|v| !v.is_null())
        .and_then(|rel| {
            let tag_name = rel.get("tagName")?.as_str()?.to_string();
            Some(ReleaseBrief {
                tag_name,
                name: rel.get("name").and_then(|v| v.as_str()).map(str::to_string),
                prerelease: rel
                    .get("isPrerelease")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                commit_sha: rel
                    .pointer("/tagCommit/oid")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                published_at: parse_rfc3339_opt(rel.get("publishedAt")),
                url: rel.get("url").and_then(|v| v.as_str()).map(str::to_string),
            })
        });

    let mut unreleased_commits = None;
    let mut unreleased_capped = false;
    if let (Some(rel_sha), Some(head)) = (
        latest_release
            .as_ref()
            .and_then(|r| r.commit_sha.as_deref()),
        head_commit.as_ref(),
    ) {
        if rel_sha == head.sha {
            unreleased_commits = Some(0);
        } else if let Some(hist) = target
            .and_then(|t| t.pointer("/history/nodes"))
            .and_then(|v| v.as_array())
        {
            let oids: Vec<&str> = hist
                .iter()
                .filter_map(|h| h.get("oid").and_then(|o| o.as_str()))
                .collect();
            if let Some(pos) = oids.iter().position(|o| *o == rel_sha) {
                unreleased_commits = Some(pos as u64);
            } else if !oids.is_empty() {
                unreleased_commits = Some(oids.len() as u64);
                unreleased_capped = true;
            }
        }
    }

    let mut wf_by_name = std::collections::BTreeMap::<String, WorkflowRun>::new();
    if let Some(suites) = target
        .and_then(|t| t.pointer("/checkSuites/nodes"))
        .and_then(|v| v.as_array())
    {
        for cs in suites {
            let Some(wf_run) = cs.get("workflowRun").filter(|v| !v.is_null()) else {
                continue;
            };
            let Some(wf_name) = wf_run
                .pointer("/workflow/name")
                .and_then(|v| v.as_str())
                .map(str::to_string)
            else {
                continue;
            };
            let updated_at = parse_rfc3339_opt(cs.get("updatedAt"));
            let run = WorkflowRun {
                id: wf_run
                    .get("databaseId")
                    .and_then(|v| v.as_u64())
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
                workflow_id: wf_run
                    .pointer("/workflow/id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                name: wf_name.clone(),
                status: cs
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_ascii_lowercase(),
                conclusion: cs
                    .get("conclusion")
                    .and_then(|v| v.as_str())
                    .map(str::to_ascii_lowercase),
                branch: Some(default_branch.clone()),
                commit_sha: head_commit.as_ref().map(|c| c.sha.clone()),
                run_number: wf_run.get("runNumber").and_then(|v| v.as_u64()),
                url: wf_run
                    .get("url")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                logs_url: None,
                created_at: None,
                updated_at,
                started_at: None,
                completed_at: None,
            };
            let replace = match wf_by_name.get(&wf_name) {
                None => true,
                Some(existing) => run.updated_at > existing.updated_at,
            };
            if replace {
                wf_by_name.insert(wf_name, run);
            }
        }
    }
    let workflows: Vec<WorkflowRun> = wf_by_name.into_values().collect();

    let rollup_state = target
        .and_then(|t| t.pointer("/statusCheckRollup/state"))
        .and_then(|v| v.as_str())
        .map(CommitStatusState::parse_loose)
        .unwrap_or(CommitStatusState::Unknown);
    let ci_state = crate::owner::aggregate_workflow_ci_state(&workflows, rollup_state);

    let open_pr_count = node
        .pointer("/pullRequests/totalCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let open_prs: Vec<PullRequestBrief> = node
        .pointer("/pullRequests/nodes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|pr| {
                    let number = pr.get("number")?.as_u64()?;
                    let title = pr.get("title")?.as_str()?.to_string();
                    let pr_ci = pr
                        .pointer("/commits/nodes/0/commit/statusCheckRollup/state")
                        .and_then(|v| v.as_str())
                        .map(CommitStatusState::parse_loose)
                        .unwrap_or(CommitStatusState::Unknown);
                    Some(PullRequestBrief {
                        number,
                        title,
                        draft: pr.get("isDraft").and_then(|v| v.as_bool()).unwrap_or(false),
                        author: pr
                            .pointer("/author/login")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        review_decision: pr
                            .get("reviewDecision")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        ci_state: pr_ci,
                        updated_at: parse_rfc3339_opt(pr.get("updatedAt")),
                        visibility: None,
                        url: pr.get("url").and_then(|v| v.as_str()).map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let open_issues: Vec<IssueBrief> = node
        .pointer("/openIssues/nodes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|iss| {
                    let number = iss.get("number")?.as_u64()?;
                    let title = iss.get("title")?.as_str()?.to_string();
                    let labels = iss
                        .pointer("/labels/nodes")
                        .and_then(|v| v.as_array())
                        .map(|ls| {
                            ls.iter()
                                .filter_map(|l| {
                                    Some(Label {
                                        name: l.get("name")?.as_str()?.to_string(),
                                        color: l
                                            .get("color")
                                            .and_then(|c| c.as_str())
                                            .unwrap_or_default()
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
                            .pointer("/author/login")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        labels,
                        updated_at: parse_rfc3339_opt(iss.get("updatedAt")),
                        visibility: None,
                        url: iss.get("url").and_then(|v| v.as_str()).map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Some(RepoSummary {
        forge: ForgeKind::GitHub,
        info,
        languages,
        head_commit,
        ci_state,
        workflows,
        latest_release,
        unreleased_commits,
        unreleased_capped,
        open_pr_count,
        open_prs,
        open_issue_count,
        open_issues,
        unchanged: false,
        warnings: Vec::new(),
    })
}
