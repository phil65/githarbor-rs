//! Bitbucket Cloud (`bitbucket.org`) REST 2.0 provider.
//!
//! Bitbucket Data Center / Server has a different API and is refused in `url.rs`.
//!
//! Not mapped, because Bitbucket has no equivalent: issues, labels and milestones (the issue
//! tracker API was removed in August 2026, CHANGE-3071), reactions, releases, pipeline reruns and
//! pipeline artifacts. Two Bitbucket features have no place in the shared model and stay reachable
//! through `request_json`: repository downloads (`/downloads`, not tied to a tag) and pull request
//! tasks (`/pullrequests/{id}/tasks`, separate from comment resolution).

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, LOCATION};
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::head::{confirm_if_expected, explain_refusal};
use crate::http::{AuthScheme, HttpClient, encode_file_path, encode_segment, resolve_token};
use crate::model::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitStats,
    CommitStatus, CompareResult, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DiffFile, DispatchWorkflow,
    DispatchedRun, FileContent, FileEntry, ForgeKind, GetLatestReleaseOpts, Issue, IssueState,
    IssueStateFilter, Label, LanguageStats, ListCommitsOpts, ListContributorsOpts, ListIssuesOpts,
    ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod,
    MergePullRequest, Milestone, PullRequest, PullRequestState, PullRequestStateFilter, RateLimit,
    Reaction, Release, RepoInfo, ReviewEvent, ReviewLineComment, ReviewThread, SearchCodeOpts,
    SearchCommitsOpts, SearchIssuesOpts, SubmitReview, Tag, UpdateIssue, UpdatePullRequest,
    UploadReleaseAsset, User, Workflow, WorkflowArtifact, WorkflowJob, WorkflowRun,
};
use crate::repository::Repository;
use crate::review::Written;
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};
use types::*;

mod types;

#[cfg(test)]
mod tests;

/// Maximum `pagelen` of most collections.
const PAGE: usize = 100;
/// Maximum `pagelen` of the pull request list: larger values return an empty page, not an error.
const PR_PAGE: usize = 50;
/// Maximum `pagelen` of `diffstat`.
const DIFFSTAT_PAGE: usize = 500;
/// Directory levels requested at once by a recursive tree listing.
const TREE_DEPTH: usize = 10;

const NO_ISSUES: &str = "issues (Bitbucket removed its issue tracker in August 2026)";

fn not_supported(feature: &'static str) -> Error {
    Error::NotSupported {
        feature,
        forge: ForgeKind::Bitbucket,
    }
}

/// Bounded polling of merges that Bitbucket continues in the background.
#[derive(Debug, Clone, Copy)]
struct PollConfig {
    interval: Duration,
    timeout: Duration,
}

impl Default for PollConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(1),
            timeout: Duration::from_secs(60),
        }
    }
}

/// Pick the auth scheme for a token.
///
/// Access tokens and API tokens are Bearer tokens. An API token can also be sent with its
/// Atlassian account email as Basic auth: written as `email:token` (tokens contain no `:`).
fn auth_for(token: Option<SecretString>) -> (AuthScheme, Option<SecretString>) {
    match token {
        Some(t) if t.expose_secret().contains(':') => (AuthScheme::Basic, Some(t)),
        other => (AuthScheme::Bearer, other),
    }
}

fn make_http(
    host: &str,
    api_base_url: &str,
    is_default_host: bool,
    opts: &ClientOptions,
) -> Result<HttpClient> {
    let token = resolve_token(ForgeKind::Bitbucket, host, is_default_host, opts);
    let (scheme, token) = auth_for(token);
    HttpClient::new(api_base_url, scheme, token, HeaderMap::new(), opts)
}

/// Walk a collection along its body `next` links until the end or until `visit` breaks.
///
/// The links are opaque (some carry hashes instead of page numbers) and must stay same-origin.
async fn for_each_page<T, F>(
    http: &HttpClient,
    path: &str,
    query: &[(&str, String)],
    mut visit: F,
) -> Result<()>
where
    T: DeserializeOwned,
    F: FnMut(Vec<T>) -> ControlFlow<()>,
{
    let mut page: BbPage<T> = http.get_json(path, query).await?;
    let mut seen = HashSet::new();
    loop {
        if visit(page.values).is_break() {
            return Ok(());
        }
        let Some(next) = page.next.filter(|n| !n.is_empty()) else {
            return Ok(());
        };
        let next = http.resolve_next_link(&next)?;
        if !seen.insert(next.clone()) {
            return Err(Error::Validation(format!(
                "server returned a repeated pagination link: '{next}'"
            )));
        }
        page = http.get_json(&next, &[]).await?;
    }
}

/// Collect a collection, keeping items accepted by `keep`, up to `limit` items.
async fn paginate<T, F>(
    http: &HttpClient,
    path: &str,
    query: &[(&str, String)],
    limit: Option<usize>,
    mut keep: F,
) -> Result<Vec<T>>
where
    T: DeserializeOwned,
    F: FnMut(&T) -> bool,
{
    let max = limit.unwrap_or(usize::MAX);
    let mut out = Vec::new();
    if max == 0 {
        return Ok(out);
    }
    for_each_page(http, path, query, |items: Vec<T>| {
        for item in items {
            if keep(&item) {
                out.push(item);
                if out.len() >= max {
                    return ControlFlow::Break(());
                }
            }
        }
        ControlFlow::Continue(())
    })
    .await?;
    Ok(out)
}

/// `pagelen` for a list without client-side filtering: no larger than needed.
fn pagelen(limit: Option<usize>, max: usize) -> (&'static str, String) {
    ("pagelen", limit.unwrap_or(max).clamp(1, max).to_string())
}

/// Escape a string literal for a `q` filter expression (backslash first, then quotes).
fn filter_literal(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Bitbucket answers `555` when generating a diff or a deep tree listing takes too long.
fn is_server_timeout(err: &Error) -> bool {
    matches!(err, Error::Decode { context, .. } if context.starts_with("HTTP 555"))
}

fn parse_comment_id(id: &str) -> Result<u64> {
    id.trim()
        .parse()
        .map_err(|_| Error::Validation(format!("invalid Bitbucket comment id: '{id}'")))
}

/// Short name of a ref for query parameters, `HEAD` when none is given.
fn include_ref(git_ref: Option<&str>) -> String {
    let name = git_ref.map(str::trim).filter(|r| !r.is_empty());
    let name = name.unwrap_or("HEAD");
    name.strip_prefix("refs/heads/")
        .or_else(|| name.strip_prefix("refs/tags/"))
        .unwrap_or(name)
        .to_string()
}

fn braced(uuid: &str) -> String {
    encode_segment(&format!("{{{}}}", strip_braces(uuid)))
}

/// Split a raw git diff into per-file patches (from the first `@@`), keyed by the paths written in
/// the `---` / `+++` lines. Files without hunks (binary, mode or rename only) have no entry.
fn split_patches(diff: &str) -> HashMap<String, String> {
    fn header_path(line: &str) -> Option<String> {
        let path = line.trim_end_matches(['\r', '\n']).trim_end_matches('\t');
        let path = path.trim_matches('"');
        path.strip_prefix("a/")
            .or_else(|| path.strip_prefix("b/"))
            .map(str::to_string)
    }
    let mut out = HashMap::new();
    let mut old_path = None;
    let mut new_path = None;
    let mut patch = String::new();
    let mut flush = |old: &mut Option<String>, new: &mut Option<String>, patch: &mut String| {
        let path = new.take().or(old.take());
        *old = None;
        if let Some(path) = path
            && !patch.is_empty()
        {
            out.insert(path, std::mem::take(patch));
        }
        patch.clear();
    };
    for line in diff.split_inclusive('\n') {
        // Hunk lines start with ' ', '+', '-', '\\' or '@', so this only matches file headers.
        if line.starts_with("diff --git ") {
            flush(&mut old_path, &mut new_path, &mut patch);
        } else if !patch.is_empty() || line.starts_with("@@ ") {
            patch.push_str(line);
        } else if let Some(rest) = line.strip_prefix("--- ") {
            old_path = header_path(rest);
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            new_path = header_path(rest);
        }
    }
    flush(&mut old_path, &mut new_path, &mut patch);
    out
}

/// Build the `multipart/form-data` body of a `POST /src` commit with one file.
///
/// The form field name is the absolute path in the repository; the leading slash keeps it apart
/// from meta data fields such as `message`.
fn commit_form(
    path: &str,
    branch: &str,
    message: &str,
    attribute: Option<&str>,
    content: &[u8],
) -> Result<(String, Vec<u8>)> {
    let path = path.trim_matches('/');
    if path.is_empty() || path.contains(['\r', '\n']) {
        return Err(Error::Validation(format!("invalid file path: '{path}'")));
    }
    let parts = [content, message.as_bytes(), branch.as_bytes()];
    let boundary = (0u64..)
        .map(|n| format!("----githarborBoundary{n:016x}"))
        .find(|b| {
            !parts
                .iter()
                .any(|p| p.windows(b.len()).any(|w| w == b.as_bytes()))
        })
        .unwrap_or_default();
    let mut body = Vec::with_capacity(content.len() + message.len() + 512);
    for (name, value) in [("message", message), ("branch", branch)] {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    // Form encoding of quotes in names (WHATWG HTML).
    let field = path.replace('"', "%22");
    let file_name = field.rsplit('/').next().unwrap_or(&field);
    let attribute = attribute
        .map(|a| format!("; x-attributes=\"{a}\""))
        .unwrap_or_default();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"/{field}\"; \
             filename=\"{file_name}\"{attribute}\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok((format!("multipart/form-data; boundary={boundary}"), body))
}

/// Pipeline definition addressed by a workflow id: `(selector type, pattern)`.
///
/// `None` means "whatever `bitbucket-pipelines.yml` defines for the ref". Ids are the ones reported
/// on runs (`default`, `custom:deploy`, `branches:main`); a bare name is a custom pipeline.
fn parse_selector(workflow_id: &str) -> Option<(&str, Option<&str>)> {
    let id = workflow_id.trim();
    if id.is_empty() || id == "bitbucket-pipelines.yml" {
        return None;
    }
    if id == "default" {
        return Some(("default", None));
    }
    match id.split_once(':') {
        Some((kind @ ("custom" | "branches" | "tags" | "pull-requests"), pattern)) => {
            Some((kind, Some(pattern)))
        }
        _ => Some(("custom", Some(id))),
    }
}

/// Server-side `status` values for a run filter, or `None` when it has to be applied client-side.
fn status_filters(status: &str) -> Option<Vec<&'static str>> {
    Some(match status {
        "success" => vec!["PASSED"],
        // Both end as conclusion `failure`.
        "failure" => vec!["FAILED", "ERROR"],
        "cancelled" => vec!["STOPPED"],
        "in_progress" => vec!["BUILDING"],
        "queued" => vec!["PENDING", "PARSING"],
        "waiting" => vec!["PAUSED", "HALTED"],
        _ => return None,
    })
}

/// Run filter spelled in the words of any forge, normalized to the status / conclusion of a run.
fn normalize_status(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "passed" | "successful" => "success",
        "failed" | "error" => "failure",
        "canceled" | "stopped" => "cancelled",
        "running" | "building" => "in_progress",
        "pending" | "parsing" => "queued",
        "paused" | "halted" => "waiting",
        "expired" => "timed_out",
        other => other,
    }
    .to_string()
}

/// Bitbucket Cloud repository provider.
pub struct BitbucketRepository {
    http: HttpClient,
    repo_ref: RepoRef,
    poll: PollConfig,
}

impl BitbucketRepository {
    pub fn new(repo_ref: RepoRef, opts: &ClientOptions) -> Result<Self> {
        let http = make_http(
            &repo_ref.host,
            &repo_ref.api_base_url,
            repo_ref.is_default_host,
            opts,
        )?;
        Ok(Self::with_http(http, repo_ref))
    }

    fn with_http(http: HttpClient, repo_ref: RepoRef) -> Self {
        Self {
            http,
            repo_ref,
            poll: PollConfig::default(),
        }
    }

    #[cfg(test)]
    fn with_poll_config(mut self, poll: PollConfig) -> Self {
        self.poll = poll;
        self
    }

    fn repo_path(&self, suffix: &str) -> String {
        format!(
            "/repositories/{}/{}{suffix}",
            encode_segment(&self.repo_ref.owner),
            encode_segment(&self.repo_ref.name)
        )
    }

    fn pr_path(&self, number: u64, suffix: &str) -> String {
        self.repo_path(&format!("/pullrequests/{number}{suffix}"))
    }

    fn repo_url(&self) -> String {
        format!(
            "{}/{}/{}",
            self.repo_ref.web_base_url.trim_end_matches('/'),
            self.repo_ref.owner,
            self.repo_ref.name
        )
    }

    async fn raw_repo(&self) -> Result<BbRepo> {
        self.http.get_json(&self.repo_path(""), &[]).await
    }

    async fn raw_ref(&self, kind: &str, name: &str) -> Result<BbRef> {
        let path = self.repo_path(&format!("/refs/{kind}/{}", encode_segment(name)));
        self.http.get_json(&path, &[]).await
    }

    /// Commit hash a branch or tag points to. A tag can also name an object that is not a commit.
    async fn ref_commit(&self, kind: &str, name: &str) -> Result<String> {
        let sha = self.raw_ref(kind, name).await?.sha();
        if sha.is_empty() {
            return Err(Error::Validation(format!(
                "'{name}' does not point to a commit"
            )));
        }
        Ok(sha)
    }

    /// Resolve a branch, tag, or (abbreviated) commit hash to the full commit hash.
    async fn resolve_commit(&self, git_ref: &str) -> Result<String> {
        let git_ref = git_ref.trim();
        if is_full_sha(git_ref) {
            return Ok(git_ref.to_ascii_lowercase());
        }
        if let Some(branch) = git_ref.strip_prefix("refs/heads/") {
            return self.ref_commit("branches", branch).await;
        }
        if let Some(tag) = git_ref.strip_prefix("refs/tags/") {
            return self.ref_commit("tags", tag).await;
        }
        // `/commit/{x}` takes any revision, but a ref name with a slash does not route there, not
        // even percent-encoded.
        if !git_ref.contains('/') {
            let path = self.repo_path(&format!("/commit/{}", encode_segment(git_ref)));
            let raw: BbCommitRef = self.http.get_json(&path, &[]).await?;
            return raw
                .hash
                .filter(|h| !h.is_empty())
                .ok_or_else(|| Error::NotFound(format!("commit '{git_ref}'")));
        }
        match self.ref_commit("branches", git_ref).await {
            Err(Error::NotFound(_)) => self.ref_commit("tags", git_ref).await,
            found => found,
        }
    }

    /// Revision usable as a path segment (`/src/{rev}/...`, `/commit/{rev}`).
    async fn path_rev(&self, git_ref: Option<&str>) -> Result<String> {
        match git_ref.map(str::trim).filter(|r| !r.is_empty()) {
            None => Ok("HEAD".to_string()),
            Some(r) if r.contains('/') => self.resolve_commit(r).await,
            Some(r) => Ok(encode_segment(r)),
        }
    }

    /// Meta data of a file or directory.
    async fn raw_entry(&self, rev: &str, path: &str) -> Result<BbTreeEntry> {
        let encoded = encode_file_path(path);
        if encoded.is_empty() {
            return Err(Error::Validation("file path must not be empty".into()));
        }
        self.http
            .get_json(
                &self.repo_path(&format!("/src/{rev}/{encoded}")),
                &[("format", "meta".to_string())],
            )
            .await
    }

    async fn raw_pull(&self, number: u64) -> Result<BbPullRequest> {
        self.http
            .get_json(
                &self.pr_path(number, ""),
                &[("fields", "+closed_on,+source.commit.*".to_string())],
            )
            .await
    }

    /// A head hash in full. Responses abbreviate it at times.
    async fn full_hash(&self, hash: Option<String>) -> Result<Option<String>> {
        match hash {
            // Also resolves commits of a fork through the destination repository.
            Some(hash) if !is_full_sha(&hash) => self.resolve_commit(&hash).await.map(Some),
            hash => Ok(hash),
        }
    }

    /// Detail model: conflict state, and the full head hash also for responses to writes, which
    /// abbreviate it.
    async fn pull_detail(&self, raw: BbPullRequest) -> PullRequest {
        let open = raw.state() == PullRequestState::Open;
        let number = raw.id;
        let short = raw.head_hash();
        let mut pr = raw.into_model();
        let head = async { self.full_hash(short).await.ok().flatten() };
        let conflicts = async {
            if !open {
                return None;
            }
            let page: Result<BbPage<Value>> = self
                .http
                .get_json(&self.pr_path(number, "/conflicts"), &[])
                .await;
            Some(page.ok()?.values.is_empty())
        };
        let (head, mergeable) = tokio::join!(head, conflicts);
        if head.is_some() {
            pr.head_sha = head;
        }
        pr.mergeable = mergeable;
        pr
    }

    /// Changed files with their patches. `stat` and `diff` are the two views of the same change.
    async fn diff_files(&self, stat: &str, diff: &str) -> Result<Vec<DiffFile>> {
        let query = [("pagelen", DIFFSTAT_PAGE.to_string())];
        let stats = paginate(&self.http, stat, &query, None, |_: &BbDiffStat| true);
        let (stats, raw_diff) = tokio::join!(stats, self.http.get_text_with_accept(diff, None));
        // The diff is one document that times out when it is too large; the stats still hold then.
        let raw_diff = match raw_diff {
            Ok(d) => d,
            Err(e) if is_server_timeout(&e) => String::new(),
            Err(e) => return Err(e),
        };
        let mut patches = split_patches(&raw_diff);
        Ok(stats?
            .into_iter()
            .filter_map(|s| s.into_model(|path| patches.remove(path.trim_matches('"'))))
            .collect())
    }

    async fn raw_comments(&self, number: u64) -> Result<Vec<BbComment>> {
        paginate(
            &self.http,
            &self.pr_path(number, "/comments"),
            &[("pagelen", PAGE.to_string())],
            None,
            |_| true,
        )
        .await
    }

    fn comment_path(&self, number: u64, comment_id: &str) -> Result<String> {
        let id = parse_comment_id(comment_id)?;
        Ok(self.pr_path(number, &format!("/comments/{id}")))
    }

    async fn post_comment(&self, number: u64, body: &Value) -> Result<Comment> {
        let raw: BbComment = self
            .http
            .post_json(&self.pr_path(number, "/comments"), body)
            .await?;
        Ok(raw.into_model())
    }

    /// Refuse comments on files that the pull request does not change: each comment takes its own
    /// request, so a wrong path must be found before the first one.
    async fn check_changed(&self, number: u64, comments: &[ReviewLineComment]) -> Result<()> {
        if comments.is_empty() {
            return Ok(());
        }
        let query = [("pagelen", DIFFSTAT_PAGE.to_string())];
        let path = self.pr_path(number, "/diffstat");
        let stats: Vec<BbDiffStat> = paginate(&self.http, &path, &query, None, |_| true).await?;
        let has = |file: &Option<BbDiffFile>, path: &str| {
            file.as_ref()
                .is_some_and(|f| f.path.as_deref() == Some(path))
        };
        for comment in comments {
            // A removed line can also be named by the old path of the file.
            let found = stats.iter().any(|s| {
                has(&s.new, &comment.path) || (comment.is_old_side() && has(&s.old, &comment.path))
            });
            if !found {
                return Err(Error::Validation(format!(
                    "pull request #{number} does not change '{}'",
                    comment.path
                )));
            }
        }
        Ok(())
    }

    /// Wait for a merge that Bitbucket continues in the background.
    async fn wait_merge(
        &self,
        number: u64,
        headers: &HeaderMap,
        pinned: Option<&str>,
    ) -> Result<()> {
        let location = headers
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Error::Decode {
                context: format!("merge of pull request #{number}"),
                message: "202 response without a Location header".into(),
            })?;
        let task_url = self.http.resolve_next_link(location)?;
        let deadline = tokio::time::Instant::now() + self.poll.timeout;
        loop {
            // A failed merge is an error response with the reason.
            let task: Result<BbMergeTask> = self.http.get_json(&task_url, &[]).await;
            let task = explain_refusal(task, pinned, None, self.get_pr_head_sha(number)).await?;
            if task.task_status.as_deref() == Some("SUCCESS") {
                return Ok(());
            }
            if task.queued_pullrequest.is_some() {
                return Err(Error::Validation(format!(
                    "pull request #{number} is not merged yet: it was added to the merge queue of \
                     its target branch"
                )));
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(Error::Validation(format!(
                    "merge of pull request #{number} did not finish within {}s; it may still \
                     complete on the server",
                    self.poll.timeout.as_secs()
                )));
            }
            tokio::time::sleep(self.poll.interval).await;
        }
    }

    /// Pipeline UUID as a path segment. The API wants UUIDs; build numbers are looked up.
    async fn pipeline_uuid(&self, run_id: &str) -> Result<String> {
        let id = run_id.trim();
        if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
            let raw: BbPipeline = self
                .http
                .get_json(&self.repo_path(&format!("/pipelines/{id}")), &[])
                .await?;
            return Ok(strip_braces(&raw.uuid));
        }
        Ok(strip_braces(id))
    }

    /// Source of a new pull request: `branch`, `workspace:branch`, or `workspace/repo:branch`
    /// (branch names cannot contain `:`).
    fn pull_source(&self, head: &str) -> Value {
        let Some((repo, branch)) = head.split_once(':') else {
            return json!({ "branch": { "name": head } });
        };
        let full_name = if repo.contains('/') {
            repo.to_string()
        } else {
            format!("{repo}/{}", self.repo_ref.name)
        };
        json!({ "branch": { "name": branch }, "repository": { "full_name": full_name } })
    }

    async fn pipeline_target(&self, git_ref: &str) -> Result<Value> {
        let named = |kind: &str, name: &str| json!({ "type": "pipeline_ref_target", "ref_type": kind, "ref_name": name });
        if let Some(branch) = git_ref.strip_prefix("refs/heads/") {
            return Ok(named("branch", branch));
        }
        if let Some(tag) = git_ref.strip_prefix("refs/tags/") {
            return Ok(named("tag", tag));
        }
        if !is_full_sha(git_ref) {
            for (kind, ref_type) in [("branches", "branch"), ("tags", "tag")] {
                match self.raw_ref(kind, git_ref).await {
                    Ok(_) => return Ok(named(ref_type, git_ref)),
                    Err(Error::NotFound(_)) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        let hash = self.resolve_commit(git_ref).await?;
        Ok(json!({
            "type": "pipeline_commit_target",
            "commit": { "type": "commit", "hash": hash },
        }))
    }
}

/// A comment on lines of the diff: `to` counts in the new file, `from` in the old one.
fn line_comment(comment: &ReviewLineComment) -> Value {
    let (line, start) = if comment.is_old_side() {
        ("from", "start_from")
    } else {
        ("to", "start_to")
    };
    let mut inline = json!({ "path": comment.path, line: comment.line });
    if let Some(first) = comment.range_start() {
        inline[start] = json!(first);
    }
    json!({ "content": { "raw": comment.body }, "inline": inline })
}

#[async_trait]
impl ForgeRepository for BitbucketRepository {
    fn forge(&self) -> ForgeKind {
        ForgeKind::Bitbucket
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
            releases: false,
            languages: false,
            diff_to_pr: cfg!(feature = "diff"),
        }
    }

    async fn get_info(&self) -> Result<RepoInfo> {
        let forks_path = self.repo_path("/forks");
        let query = [("fields", "size".to_string())];
        let forks = self.http.get_json::<BbSize>(&forks_path, &query);
        let (repo, forks) = tokio::join!(self.raw_repo(), forks);
        let forks = forks.ok().and_then(|f| f.size).unwrap_or(0);
        Ok(repo?.into_model(self.repo_ref.web_base_url.trim_end_matches('/'), forks))
    }

    async fn get_owner_user(&self) -> Result<User> {
        let workspace = &self.repo_ref.owner;
        let path = format!("/workspaces/{}", encode_segment(workspace));
        match self.http.get_json::<BbWorkspace>(&path, &[]).await {
            Ok(raw) => Ok(raw.into_user(workspace)),
            // Private workspaces can still hold readable repositories.
            Err(e @ (Error::NotFound(_) | Error::Auth(_))) => match self.raw_repo().await?.owner {
                Some(owner) => Ok(owner.into_model()),
                None => Err(e),
            },
            Err(e) => Err(e),
        }
    }

    async fn get_languages(&self) -> Result<LanguageStats> {
        // Only a single, manually set main language exists (`RepoInfo::language`).
        Err(not_supported("languages"))
    }

    async fn get_contributors(&self, _opts: &ListContributorsOpts) -> Result<Vec<User>> {
        Err(not_supported("contributors"))
    }

    /// Bitbucket never reports the remaining quota (`X-RateLimit-Limit` and `-NearLimit` only), so
    /// this is `None`.
    async fn get_rate_limit(&self) -> Result<Option<RateLimit>> {
        Ok(self.http.last_rate_limit())
    }

    async fn get_commit_status(&self, git_ref: &str) -> Result<CommitStatus> {
        let sha = self.resolve_commit(git_ref).await?;
        let raw: Vec<BbBuildStatus> = paginate(
            &self.http,
            &self.repo_path(&format!("/commit/{sha}/statuses")),
            &[("pagelen", PAGE.to_string())],
            None,
            |_| true,
        )
        .await?;
        let checks: Vec<_> = raw.into_iter().map(BbBuildStatus::into_model).collect();
        Ok(CommitStatus {
            sha,
            state: combined_state(&checks),
            checks,
        })
    }

    async fn get_branch(&self, name: &str) -> Result<Branch> {
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        let (raw, repo) = tokio::join!(self.raw_ref("branches", name), self.raw_repo());
        Ok(raw?.into_branch(repo?.default_branch().as_deref()))
    }

    async fn list_branches(&self) -> Result<Vec<Branch>> {
        let path = self.repo_path("/refs/branches");
        let query = [("pagelen", PAGE.to_string())];
        let raw = paginate(&self.http, &path, &query, None, |_: &BbRef| true);
        let (raw, repo) = tokio::join!(raw, self.raw_repo());
        let default = repo?.default_branch();
        Ok(raw?
            .into_iter()
            .map(|b| b.into_branch(default.as_deref()))
            .collect())
    }

    async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch> {
        let hash = self.resolve_commit(base_commit).await?;
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        let raw: BbRef = self
            .http
            .post_json(
                &self.repo_path("/refs/branches"),
                &json!({ "name": name, "target": { "hash": hash } }),
            )
            .await?;
        Ok(raw.into_branch(None))
    }

    /// Commits of `head` that are not in `base` (oldest first) and the diff from their merge base.
    async fn compare_branches(&self, base: &str, head: &str) -> Result<CompareResult> {
        let (base_sha, head_sha) =
            tokio::try_join!(self.resolve_commit(base), self.resolve_commit(head))?;
        // Bitbucket writes the side with the changes first, the opposite of `git diff`.
        let spec = format!("{head_sha}..{base_sha}");
        let stat = self.repo_path(&format!("/diffstat/{spec}?topic=true"));
        let diff = self.repo_path(&format!("/diff/{spec}?topic=true"));
        let commits_path = self.repo_path("/commits");
        let query = [
            ("include", head_sha),
            ("exclude", base_sha),
            ("pagelen", PAGE.to_string()),
        ];
        let commits = paginate(&self.http, &commits_path, &query, None, |_: &BbCommit| true);
        let (files, commits) = tokio::try_join!(self.diff_files(&stat, &diff), commits)?;
        let commits: Vec<Commit> = commits
            .into_iter()
            .rev()
            .map(BbCommit::into_model)
            .collect();
        Ok(CompareResult {
            base: base.to_string(),
            head: head.to_string(),
            ahead_by: Some(commits.len() as u64),
            behind_by: None,
            commits,
            total_additions: files.iter().map(|f| f.additions).sum(),
            total_deletions: files.iter().map(|f| f.deletions).sum(),
            files,
        })
    }

    async fn get_tag(&self, name: &str) -> Result<Tag> {
        let name = name.strip_prefix("refs/tags/").unwrap_or(name);
        Ok(self.raw_ref("tags", name).await?.into_tag())
    }

    async fn list_tags(&self) -> Result<Vec<Tag>> {
        let raw: Vec<BbRef> = paginate(
            &self.http,
            &self.repo_path("/refs/tags"),
            &[("pagelen", PAGE.to_string())],
            None,
            |_| true,
        )
        .await?;
        Ok(raw.into_iter().map(BbRef::into_tag).collect())
    }

    async fn get_commit(&self, sha: &str) -> Result<Commit> {
        let rev = self.path_rev(Some(sha)).await?;
        let raw: BbCommit = self
            .http
            .get_json(&self.repo_path(&format!("/commit/{rev}")), &[])
            .await?;
        let stats: Result<Vec<BbDiffStat>> = paginate(
            &self.http,
            &self.repo_path(&format!("/diffstat/{}", raw.hash)),
            &[("pagelen", DIFFSTAT_PAGE.to_string())],
            None,
            |_| true,
        )
        .await;
        let mut commit = raw.into_model();
        match stats {
            Ok(stats) => {
                let files: Vec<DiffFile> = stats
                    .into_iter()
                    .filter_map(|s| s.into_model(|_| None))
                    .collect();
                let additions = files.iter().map(|f| f.additions).sum();
                let deletions = files.iter().map(|f| f.deletions).sum();
                commit.stats = Some(CommitStats {
                    additions,
                    deletions,
                    total: additions + deletions,
                });
                commit.files_changed = files.into_iter().map(|f| f.path).collect();
            }
            Err(e) if is_server_timeout(&e) => {}
            Err(e) => return Err(e),
        }
        Ok(commit)
    }

    async fn list_commits(&self, opts: &ListCommitsOpts) -> Result<Vec<Commit>> {
        let max = opts.limit.unwrap_or(usize::MAX);
        if max == 0 {
            return Ok(Vec::new());
        }
        let author = opts.author.as_deref().map(str::to_lowercase);
        let filtered = author.is_some() || opts.since.is_some() || opts.until.is_some();
        let mut query = vec![
            // Without `include` the API lists the commits of all branches and tags.
            ("include", include_ref(opts.branch.as_deref())),
            pagelen(opts.limit.filter(|_| !filtered), PAGE),
        ];
        if let Some(ref path) = opts.path {
            query.push(("path", path.trim_start_matches('/').to_string()));
        }
        let mut out: Vec<BbCommit> = Vec::new();
        for_each_page(
            &self.http,
            &self.repo_path("/commits"),
            &query,
            |items: Vec<BbCommit>| {
                // Topological order is only roughly chronological: stop once a whole page is older
                // than `since`, not at the first old commit.
                let all_old = opts.since.is_some_and(|since| {
                    !items.is_empty() && items.iter().all(|c| c.date.is_some_and(|d| d < since))
                });
                for c in items {
                    let keep = opts.since.is_none_or(|s| c.date.is_none_or(|d| d >= s))
                        && opts.until.is_none_or(|u| c.date.is_none_or(|d| d <= u))
                        && author
                            .as_deref()
                            .is_none_or(|n| c.author.as_ref().is_some_and(|a| a.matches(n)));
                    if keep {
                        out.push(c);
                        if out.len() >= max {
                            return ControlFlow::Break(());
                        }
                    }
                }
                if all_old {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            },
        )
        .await?;
        Ok(out.into_iter().map(BbCommit::into_model).collect())
    }

    /// Client-side search in commit messages: the commits endpoint has no filter language.
    async fn search_commits(&self, query: &str, opts: &SearchCommitsOpts) -> Result<Vec<Commit>> {
        let needle = query.to_lowercase();
        let mut params = vec![
            ("include", include_ref(opts.branch.as_deref())),
            ("pagelen", PAGE.to_string()),
        ];
        if let Some(ref path) = opts.path {
            params.push(("path", path.trim_start_matches('/').to_string()));
        }
        let raw: Vec<BbCommit> = paginate(
            &self.http,
            &self.repo_path("/commits"),
            &params,
            opts.limit,
            |c: &BbCommit| {
                c.message
                    .as_deref()
                    .is_some_and(|m| m.to_lowercase().contains(&needle))
            },
        )
        .await?;
        Ok(raw.into_iter().map(BbCommit::into_model).collect())
    }

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        let rev = self.path_rev(git_ref).await?;
        // A directory answers with a JSON listing, which the raw endpoint does not tell apart from
        // the content of a JSON file.
        let meta = self.raw_entry(&rev, path).await?;
        if meta.is_dir() {
            return Err(Error::Validation(format!("'{path}' is a directory")));
        }
        // Read the content at the commit the meta data came from.
        let rev = meta.commit.and_then(|c| c.hash).unwrap_or(rev);
        let api_path = self.repo_path(&format!("/src/{rev}/{}", encode_file_path(&meta.path)));
        let bytes = self.http.get_bytes(&api_path, &[]).await?;
        Ok(FileContent {
            path: meta.path,
            sha: None,
            size: bytes.len() as u64,
            bytes,
        })
    }

    async fn list_tree(
        &self,
        path: &str,
        git_ref: Option<&str>,
        recursive: bool,
    ) -> Result<Vec<FileEntry>> {
        let mut rev = self.path_rev(git_ref).await?;
        let depth = if recursive { TREE_DEPTH } else { 1 };
        // Without empty and `.` segments, as the API reports paths: depths are counted in segments.
        let segments: Vec<&str> = path
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        if segments.contains(&"..") {
            return Err(Error::Validation(format!(
                "path must not contain '..': '{path}'"
            )));
        }
        let mut pending = vec![(segments.join("/"), depth)];
        let mut out = Vec::new();
        while let Some((dir, depth)) = pending.pop() {
            let mut encoded = encode_file_path(&dir);
            if !encoded.is_empty() {
                encoded.push('/');
            }
            // The root listing requires the trailing slash.
            let api_path = self.repo_path(&format!("/src/{rev}/{encoded}"));
            let query = [
                ("pagelen", PAGE.to_string()),
                ("max_depth", depth.to_string()),
            ];
            let entries: Result<Vec<BbTreeEntry>> =
                paginate(&self.http, &api_path, &query, None, |_| true).await;
            let entries = match entries {
                Ok(e) => e,
                Err(e) if depth > 1 && is_server_timeout(&e) => {
                    pending.push((dir, depth / 2));
                    continue;
                }
                Err(e) => return Err(e),
            };
            let base = if dir.is_empty() {
                0
            } else {
                dir.split('/').count()
            };
            for entry in entries {
                // Read all listings of one walk from the same commit.
                if let Some(hash) = entry.commit.as_ref().and_then(|c| c.hash.clone()) {
                    rev = hash;
                }
                // Directories at the depth limit are listed but not expanded.
                if recursive && entry.is_dir() && entry.path.split('/').count() >= base + depth {
                    pending.push((entry.path.clone(), depth));
                }
                out.push(entry.into_model());
            }
        }
        if recursive {
            out.sort_by(|a, b| a.path.cmp(&b.path));
        }
        Ok(out)
    }

    /// Lexical search of the default branch through the workspace code search, one result per
    /// matched chunk. Needs an authenticated member of the workspace.
    async fn search_code(
        &self,
        query: &str,
        opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>> {
        let max = opts.limit.unwrap_or(usize::MAX);
        if max == 0 {
            return Ok(Vec::new());
        }
        if let Some(ref git_ref) = opts.git_ref {
            let default = self.raw_repo().await?.default_branch();
            if default.as_deref() != Some(git_ref.trim_start_matches("refs/heads/")) {
                return Err(not_supported(
                    "code_search on a ref other than the default branch",
                ));
            }
        }
        let mut filters =
            vec![json!({ "attribute": "repository", "eq": self.repo_ref.name.to_lowercase() })];
        let dir = opts
            .path
            .as_deref()
            .map(|p| p.trim().trim_matches('/'))
            .filter(|p| !p.is_empty());
        if let Some(dir) = dir {
            // Matches the folder names anywhere in the path; narrowed to the prefix below.
            filters.push(json!({ "attribute": "path", "eq": dir }));
        }
        let extension = opts
            .extension
            .as_deref()
            .map(|e| e.trim().trim_start_matches('.'))
            .filter(|e| !e.is_empty());
        if let Some(ext) = extension {
            filters.push(json!({ "attribute": "extension", "eq": ext }));
        }
        let mut body = json!({
            "query": { "search_term": query, "filters": { "and": filters } },
            "config": { "max_results": PAGE },
        });
        let path = format!(
            "/workspaces/{}/codesearch",
            encode_segment(&self.repo_ref.owner)
        );
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        loop {
            let page: BbCodeSearch = self.http.post_json(&path, &body).await?;
            for file in page.matched_files.unwrap_or_default() {
                let in_dir = dir.is_none_or(|d| {
                    file.path == d
                        || file
                            .path
                            .strip_prefix(d)
                            .is_some_and(|rest| rest.starts_with('/'))
                });
                if !in_dir {
                    continue;
                }
                let name = file.name.clone().unwrap_or_else(|| {
                    let name = file.path.rsplit('/').next();
                    name.unwrap_or(&file.path).to_string()
                });
                let git_ref = file.branch_or_tag_name.or(file.version);
                let chunks = file.matched_chunks.unwrap_or_default();
                let mut hits: Vec<_> = chunks
                    .into_iter()
                    .map(|c| (c.line(), c.source_code))
                    .collect();
                if hits.is_empty() {
                    hits.push((None, None));
                }
                for (line, snippet) in hits {
                    out.push(CodeSearchResult {
                        path: file.path.clone(),
                        name: name.clone(),
                        sha: None,
                        git_ref: git_ref.clone(),
                        line,
                        snippet,
                        url: file.url.clone(),
                    });
                    if out.len() >= max {
                        return Ok(out);
                    }
                }
            }
            let cursor = page
                .pagination
                .filter(|p| p.has_more)
                .and_then(|p| p.next_cursor);
            let (Some(cursor), Some(id)) = (cursor, page.id) else {
                return Ok(out);
            };
            if !seen.insert(cursor.clone()) {
                return Err(Error::Validation(
                    "Bitbucket returned a repeated code search cursor".into(),
                ));
            }
            body["request_id"] = json!(id);
            body["pagination"] = json!({ "next_cursor": cursor });
        }
    }

    async fn get_issue(&self, _number: u64) -> Result<Issue> {
        Err(not_supported(NO_ISSUES))
    }

    async fn list_issues(&self, _opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        Err(not_supported(NO_ISSUES))
    }

    async fn search_issues(&self, _query: &str, _opts: &SearchIssuesOpts) -> Result<Vec<Issue>> {
        Err(not_supported(NO_ISSUES))
    }

    async fn create_issue(&self, _req: &CreateIssue) -> Result<Issue> {
        Err(not_supported(NO_ISSUES))
    }

    async fn update_issue(&self, _number: u64, _req: &UpdateIssue) -> Result<Issue> {
        Err(not_supported(NO_ISSUES))
    }

    async fn list_issue_comments(&self, _number: u64) -> Result<Vec<Comment>> {
        Err(not_supported(NO_ISSUES))
    }

    async fn add_issue_comment(&self, _number: u64, _body: &str) -> Result<Comment> {
        Err(not_supported(NO_ISSUES))
    }

    async fn update_issue_comment(
        &self,
        _number: u64,
        _comment_id: &str,
        _body: &str,
    ) -> Result<Comment> {
        Err(not_supported(NO_ISSUES))
    }

    async fn delete_issue_comment(&self, _number: u64, _comment_id: &str) -> Result<()> {
        Err(not_supported(NO_ISSUES))
    }

    async fn list_issue_reactions(&self, _number: u64) -> Result<Vec<Reaction>> {
        Err(not_supported(NO_ISSUES))
    }

    async fn add_issue_reaction(&self, _number: u64, _content: &str) -> Result<Reaction> {
        Err(not_supported(NO_ISSUES))
    }

    async fn remove_issue_reaction(&self, _number: u64, _reaction: &str) -> Result<()> {
        Err(not_supported(NO_ISSUES))
    }

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        let raw = self.raw_pull(number).await?;
        Ok(self.pull_detail(raw).await)
    }

    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>> {
        // "Closed" includes merged pull requests, as on GitHub and Gitea.
        let state = match opts.state {
            PullRequestStateFilter::Open => r#"state = "OPEN""#,
            PullRequestStateFilter::Closed => {
                r#"(state = "MERGED" OR state = "DECLINED" OR state = "SUPERSEDED")"#
            }
            // Without any state filter only open pull requests are listed.
            PullRequestStateFilter::All => {
                r#"(state = "OPEN" OR state = "MERGED" OR state = "DECLINED" OR state = "SUPERSEDED")"#
            }
        };
        let mut filter = state.to_string();
        if let Some(ref branch) = opts.head_branch {
            filter.push_str(" AND source.branch.name = ");
            filter.push_str(&filter_literal(branch));
        }
        let query = [
            ("q", filter),
            ("sort", "-created_on".to_string()),
            // Asking for the commit fields also turns the 12-character hash into the full one.
            (
                "fields",
                "+values.closed_on,+values.source.commit.*".to_string(),
            ),
            pagelen(opts.limit, PR_PAGE),
        ];
        let raw: Vec<BbPullRequest> = paginate(
            &self.http,
            &self.repo_path("/pullrequests"),
            &query,
            opts.limit,
            |_| true,
        )
        .await?;
        Ok(raw.into_iter().map(BbPullRequest::into_model).collect())
    }

    /// `head_branch` also accepts `workspace:branch` and `workspace/repo:branch` for a fork.
    async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest> {
        let mut body = json!({
            "title": req.title,
            "description": req.body,
            "source": self.pull_source(&req.head_branch),
            "destination": { "branch": { "name": req.base_branch } },
        });
        if req.draft {
            body["draft"] = json!(true);
        }
        let raw: BbPullRequest = self
            .http
            .post_json(&self.repo_path("/pullrequests"), &body)
            .await?;
        Ok(self.pull_detail(raw).await)
    }

    async fn update_pull_request(
        &self,
        number: u64,
        req: &UpdatePullRequest,
    ) -> Result<PullRequest> {
        let edits_text = req.title.is_some() || req.body.is_some() || req.base_branch.is_some();
        let needs_title = edits_text && req.title.is_none();
        let current = if needs_title || req.state == Some(IssueState::Open) {
            Some(self.raw_pull(number).await?)
        } else {
            None
        };
        // Checked first, so that an impossible reopen changes nothing.
        if req.state == Some(IssueState::Open)
            && current
                .as_ref()
                .is_some_and(|c| c.state() != PullRequestState::Open)
        {
            return Err(not_supported("reopening a declined or merged pull request"));
        }
        // Fields left out keep their value. The exception may be `title`: the API document does not
        // say whether it is required, so the current one goes along, which is right either way.
        let mut body = json!({});
        if needs_title && let Some(title) = current.and_then(|c| c.title) {
            body["title"] = json!(title);
        }
        if let Some(ref title) = req.title {
            body["title"] = json!(title);
        }
        if let Some(ref text) = req.body {
            body["description"] = json!(text);
        }
        if let Some(ref base) = req.base_branch {
            body["destination"] = json!({ "branch": { "name": base } });
        }
        let mut latest: Option<BbPullRequest> = None;
        if edits_text {
            latest = Some(self.http.put_json(&self.pr_path(number, ""), &body).await?);
        }
        if req.state == Some(IssueState::Closed) {
            latest = Some(
                self.http
                    .post_json(&self.pr_path(number, "/decline"), &json!({}))
                    .await?,
            );
        }
        match latest {
            Some(raw) => Ok(self.pull_detail(raw).await),
            None => self.get_pull_request(number).await,
        }
    }

    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        // Both redirect to the diff of the pull request's own commits.
        self.diff_files(
            &self.pr_path(number, "/diffstat"),
            &self.pr_path(number, "/diff"),
        )
        .await
    }

    async fn get_pr_diff(&self, number: u64) -> Result<String> {
        self.http
            .get_text_with_accept(&self.pr_path(number, "/diff"), None)
            .await
    }

    /// General and inline comments, oldest first, without deleted ones and unpublished drafts.
    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let mut comments: Vec<Comment> = self
            .raw_comments(number)
            .await?
            .into_iter()
            .filter(BbComment::is_visible)
            .map(BbComment::into_model)
            .collect();
        // The API only roughly sorts by date.
        comments.sort_by_key(|c| c.created_at);
        Ok(comments)
    }

    async fn add_pr_comment(&self, number: u64, body: &str) -> Result<Comment> {
        self.post_comment(number, &json!({ "content": { "raw": body } }))
            .await
    }

    async fn update_pr_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let path = self.comment_path(number, comment_id)?;
        let raw: BbComment = self
            .http
            .put_json(&path, &json!({ "content": { "raw": body } }))
            .await?;
        Ok(raw.into_model())
    }

    async fn delete_pr_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        let path = self.comment_path(number, comment_id)?;
        self.http.delete(&path).await
    }

    async fn list_comment_reactions(
        &self,
        _number: u64,
        _comment_id: &str,
        _is_pr: bool,
    ) -> Result<Vec<Reaction>> {
        Err(not_supported("reactions"))
    }

    async fn add_comment_reaction(
        &self,
        _number: u64,
        _comment_id: &str,
        _content: &str,
        _is_pr: bool,
    ) -> Result<Reaction> {
        Err(not_supported("reactions"))
    }

    async fn remove_comment_reaction(
        &self,
        _number: u64,
        _comment_id: &str,
        _reaction: &str,
        _is_pr: bool,
    ) -> Result<()> {
        Err(not_supported("reactions"))
    }

    async fn list_pr_reactions(&self, _number: u64) -> Result<Vec<Reaction>> {
        Err(not_supported("reactions"))
    }

    async fn add_pr_reaction(&self, _number: u64, _content: &str) -> Result<Reaction> {
        Err(not_supported("reactions"))
    }

    async fn remove_pr_reaction(&self, _number: u64, _reaction: &str) -> Result<()> {
        Err(not_supported("reactions"))
    }

    /// Inline comments grouped by their top-level comment, whose id is the thread id.
    async fn list_pr_review_threads(&self, number: u64) -> Result<Vec<ReviewThread>> {
        let comments = self.raw_comments(number).await?;
        let parents: HashMap<u64, u64> = comments
            .iter()
            .filter_map(|c| Some((c.id, c.parent.as_ref()?.id)))
            .collect();
        // Replies can answer replies.
        let root_of = |mut id: u64| {
            let mut seen = HashSet::new();
            while let Some(parent) = parents.get(&id)
                && seen.insert(id)
            {
                id = *parent;
            }
            id
        };
        let mut threads: Vec<ReviewThread> = Vec::new();
        let mut index = HashMap::new();
        // Top-level comments first: they define the anchor and the resolution. A reply only opens
        // a thread when its top-level comment is missing.
        let (tops, replies): (Vec<_>, Vec<_>) = comments.iter().partition(|c| c.parent.is_none());
        for c in tops.into_iter().chain(replies) {
            let root = root_of(c.id);
            let Some(ref inline) = c.inline else { continue };
            if index.contains_key(&root) {
                continue;
            }
            index.insert(root, threads.len());
            threads.push(ReviewThread {
                id: root.to_string(),
                path: inline.path.clone(),
                line: inline.line(),
                is_resolved: c.is_resolved(),
                is_outdated: inline.outdated == Some(true),
                comments: Vec::new(),
            });
        }
        for c in comments.into_iter().filter(BbComment::is_visible) {
            if let Some(&i) = index.get(&root_of(c.id)) {
                threads[i].comments.push(c.into_model());
            }
        }
        threads.retain(|t| !t.comments.is_empty());
        for thread in &mut threads {
            thread.comments.sort_by_key(|c| c.created_at);
        }
        Ok(threads)
    }

    async fn reply_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let parent = parse_comment_id(thread_id)?;
        self.post_comment(
            number,
            &json!({ "content": { "raw": body }, "parent": { "id": parent } }),
        )
        .await
    }

    /// `thread_id` is any top-level comment, general ones included.
    async fn resolve_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        resolved: bool,
    ) -> Result<()> {
        let comment = self.comment_path(number, thread_id)?;
        let path = format!("{comment}/resolve");
        let result = if resolved {
            self.http.post_empty(&path, None).await
        } else {
            self.http.delete(&path).await
        };
        // Already in the wanted state: `409` when resolving, `404` when reopening.
        if let Err(Error::Validation(_) | Error::NotFound(_)) = &result
            && let Ok(current) = self.http.get_json::<BbComment>(&comment, &[]).await
            && current.is_resolved() == resolved
        {
            return Ok(());
        }
        result
    }

    /// Comments anchor to the current head of the pull request; `commit_id` has no equivalent.
    async fn add_pr_review_comment(&self, req: &CreatePullRequestReviewComment) -> Result<Comment> {
        self.post_comment(req.number, &line_comment(&req.line_comment()))
            .await
    }

    /// A review is a vote plus a separate comment. The comment goes first, so that a failure in
    /// between does not leave a vote without its explanation. A vote without a comment returns a
    /// record of the vote with the id `<event>-<number>`, which is not a comment id.
    ///
    /// Bitbucket has no check of the head commit: it is read right before the write, and a push in
    /// between is not noticed.
    ///
    /// Line comments take a request each. They come first and the vote last, with the head read
    /// again in between, so that a failure never leaves a vote without what belongs to it.
    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        let vote = match req.event {
            ReviewEvent::Approve => Some("approve"),
            ReviewEvent::RequestChanges => Some("request-changes"),
            ReviewEvent::Comment => None,
        };
        let confirm = || {
            confirm_if_expected(
                req.expected_head_sha.as_deref(),
                number,
                self.get_pr_head_sha(number),
            )
        };
        if vote.is_none() && req.comments.is_empty() && req.body.trim().is_empty() {
            return Err(Error::Validation("a comment review needs a body".into()));
        }
        let changed = self.check_changed(number, &req.comments).await;
        // The head is the better reason: after a push, a file may not be changed any more.
        confirm().await?;
        changed?;
        let mut written = Written::of(&req.comments);
        let mut comment = None;
        for line in &req.comments {
            match self.post_comment(number, &line_comment(line)).await {
                Ok(posted) => {
                    written.posted.push(posted.id.clone());
                    comment.get_or_insert(posted);
                }
                Err(e) => return Err(written.comment_failed(e)),
            }
        }
        if !req.body.trim().is_empty() {
            match self.add_pr_comment(number, &req.body).await {
                Ok(posted) => comment = Some(posted),
                Err(e) if req.comments.is_empty() => return Err(e),
                Err(e) => return Err(written.summary_failed(e)),
            }
            written.summary = Some(true);
        }
        let Some(vote) = vote else {
            return comment
                .ok_or_else(|| Error::Validation("a comment review needs a body".to_string()));
        };
        if !req.comments.is_empty()
            && let Err(e) = confirm().await
        {
            return Err(written.fail(e));
        }
        let voted: Result<BbParticipant> = self
            .http
            .post_json(&self.pr_path(number, &format!("/{vote}")), &json!({}))
            .await;
        let participant = match voted {
            Ok(participant) => participant,
            Err(e) if req.comments.is_empty() => return Err(e),
            Err(e) => return Err(written.verdict_failed(e)),
        };
        Ok(comment.unwrap_or_else(|| Comment {
            id: format!("{vote}-{number}"),
            body: String::new(),
            author: participant
                .user
                .map(BbAccount::into_model)
                .unwrap_or_else(ghost_user),
            created_at: participant.participated_on.unwrap_or_else(Utc::now),
            updated_at: None,
            reply_to: None,
            url: None,
        }))
    }

    async fn get_pr_head_sha(&self, number: u64) -> Result<Option<String>> {
        let hash = self.raw_pull(number).await?.head_hash();
        self.full_hash(hash).await
    }

    /// Bitbucket has no check of the head commit: it is read right before the merge, and a push in
    /// between is only noticed when it comes during the merge itself.
    async fn merge_pull_request(&self, number: u64, req: &MergePullRequest) -> Result<()> {
        // Never ask for the deletion of a branch in a fork or in an unknown repository.
        let delete_branch = req.delete_branch && self.raw_pull(number).await?.same_repository();
        let mut body = json!({
            "merge_strategy": match req.method {
                MergeMethod::Merge => "merge_commit",
                MergeMethod::Squash => "squash",
                // Linear history without a merge commit, like a GitHub rebase merge.
                MergeMethod::Rebase => "rebase_fast_forward",
            },
            // Explicit, because the default is the setting stored in the pull request.
            "close_source_branch": delete_branch,
        });
        let title = req.commit_title.as_deref().filter(|s| !s.is_empty());
        let text = req.commit_message.as_deref().filter(|s| !s.is_empty());
        match (title, text) {
            (Some(title), Some(text)) => body["message"] = json!(format!("{title}\n\n{text}")),
            (Some(one), None) | (None, Some(one)) => body["message"] = json!(one),
            (None, None) => {}
        }
        // Last, to keep the time between the check and the merge short.
        let head = confirm_if_expected(
            req.expected_head_sha.as_deref(),
            number,
            self.get_pr_head_sha(number),
        )
        .await?;
        let merged = self
            .http
            .post_json_raw(&self.pr_path(number, "/merge"), &body)
            .await;
        let (status, headers, text) =
            explain_refusal(merged, head.as_deref(), None, self.get_pr_head_sha(number)).await?;
        if status == StatusCode::ACCEPTED {
            return self.wait_merge(number, &headers, head.as_deref()).await;
        }
        let merged: BbPullRequest = serde_json::from_str(&text).map_err(|e| Error::Decode {
            context: format!("merge of pull request #{number}"),
            message: e.to_string(),
        })?;
        if merged.state() != PullRequestState::Merged {
            return Err(Error::Validation(format!(
                "pull request #{number} is not merged yet (state {}{})",
                merged.state.as_deref().unwrap_or("unknown"),
                if merged.queued == Some(true) {
                    ", waiting in the merge queue"
                } else {
                    ""
                }
            )));
        }
        Ok(())
    }

    async fn get_release(&self, _tag: &str) -> Result<Release> {
        Err(not_supported("releases"))
    }

    async fn get_latest_release(&self, _opts: &GetLatestReleaseOpts) -> Result<Release> {
        Err(not_supported("releases"))
    }

    async fn list_releases(&self, _opts: &ListReleasesOpts) -> Result<Vec<Release>> {
        Err(not_supported("releases"))
    }

    async fn create_release(&self, _req: &CreateRelease) -> Result<Release> {
        Err(not_supported("releases"))
    }

    async fn upload_release_asset(&self, _req: &UploadReleaseAsset) -> Result<Asset> {
        // `/downloads` takes files, but for the repository and not for a tag.
        Err(not_supported("release assets"))
    }

    async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        Err(not_supported("workflow definitions"))
    }

    async fn get_workflow(&self, _workflow_id: &str) -> Result<Workflow> {
        Err(not_supported("workflow definitions"))
    }

    /// `run_id` is a pipeline UUID (with or without braces) or a build number.
    async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun> {
        let id = run_id.trim();
        let segment = if id.bytes().all(|b| b.is_ascii_digit()) {
            id.to_string()
        } else {
            braced(id)
        };
        if segment.is_empty() {
            return Err(Error::Validation("run id must not be empty".into()));
        }
        let raw: BbPipeline = self
            .http
            .get_json(&self.repo_path(&format!("/pipelines/{segment}")), &[])
            .await?;
        Ok(raw.into_model(&self.repo_url()))
    }

    async fn list_workflow_runs(&self, opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        let status = opts
            .status
            .as_deref()
            .map(normalize_status)
            .filter(|s| !s.is_empty());
        let selector = opts.workflow_id.as_deref().and_then(parse_selector);
        let selector_id = selector.map(|(kind, pattern)| {
            BbSelector {
                kind: Some(kind.to_string()),
                pattern: pattern.map(str::to_string),
            }
            .id()
        });

        // The default order is oldest first.
        let mut query = vec![("sort", "-created_on".to_string())];
        if let Some(ref branch) = opts.branch {
            query.push(("target.branch", branch.clone()));
        }
        if let Some((kind, pattern)) = selector {
            let kind = match kind {
                "branches" => "BRANCH",
                "tags" => "TAG",
                "pull-requests" => "PULLREQUESTS",
                "default" => "DEFAULT",
                _ => "CUSTOM",
            };
            query.push(("target.selector.type", kind.to_string()));
            if let Some(pattern) = pattern {
                query.push(("target.selector.pattern", pattern.to_string()));
            }
        }
        let server_statuses: Vec<Option<&str>> = match status.as_deref().map(status_filters) {
            Some(Some(values)) => values.into_iter().map(Some).collect(),
            _ => vec![None],
        };
        let exact = selector.is_none() && (status.is_none() || server_statuses[0].is_some());
        query.push(pagelen(opts.limit.filter(|_| exact), PAGE));

        let repo_url = self.repo_url();
        let path = self.repo_path("/pipelines");
        let mut runs = Vec::new();
        for value in &server_statuses {
            let mut query = query.clone();
            if let Some(value) = value {
                query.push(("status", value.to_string()));
            }
            for_each_page(&self.http, &path, &query, {
                let runs = &mut runs;
                let mut found = 0usize;
                let (status, selector_id, repo_url) = (&status, &selector_id, &repo_url);
                move |items: Vec<BbPipeline>| {
                    for raw in items {
                        if opts.limit.is_some_and(|max| found >= max) {
                            return ControlFlow::Break(());
                        }
                        let run = raw.into_model(repo_url);
                        let keep = selector_id.as_ref().is_none_or(|id| run.workflow_id == *id)
                            && status.as_ref().is_none_or(|s| {
                                run.status == *s || run.conclusion.as_ref() == Some(s)
                            });
                        if keep {
                            found += 1;
                            runs.push(run);
                        }
                    }
                    if opts.limit.is_some_and(|max| found >= max) {
                        return ControlFlow::Break(());
                    }
                    ControlFlow::Continue(())
                }
            })
            .await?;
        }
        if server_statuses.len() > 1 {
            runs.sort_by_key(|r: &WorkflowRun| std::cmp::Reverse(r.created_at));
        }
        if let Some(max) = opts.limit {
            runs.truncate(max);
        }
        Ok(runs)
    }

    /// Pipeline steps. The job id is `<pipeline uuid>:<step uuid>`, as `get_job_logs` needs both.
    async fn list_workflow_jobs(&self, run_id: &str) -> Result<Vec<WorkflowJob>> {
        let uuid = self.pipeline_uuid(run_id).await?;
        let raw: Vec<BbStep> = paginate(
            &self.http,
            &self.repo_path(&format!("/pipelines/{}/steps", braced(&uuid))),
            &[("pagelen", PAGE.to_string())],
            None,
            |_| true,
        )
        .await?;
        Ok(raw
            .into_iter()
            .enumerate()
            .map(|(i, s)| s.into_model(&uuid, i))
            .collect())
    }

    async fn get_job_logs(&self, job_id: &str) -> Result<String> {
        let Some((run, step)) = job_id.split_once(':') else {
            return Err(Error::Validation(format!(
                "invalid Bitbucket job id '{job_id}': expected '<pipeline uuid>:<step uuid>' as \
                 returned by list_workflow_jobs"
            )));
        };
        let uuid = self.pipeline_uuid(run).await?;
        // Redirects to a signed storage URL once the step has finished.
        let path = self.repo_path(&format!(
            "/pipelines/{}/steps/{}/log",
            braced(&uuid),
            braced(step)
        ));
        self.http.get_text_with_accept(&path, None).await
    }

    /// `workflow_id` names the pipeline to run: empty or `bitbucket-pipelines.yml` for the one that
    /// matches the ref, `custom:<name>` (or just the name) for a custom pipeline. Inputs become
    /// pipeline variables.
    async fn dispatch_workflow(&self, req: &DispatchWorkflow) -> Result<DispatchedRun> {
        #[derive(serde::Deserialize)]
        struct BbDispatchResp {
            uuid: Option<String>,
            build_number: Option<u64>,
        }
        let mut target = self.pipeline_target(req.git_ref.trim()).await?;
        if let Some((kind, pattern)) = parse_selector(&req.workflow_id) {
            let mut selector = json!({ "type": kind });
            if let Some(pattern) = pattern {
                selector["pattern"] = json!(pattern);
            }
            target["selector"] = selector;
        }
        let mut body = json!({ "target": target });
        if !req.inputs.is_empty() {
            let variables = req.inputs.iter();
            body["variables"] = variables
                .map(|(k, v)| json!({ "key": k, "value": v }))
                .collect();
        }
        let path = self.repo_path("/pipelines");
        let (_status, _headers, raw) = self.http.post_json_raw(&path, &body).await?;
        if raw.trim().is_empty() {
            return Ok(DispatchedRun::default());
        }
        let resp: BbDispatchResp = serde_json::from_str(&raw).map_err(|e| Error::Decode {
            context: path,
            message: e.to_string(),
        })?;
        Ok(DispatchedRun {
            run_id: resp
                .uuid
                .map(|u| strip_braces(&u))
                .filter(|s| !s.is_empty()),
            url: resp
                .build_number
                .map(|n| format!("{}/pipelines/results/{n}", self.repo_url())),
        })
    }

    async fn rerun_workflow_run(&self, _run_id: &str, _failed_only: bool) -> Result<()> {
        // `dispatch_workflow` can start a new pipeline for the same ref.
        Err(not_supported("pipeline rerun"))
    }

    async fn cancel_workflow_run(&self, run_id: &str) -> Result<()> {
        let uuid = self.pipeline_uuid(run_id).await?;
        let path = self.repo_path(&format!("/pipelines/{}/stopPipeline", braced(&uuid)));
        self.http.post_empty(&path, None).await
    }

    async fn list_workflow_artifacts(&self, _run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        Err(not_supported("pipeline artifacts"))
    }

    async fn download_workflow_artifact(&self, _artifact_id: &str) -> Result<Vec<u8>> {
        Err(not_supported("pipeline artifacts"))
    }

    async fn list_labels(&self) -> Result<Vec<Label>> {
        Err(not_supported("labels"))
    }

    async fn create_label(&self, _req: &CreateLabel) -> Result<Label> {
        Err(not_supported("labels"))
    }

    async fn delete_label(&self, _name: &str) -> Result<()> {
        Err(not_supported("labels"))
    }

    async fn list_milestones(&self, _state: IssueStateFilter) -> Result<Vec<Milestone>> {
        Err(not_supported("milestones"))
    }

    async fn create_milestone(&self, _req: &CreateMilestone) -> Result<Milestone> {
        Err(not_supported("milestones"))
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
        _existing_sha: Option<&str>,
    ) -> Result<()> {
        // An upload resets the file attributes unless it repeats them.
        let rev = self.path_rev(Some(branch)).await?;
        let attribute = match self.raw_entry(&rev, path).await {
            Ok(entry) => ["link", "executable"]
                .into_iter()
                .find(|a| entry.has_attribute(a)),
            Err(Error::NotFound(_)) => None,
            Err(e) => return Err(e),
        };
        let (content_type, body) = commit_form(path, branch, message, attribute, content)?;
        self.http
            .post_bytes_empty(&self.repo_path("/src"), &content_type, body)
            .await
    }

    async fn delete_file(
        &self,
        path: &str,
        branch: &str,
        message: &str,
        _existing_sha: Option<&str>,
    ) -> Result<()> {
        // A path in `files` without uploaded content is deleted.
        let file = format!("/{}", path.trim_matches('/'));
        self.http
            .post_form_empty(
                &self.repo_path("/src"),
                &[("message", message), ("branch", branch), ("files", &file)],
            )
            .await
    }
}

/// Bitbucket Cloud workspace provider.
pub struct BitbucketOwner {
    http: HttpClient,
    owner_ref: OwnerRef,
}

impl BitbucketOwner {
    pub fn new(owner_ref: OwnerRef, opts: &ClientOptions) -> Result<Self> {
        let http = make_http(
            &owner_ref.host,
            &owner_ref.api_base_url,
            owner_ref.is_default_host,
            opts,
        )?;
        Ok(Self { http, owner_ref })
    }

    fn repos_path(&self, suffix: &str) -> String {
        format!(
            "/repositories/{}{suffix}",
            encode_segment(&self.owner_ref.name)
        )
    }

    fn web(&self) -> &str {
        self.owner_ref.web_base_url.trim_end_matches('/')
    }
}

/// URL slug Bitbucket derives from a repository name.
fn repo_slug(name: &str) -> String {
    let mapped: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    mapped.trim_matches('-').to_string()
}

/// Refuse what would address the workspace (`.`, `..`) or something below a repository.
fn check_slug(slug: &str, name: &str) -> Result<()> {
    if matches!(slug, "" | "." | "..") || slug.contains('/') {
        return Err(Error::Validation(format!(
            "invalid repository name: '{name}'"
        )));
    }
    Ok(())
}

#[async_trait]
impl ForgeOwner for BitbucketOwner {
    fn forge(&self) -> ForgeKind {
        ForgeKind::Bitbucket
    }

    fn name(&self) -> &str {
        &self.owner_ref.name
    }

    fn open_repository(&self, owner: &str, name: &str) -> Result<Repository> {
        let repo_ref = self.owner_ref.repo_ref_with_owner(owner, name);
        let provider = BitbucketRepository::with_http(self.http.clone(), repo_ref);
        Ok(Repository::new(Arc::new(provider)))
    }

    async fn get_user(&self) -> Result<User> {
        let path = format!("/workspaces/{}", encode_segment(&self.owner_ref.name));
        let raw: BbWorkspace = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_user(&self.owner_ref.name))
    }

    /// The fork count is not part of the list and stays 0 here; `get_info` fills it.
    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        let raw: Vec<BbRepo> = paginate(
            &self.http,
            &self.repos_path(""),
            &[pagelen(opts.limit, PAGE)],
            opts.limit,
            |_| true,
        )
        .await?;
        Ok(raw
            .into_iter()
            .map(|r| r.into_model(self.web(), 0))
            .collect())
    }

    /// The repository goes into the oldest project of the workspace (Bitbucket's default).
    async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo> {
        let slug = repo_slug(&req.name);
        check_slug(&slug, &req.name)?;
        let raw: BbRepo = self
            .http
            .post_json(
                &self.repos_path(&format!("/{}", encode_segment(&slug))),
                &json!({
                    "scm": "git",
                    "name": req.name,
                    "description": req.description,
                    "is_private": req.private,
                }),
            )
            .await?;
        Ok(raw.into_model(self.web(), 0))
    }

    async fn delete_repository(&self, name: &str) -> Result<()> {
        let slug = name.trim();
        check_slug(slug, name)?;
        self.http
            .delete(&self.repos_path(&format!("/{}", encode_segment(slug))))
            .await
    }
}
