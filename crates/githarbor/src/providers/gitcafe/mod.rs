#[cfg(test)]
mod tests;
mod types;

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::Utc;
use reqwest::header::HeaderMap;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;

use crate::commit_author::{git_config_value, resolve_commit_author};
use crate::error::{Error, Result};
use crate::head::{confirm_head, explain_refusal};
use crate::http::{AuthScheme, HttpClient, encode_segment, resolve_token};
use crate::model::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitStatus,
    CommitStatusState, CompareResult, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DiffFile, DispatchWorkflow,
    DispatchedRun, FileContent, FileEntry, FileKind, ForgeKind, GetLatestReleaseOpts, Issue,
    IssueState, IssueStateFilter, Label, LanguageStats, ListCommitsOpts, ListContributorsOpts,
    ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts,
    ListWorkflowRunsOpts, MergeMethod, MergePullRequest, Milestone, PullRequest,
    PullRequestStateFilter, RateLimit, Reaction, Release, RepoInfo, ReviewEvent, ReviewLineComment,
    ReviewThread, SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts, SubmitReview, Tag,
    UpdateIssue, UpdatePullRequest, UploadReleaseAsset, User, Workflow, WorkflowArtifact,
    WorkflowJob, WorkflowRun, normalize_reaction_content,
};
use crate::review::{Written, check_count, is_ambiguous};
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};
use types::*;

fn not_supported(feature: &'static str) -> Error {
    Error::NotSupported {
        feature,
        forge: ForgeKind::GitCafe,
    }
}

/// Maximum paths per `POST .../diff-files` / `POST .../compare/files` request (spec `maxItems`).
const PATCH_BATCH: usize = 64;

/// Bounded polling for GitCafe's asynchronous jobs (ref writes, changesets, merges, admissions).
#[derive(Debug, Clone, Copy)]
pub(crate) struct PollConfig {
    pub(crate) initial: Duration,
    pub(crate) max: Duration,
    pub(crate) timeout: Duration,
}

impl Default for PollConfig {
    fn default() -> Self {
        Self {
            initial: Duration::from_millis(250),
            max: Duration::from_secs(2),
            timeout: Duration::from_secs(60),
        }
    }
}

struct Poller {
    deadline: tokio::time::Instant,
    delay: Duration,
    max: Duration,
    timeout: Duration,
}

impl Poller {
    fn new(cfg: PollConfig) -> Self {
        Self {
            deadline: tokio::time::Instant::now() + cfg.timeout,
            delay: cfg.initial,
            max: cfg.max,
            timeout: cfg.timeout,
        }
    }

    /// Sleep before the next poll; `false` once the deadline has passed.
    async fn wait(&mut self) -> bool {
        let now = tokio::time::Instant::now();
        if now >= self.deadline {
            return false;
        }
        let sleep = self.delay.min(self.deadline - now);
        tokio::time::sleep(sleep).await;
        self.delay = (self.delay * 2).min(self.max);
        true
    }

    fn timed_out(&self, what: &str) -> Error {
        Error::Validation(format!(
            "{what} did not finish within {}s; it may still complete on the server",
            self.timeout.as_secs()
        ))
    }
}

/// Idempotency key for GitCafe writes (`requestKey` / `requestId`): a random UUID v4 string.
fn request_key() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let state = std::collections::hash_map::RandomState::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut bytes = [0u8; 16];
    for (i, chunk) in bytes.chunks_mut(8).enumerate() {
        let mut h = state.build_hasher();
        h.write_u128(nanos);
        h.write_u64(count);
        h.write_u32(std::process::id());
        h.write_usize(i);
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn is_oid(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn branch_ref(branch: &str) -> String {
    if branch.starts_with("refs/") {
        branch.to_string()
    } else {
        format!("refs/heads/{branch}")
    }
}

/// Fetch cursor pages (`items` + `next`, `after` + `limit` query) until `limit` matching items
/// were collected or the last page was read.
async fn paginate<T, F>(
    http: &HttpClient,
    path: &str,
    query: &[(&str, String)],
    page_size: usize,
    limit: Option<usize>,
    mut predicate: F,
) -> Result<Vec<T>>
where
    T: DeserializeOwned,
    F: FnMut(&T) -> bool,
{
    if limit == Some(0) {
        return Ok(Vec::new());
    }
    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut q = query.to_vec();
        q.push(("limit", page_size.to_string()));
        if let Some(ref c) = cursor {
            q.push(("after", c.clone()));
        }
        let page: Page<T> = http.get_json(path, &q).await?;
        for item in page.items {
            if predicate(&item) {
                results.push(item);
                if limit.is_some_and(|max| results.len() >= max) {
                    return Ok(results);
                }
            }
        }
        match page.next {
            Some(next) if !next.is_empty() => {
                if !seen.insert(next.clone()) {
                    return Err(Error::Validation(format!(
                        "GitCafe returned a repeated pagination cursor for '{path}'"
                    )));
                }
                cursor = Some(next);
            }
            _ => return Ok(results),
        }
    }
}

fn make_http(
    api_base_url: &str,
    host: &str,
    is_default_host: bool,
    opts: &ClientOptions,
) -> Result<(HttpClient, bool)> {
    let token = resolve_token(ForgeKind::GitCafe, host, is_default_host, opts);
    let authenticated = token.is_some();
    let http = HttpClient::new(
        api_base_url,
        AuthScheme::Bearer,
        token,
        HeaderMap::new(),
        opts,
    )?
    .with_slash_at_end();
    Ok((http, authenticated))
}

/// GitCafe (`https://git.cafe`) repository provider.
///
/// Targets the unversioned GitCafe REST API (`/api`, OpenAPI 3.1, downloaded 2026-12-09) with
/// Bearer auth (personal access or OAuth token) and cursor pagination. Branch creation, file
/// writes (server-side changesets), pull request merges and repository creation are asynchronous
/// jobs on GitCafe; these methods poll the job (bounded) and return the final result.
pub struct GitCafeRepository {
    http: HttpClient,
    repo_ref: RepoRef,
    poll: PollConfig,
    author: OnceCell<(String, String)>,
}

impl GitCafeRepository {
    pub fn new(repo_ref: RepoRef, opts: &ClientOptions) -> Result<Self> {
        let (http, _) = make_http(
            &repo_ref.api_base_url,
            &repo_ref.host,
            repo_ref.is_default_host,
            opts,
        )?;
        Ok(Self {
            http,
            repo_ref,
            poll: PollConfig::default(),
            author: OnceCell::new(),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_commit_author(self, name: &str, email: &str) -> Self {
        Self {
            author: OnceCell::new_with(Some((name.to_string(), email.to_string()))),
            ..self
        }
    }

    #[cfg(test)]
    pub(crate) fn with_poll_config(mut self, poll: PollConfig) -> Self {
        self.poll = poll;
        self
    }

    fn web(&self) -> &str {
        &self.repo_ref.web_base_url
    }

    fn repo_path(&self, suffix: &str) -> String {
        format!(
            "/repos/{}/{}{suffix}",
            encode_segment(&self.repo_ref.owner),
            encode_segment(&self.repo_ref.name)
        )
    }

    fn repo_url(&self) -> String {
        format!(
            "{}/{}/{}",
            self.web(),
            self.repo_ref.owner,
            self.repo_ref.name
        )
    }

    fn repo_api_base(&self) -> String {
        format!("{}{}", self.http.base_url(), self.repo_path(""))
    }

    fn issue_model(&self, raw: CafeIssue) -> Issue {
        raw.into_model(self.web(), &self.repo_ref.owner, &self.repo_ref.name)
    }

    fn pull_model(&self, raw: &CafePull) -> PullRequest {
        raw.to_model(self.web(), &self.repo_ref.owner, &self.repo_ref.name)
    }

    fn release_model(&self, raw: CafeRelease) -> Release {
        raw.into_model(
            self.web(),
            &self.repo_api_base(),
            &self.repo_ref.owner,
            &self.repo_ref.name,
        )
    }

    fn commit_model(&self, raw: CafeCommit) -> Commit {
        raw.into_model(self.web(), &self.repo_ref.owner, &self.repo_ref.name)
    }

    fn issue_comment_model(&self, number: u64, raw: CafeIssueComment) -> Comment {
        let url = format!("{}/issues/{number}", self.repo_url());
        raw.into_model(self.web(), &url)
    }

    fn pull_comment_model(&self, number: u64, raw: CafePullComment) -> Comment {
        let url = format!("{}/pull/{number}", self.repo_url());
        raw.into_model(self.web(), &url)
    }

    async fn repo_detail(&self) -> Result<CafeRepo> {
        self.http.get_json(&self.repo_path("/"), &[]).await
    }

    async fn raw_issue(&self, number: u64) -> Result<CafeIssue> {
        self.http
            .get_json(&self.repo_path(&format!("/issues/{number}")), &[])
            .await
    }

    async fn raw_pull(&self, number: u64) -> Result<CafePull> {
        self.http
            .get_json(&self.repo_path(&format!("/pulls/{number}")), &[])
            .await
    }

    async fn list_raw_labels(&self) -> Result<Vec<CafeLabel>> {
        paginate(
            &self.http,
            &self.repo_path("/labels"),
            &[],
            100,
            None,
            |_| true,
        )
        .await
    }

    /// Map label names to GitCafe label ids (case-insensitive); unknown names are an error.
    async fn label_ids(&self, names: &[String]) -> Result<Vec<String>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let labels = self.list_raw_labels().await?;
        names
            .iter()
            .map(|wanted| {
                labels
                    .iter()
                    .find(|l| l.name.eq_ignore_ascii_case(wanted))
                    .map(|l| l.id.clone())
                    .ok_or_else(|| Error::Validation(format!("label '{wanted}' does not exist")))
            })
            .collect()
    }

    /// Map user handles to GitCafe actor ids via the public profile endpoint.
    async fn actor_ids(&self, handles: &[String]) -> Result<Vec<String>> {
        let mut ids = Vec::with_capacity(handles.len());
        for handle in handles {
            let path = format!("/users/{}", encode_segment(handle.trim_start_matches('@')));
            let profile: CafeProfile = self.http.get_json(&path, &[]).await?;
            ids.push(profile.actor_id);
        }
        Ok(ids)
    }

    /// Qualify a revision name: GitCafe's `ref` parameters accept only `HEAD` and full ref names
    /// (`refs/heads/...`, `refs/tags/...`; a short name is a 400), so a short name is looked up as
    /// a branch first, then as a tag.
    async fn qualify_ref(&self, git_ref: &str) -> Result<String> {
        if git_ref == "HEAD" || git_ref.starts_with("refs/") {
            return Ok(git_ref.to_string());
        }
        if self.find_ref("branches", git_ref).await?.is_some() {
            return Ok(format!("refs/heads/{git_ref}"));
        }
        if self.find_ref("tags", git_ref).await?.is_some() {
            return Ok(format!("refs/tags/{git_ref}"));
        }
        Err(Error::NotFound(format!(
            "'{git_ref}' is not a branch, tag or full commit id"
        )))
    }

    /// Query pair addressing a revision: `oid` for a full commit id, a qualified `ref` otherwise.
    async fn rev_query(&self, git_ref: &str) -> Result<(&'static str, String)> {
        if is_oid(git_ref) {
            return Ok(("oid", git_ref.to_ascii_lowercase()));
        }
        Ok(("ref", self.qualify_ref(git_ref).await?))
    }

    /// Resolve a branch, tag, `refs/...` name or commit id to its full commit id.
    async fn resolve_commit(&self, git_ref: &str) -> Result<String> {
        if is_oid(git_ref) {
            return Ok(git_ref.to_ascii_lowercase());
        }
        let query = [self.rev_query(git_ref).await?];
        let commit: CafeCommit = self
            .http
            .get_json(&self.repo_path("/commit"), &query)
            .await?;
        Ok(commit.oid)
    }

    async fn branch_tip(&self, branch: &str) -> Result<String> {
        let commit: CafeCommit = self
            .http
            .get_json(&self.repo_path("/commit"), &[("ref", branch_ref(branch))])
            .await?;
        Ok(commit.oid)
    }

    async fn find_ref(&self, kind: &str, name: &str) -> Result<Option<CafeRef>> {
        let found: Vec<CafeRef> = paginate(
            &self.http,
            &self.repo_path("/refs"),
            &[("kind", kind.to_string()), ("search", name.to_string())],
            200,
            Some(1),
            |r: &CafeRef| r.name == name,
        )
        .await?;
        Ok(found.into_iter().next())
    }

    /// Poll a `GitPushStatus` job (`refs/creations`, `refs/deletions`, `changesets`) until it is
    /// settled: succeeded and accounted (projected into reads), or failed.
    async fn wait_push(&self, kind: &str, mut status: CafePushStatus) -> Result<CafePushStatus> {
        let mut poller = Poller::new(self.poll);
        loop {
            match status.state.as_str() {
                "succeeded" if status.accounted => return Ok(status),
                "failed" | "cancelled" | "canceled" | "superseded" => {
                    return Err(Error::Validation(status.failure_message()));
                }
                _ => {}
            }
            if !poller.wait().await {
                return Err(poller.timed_out(&format!(
                    "GitCafe {kind} job {} (state '{}')",
                    status.id, status.state
                )));
            }
            let path = self.repo_path(&format!("/{kind}/{}", encode_segment(&status.id)));
            status = self.http.get_json(&path, &[]).await?;
        }
    }

    async fn wait_merge(
        &self,
        number: u64,
        mut outcome: CafeMergeOutcome,
        pinned: Option<&str>,
    ) -> Result<()> {
        let mut poller = Poller::new(self.poll);
        loop {
            match outcome.state.as_str() {
                "completed" => return Ok(()),
                "failed" | "cancelled" | "canceled" | "refused" => {
                    let failed = Err(Error::Validation(format!(
                        "merge of pull request #{number} failed: {}",
                        outcome.failure_message()
                    )));
                    let head = self.get_pr_head_sha(number);
                    return explain_refusal(failed, pinned, None, head).await;
                }
                _ => {}
            }
            if !poller.wait().await {
                let waiting = outcome
                    .waiting
                    .map(|w| format!(" ({})", w.reason))
                    .unwrap_or_default();
                return Err(poller.timed_out(&format!(
                    "merge operation {} of pull request #{number}{waiting}",
                    outcome.id
                )));
            }
            let path = self.repo_path(&format!(
                "/pulls/{number}/merge/{}",
                encode_segment(&outcome.id)
            ));
            outcome = self.http.get_json(&path, &[]).await?;
        }
    }

    async fn delete_branch_ref(&self, branch: &str) -> Result<()> {
        let tip = self.branch_tip(branch).await?;
        let repo = self.repo_detail().await?;
        let body = json!({
            "ref": branch_ref(branch),
            "expectedOid": tip,
            "expectedVersion": repo.version,
        });
        let status: CafePushStatus = self
            .http
            .post_json(&self.repo_path("/refs/deletions/"), &body)
            .await?;
        self.wait_push("refs/deletions", status).await?;
        Ok(())
    }

    /// Commit author for server-side changesets. GitCafe needs an explicit name and email and does
    /// not derive them from the credential; like the `cafe` CLI, they come from
    /// `GIT_AUTHOR_NAME` / `GIT_AUTHOR_EMAIL`, else from `git config user.name` / `user.email`.
    async fn commit_author(&self) -> Result<&(String, String)> {
        self.author
            .get_or_try_init(|| async {
                tokio::task::spawn_blocking(|| {
                    resolve_commit_author(|var| std::env::var(var).ok(), git_config_value)
                })
                .await
                .map_err(|e| {
                    Error::Validation(format!("resolving the commit author failed: {e}"))
                })?
            })
            .await
    }

    /// Commit one path edit to `branch` from its exact current tip (`POST /changesets/`).
    async fn commit_edit(&self, branch: &str, message: &str, edit: Value) -> Result<()> {
        let (name, email) = self.commit_author().await?.clone();
        let tip = self.branch_tip(branch).await?;
        let body = json!({
            "requestKey": request_key(),
            "ref": branch_ref(branch),
            "expectedOid": tip,
            "edits": [edit],
            "message": message,
            "author": { "name": name, "email": email },
        });
        let status: CafePushStatus = self
            .http
            .post_json(&self.repo_path("/changesets/"), &body)
            .await?;
        self.wait_push("changesets", status).await?;
        Ok(())
    }

    async fn issue_comment_version(&self, number: u64, comment_id: &str) -> Result<u64> {
        let found: Vec<CafeIssueComment> = paginate(
            &self.http,
            &self.repo_path(&format!("/issues/{number}/comments/")),
            &[],
            100,
            Some(1),
            |c: &CafeIssueComment| c.id == comment_id,
        )
        .await?;
        found.first().map(|c| c.version).ok_or_else(|| {
            Error::NotFound(format!(
                "comment '{comment_id}' on issue #{number} not found"
            ))
        })
    }

    async fn pull_comment_detail(&self, number: u64, comment_id: &str) -> Result<CafePullComment> {
        let path = self.repo_path(&format!(
            "/pulls/{number}/comments/{}/detail",
            encode_segment(comment_id)
        ));
        self.http.get_json(&path, &[]).await
    }

    /// Reaction groups for an issue (`is_pr == false`) or pull request, filtered by subject.
    async fn reaction_groups(
        &self,
        number: u64,
        is_pr: bool,
        subject_kind: &str,
        subject_id: Option<&str>,
    ) -> Result<Vec<CafeReactionGroup>> {
        let base = if is_pr { "pulls" } else { "issues" };
        paginate(
            &self.http,
            &self.repo_path(&format!("/{base}/{number}/reactions/")),
            &[],
            100,
            None,
            |g: &CafeReactionGroup| {
                g.subject.kind == subject_kind && subject_id.is_none_or(|id| g.subject.id == id)
            },
        )
        .await
    }

    async fn subject_id(&self, number: u64, is_pr: bool) -> Result<String> {
        Ok(if is_pr {
            self.raw_pull(number).await?.id
        } else {
            self.raw_issue(number).await?.id
        })
    }

    async fn add_reaction(
        &self,
        number: u64,
        is_pr: bool,
        subject_kind: &str,
        subject_id: String,
        content: &str,
    ) -> Result<Reaction> {
        let base = if is_pr { "pulls" } else { "issues" };
        let body = json!({
            "subject": { "kind": subject_kind, "id": subject_id },
            "emoji": { "kind": "unicode", "value": reaction_to_unicode(content) },
        });
        let raw: CafeReaction = self
            .http
            .post_json(
                &self.repo_path(&format!("/{base}/{number}/reactions/")),
                &body,
            )
            .await?;
        Ok(Reaction {
            id: Some(raw.id),
            content: raw.emoji.content(),
            user: None,
            created_at: raw.created_at,
        })
    }

    /// Remove the viewer's reaction: `reaction` is a reaction shortcode / emoji (resolved to the
    /// viewer's reaction id) or a GitCafe reaction id.
    async fn remove_reaction(
        &self,
        number: u64,
        is_pr: bool,
        subject_kind: &str,
        subject_id: Option<String>,
        reaction: &str,
    ) -> Result<()> {
        let base = if is_pr { "pulls" } else { "issues" };
        let subject_id = match subject_id {
            Some(id) => id,
            None => self.subject_id(number, is_pr).await?,
        };
        let groups = self
            .reaction_groups(number, is_pr, subject_kind, Some(&subject_id))
            .await?;
        let wanted = normalize_reaction_content(reaction);
        let reaction_id = match groups
            .iter()
            .find(|g| g.emoji.content() == wanted || g.emoji.value.as_deref() == Some(reaction))
        {
            Some(group) => group.viewer_reaction_id.clone().ok_or_else(|| {
                Error::NotFound(format!(
                    "no '{reaction}' reaction by the current user on #{number}"
                ))
            })?,
            None => reaction.to_string(),
        };
        let path = self.repo_path(&format!(
            "/{base}/{number}/reactions/{}",
            encode_segment(&reaction_id)
        ));
        self.http.delete(&path).await
    }

    /// All changed files of a pull request plus their hunks (batched `diff-files`).
    async fn pr_files_with_patches(
        &self,
        number: u64,
    ) -> Result<(Vec<CafeChangedFile>, HashMap<String, CafePatchedFile>)> {
        let path = self.repo_path(&format!("/pulls/{number}/changes"));
        let mut files = Vec::new();
        let mut version = None;
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        loop {
            let mut q = vec![("limit", "500".to_string())];
            if let Some(ref c) = cursor {
                q.push(("after", c.clone()));
            }
            let page: CafePullChanges = self.http.get_json(&path, &q).await?;
            version.get_or_insert(page.version);
            files.extend(page.items);
            match page.next {
                Some(n) if !n.is_empty() => {
                    if !seen.insert(n.clone()) {
                        return Err(Error::Validation(format!(
                            "GitCafe returned a repeated pagination cursor for '{path}'"
                        )));
                    }
                    cursor = Some(n);
                }
                _ => break,
            }
        }
        let mut patches = HashMap::new();
        let wanted: Vec<String> = files
            .iter()
            .filter(|f| !f.binary)
            .map(|f| f.path.clone())
            .collect();
        let diff_path = self.repo_path(&format!("/pulls/{number}/diff-files"));
        for batch in wanted.chunks(PATCH_BATCH) {
            let body = json!({ "paths": batch, "expectedVersion": version.unwrap_or(0) });
            let resp: CafePatchedFiles = self.http.post_json(&diff_path, &body).await?;
            for f in resp.items {
                patches.insert(f.path.clone(), f);
            }
        }
        Ok((files, patches))
    }

    async fn list_runs(&self, opts: &ListWorkflowRunsOpts) -> Result<Vec<CafeRun>> {
        let mut query = Vec::new();
        if let Some(ref b) = opts.branch {
            query.push(("branch", b.clone()));
        }
        let mut conclusion_filter = None;
        if let Some(ref s) = opts.status {
            match s.as_str() {
                "queued" | "running" | "completed" => query.push(("status", s.clone())),
                "in_progress" => query.push(("status", "running".to_string())),
                other => conclusion_filter = Some(other.to_string()),
            }
        }
        let workflow = opts.workflow_id.clone();
        paginate(
            &self.http,
            &self.repo_path("/actions/runs"),
            &query,
            100,
            opts.limit,
            |r: &CafeRun| {
                workflow
                    .as_deref()
                    .is_none_or(|w| r.workflow_path == w || r.workflow_name == w)
                    && conclusion_filter
                        .as_deref()
                        .is_none_or(|c| r.conclusion.as_deref() == Some(c))
            },
        )
        .await
    }
}

/// A comment on lines of the diff of `commit`.
fn line_comment(comment: &ReviewLineComment, commit: &str) -> Value {
    let side = if comment.is_old_side() {
        "left"
    } else {
        "right"
    };
    let mut body = json!({
        "body": comment.body,
        "path": comment.path,
        "line": comment.line,
        "side": side,
        "commitOid": commit,
    });
    if let Some(start) = comment.range_start() {
        body["startLine"] = json!(start);
        body["startSide"] = json!(side);
    }
    body
}

impl GitCafeRepository {
    /// Submit `review` (the body of a review without draft) together with line comments.
    async fn submit_draft(
        &self,
        number: u64,
        mut review: Value,
        req: &SubmitReview,
    ) -> Result<CafeReviewReceipt> {
        let comments = &req.comments;
        let pull = self.repo_path(&format!("/pulls/{number}"));
        let at = format!("{pull}/review-draft/");
        let changes: CafePullBase = self
            .http
            .get_json(&format!("{pull}/changes"), &[("limit", "1".to_string())])
            .await?;
        let mut written = Written::of(comments);
        // `expected: null`: only when there is no draft yet.
        let created: Result<CafeDraftVersion> = self
            .http
            .put_json(
                &at,
                &json!({
                    "expected": null,
                    "verdict": review["verdict"],
                    // Required, and null without a text.
                    "body": review["body"],
                    "commitOid": review["commitOid"],
                    "baseOid": changes.base_oid,
                    "expectedPullVersion": review["expectedVersion"],
                }),
            )
            .await;
        let mut draft = match created {
            Ok(draft) => draft,
            Err(e) => {
                let refused = matches!(e, Error::Validation(_));
                if !refused && !is_ambiguous(&e) {
                    return Err(e);
                }
                let existing: Result<CafeDraft> = self.http.get_json(&at, &[]).await;
                return Err(match existing {
                    Ok(CafeDraft { draft: Some(_) }) if refused => Error::Validation(format!(
                        "you have an unfinished review of pull request #{number}, and GitCafe \
                         keeps only one; submit or discard it first"
                    )),
                    // Whether this call made it is not known, so it stays.
                    Ok(CafeDraft { draft: Some(draft) }) => {
                        written.draft_review = Some(draft.id);
                        written.fail(e)
                    }
                    _ => e,
                });
            }
        };
        let commit = review["commitOid"].as_str().unwrap_or_default().to_string();
        let mut added_ids = Vec::new();
        let mut result = Ok(());
        for comment in comments {
            let mut body = line_comment(comment, &commit);
            body["expected"] = json!(draft);
            let added: Result<CafeDraftComment> =
                self.http.post_json(&format!("{at}comments"), &body).await;
            match added {
                Ok(added) => {
                    draft = added.draft;
                    added_ids.push(added.comment.id);
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        // Whether the review may have been submitted: one answer that got lost is enough.
        let mut lost = false;
        let error = match result {
            Err(e) => {
                written.unknown = usize::from(is_ambiguous(&e));
                e
            }
            Ok(()) => {
                review["draft"] = json!(draft);
                let path = format!("{pull}/reviews");
                let mut sent = self.http.post_json(&path, &review).await;
                // The same `requestId` again returns the receipt of a review that was submitted
                // although its answer got lost.
                if sent.as_ref().is_err_and(is_ambiguous) {
                    lost = true;
                    sent = self.http.post_json(&path, &review).await;
                }
                match sent {
                    Ok(receipt) => return Ok(receipt),
                    Err(e) => e,
                }
            }
        };
        let discarded = self.discard_draft(&at, draft).await;
        match discarded {
            // The draft was still there, or somebody else discarded it: nobody has seen anything.
            Ok(deleted) if deleted || !lost => written.unknown = 0,
            _ if lost => {
                written.unknown = comments.len();
                written.unanswered(!req.body.is_empty(), req.event);
            }
            _ => written.drafts = added_ids,
        }
        written.draft_review = discarded.err();
        Err(written.fail(error))
    }

    /// Discard the caller's review draft. `false` when it is gone already, its id when it stays.
    async fn discard_draft(
        &self,
        at: &str,
        draft: CafeDraftVersion,
    ) -> std::result::Result<bool, String> {
        let discard = async |draft: &CafeDraftVersion| {
            let body = json!({ "expected": draft });
            self.http.delete_with_body(at, Some(&body)).await
        };
        let mut result = discard(&draft).await;
        // A comment whose answer got lost made a newer version.
        if matches!(result, Err(Error::Validation(_))) {
            let now: Result<CafeDraft> = self.http.get_json(at, &[]).await;
            result = match now {
                Ok(CafeDraft { draft: Some(now) }) if now.id == draft.id => discard(&now).await,
                Ok(_) => return Ok(false),
                Err(e) => Err(e),
            };
        }
        match result {
            Ok(()) => Ok(true),
            Err(Error::NotFound(_)) => Ok(false),
            Err(_) => Err(draft.id),
        }
    }
}

#[async_trait]
impl ForgeRepository for GitCafeRepository {
    fn forge(&self) -> ForgeKind {
        ForgeKind::GitCafe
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
            languages: false,
            diff_to_pr: cfg!(feature = "diff"),
        }
    }

    async fn get_info(&self) -> Result<RepoInfo> {
        let raw = self.repo_detail().await?;
        // The repository record has no counters; the issue page reports a total.
        let open_issues = self
            .http
            .get_json::<Page<Value>>(
                &self.repo_path("/issues/"),
                &[("statuses", "open".to_string()), ("limit", "1".to_string())],
            )
            .await
            .ok()
            .and_then(|p| p.total)
            .unwrap_or(0);
        Ok(raw.into_model(self.web(), open_issues))
    }

    async fn get_owner_user(&self) -> Result<User> {
        let path = format!("/explore/owners/{}", encode_segment(&self.repo_ref.owner));
        let raw: CafeProfile = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model(self.web()))
    }

    async fn get_languages(&self) -> Result<LanguageStats> {
        Err(not_supported("languages"))
    }

    async fn get_contributors(&self, _opts: &ListContributorsOpts) -> Result<Vec<User>> {
        Err(not_supported("contributors"))
    }

    async fn get_rate_limit(&self) -> Result<Option<RateLimit>> {
        Ok(self.http.last_rate_limit())
    }

    async fn get_commit_status(&self, git_ref: &str) -> Result<CommitStatus> {
        let sha = self.resolve_commit(git_ref).await?;
        let path = self.repo_path(&format!("/commits/{sha}/checks"));
        let mut checks = Vec::new();
        let mut unstarted = Vec::new();
        let mut summary_state = None;
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        loop {
            let mut q = vec![("limit", "100".to_string())];
            if let Some(ref c) = cursor {
                q.push(("after", c.clone()));
            }
            let page: CafeChecksPage = self.http.get_json(&path, &q).await?;
            if summary_state.is_none() {
                summary_state = page.summary.map(|s| s.state);
                unstarted = page.unstarted;
            }
            checks.extend(page.items.into_iter().map(CafeCheck::into_model));
            match page.next {
                Some(n) if !n.is_empty() => {
                    if !seen.insert(n.clone()) {
                        return Err(Error::Validation(format!(
                            "GitCafe returned a repeated pagination cursor for '{path}'"
                        )));
                    }
                    cursor = Some(n);
                }
                _ => break,
            }
        }
        let unstarted: Vec<_> = unstarted
            .into_iter()
            .map(CafeCheck::into_unstarted_model)
            .collect();
        let any = |state| unstarted.iter().any(|c| c.state == state);
        // The summary counts no unstarted runs: a commit with one is not green yet.
        let state = match summary_state.as_deref() {
            Some("failure") => CommitStatusState::Failure,
            _ if any(CommitStatusState::Failure) => CommitStatusState::Failure,
            Some("pending") => CommitStatusState::Pending,
            _ if any(CommitStatusState::Pending) => CommitStatusState::Pending,
            Some("success") => CommitStatusState::Success,
            _ => CommitStatusState::Unknown,
        };
        checks.extend(unstarted);
        Ok(CommitStatus { sha, state, checks })
    }

    async fn get_branch(&self, name: &str) -> Result<Branch> {
        self.find_ref("branches", name)
            .await?
            .map(CafeRef::into_branch)
            .ok_or_else(|| Error::NotFound(format!("branch '{name}' not found")))
    }

    async fn list_branches(&self) -> Result<Vec<Branch>> {
        let raw: Vec<CafeRef> = paginate(
            &self.http,
            &self.repo_path("/refs"),
            &[("kind", "branches".to_string())],
            200,
            None,
            |_| true,
        )
        .await?;
        Ok(raw.into_iter().map(CafeRef::into_branch).collect())
    }

    async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch> {
        let oid = self.resolve_commit(base_commit).await?;
        let repo = self.repo_detail().await?;
        let body = json!({
            "requestKey": request_key(),
            "ref": branch_ref(name),
            "oid": oid,
            "expectedVersion": repo.version,
        });
        let status: CafePushStatus = self
            .http
            .post_json(&self.repo_path("/refs/creations/"), &body)
            .await?;
        let done = self.wait_push("refs/creations", status).await?;
        Ok(Branch {
            name: name.trim_start_matches("refs/heads/").to_string(),
            sha: done.after_oid().unwrap_or(oid),
            protected: false,
            default: false,
            last_commit_date: None,
            last_commit_message: None,
            last_commit_author: None,
        })
    }

    async fn compare_branches(&self, base: &str, head: &str) -> Result<CompareResult> {
        let path = self.repo_path("/compare");
        // `/compare` takes ref names (optionally pinned to oids), not bare commit ids.
        if is_oid(base) || is_oid(head) {
            return Err(Error::Validation(
                "GitCafe compares branches or tags, not commit ids".into(),
            ));
        }
        let base_ref = self.qualify_ref(base).await?;
        let head_ref = self.qualify_ref(head).await?;
        let mut files = Vec::new();
        let mut oids: Option<(String, String)> = None;
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        loop {
            let mut q = vec![
                ("base", base_ref.clone()),
                ("head", head_ref.clone()),
                ("limit", "500".to_string()),
            ];
            if let Some((ref b, ref h)) = oids {
                q.push(("baseOid", b.clone()));
                q.push(("headOid", h.clone()));
            }
            if let Some(ref c) = cursor {
                q.push(("after", c.clone()));
            }
            let page: CafeComparePage = self.http.get_json(&path, &q).await?;
            oids.get_or_insert((page.base, page.head));
            files.extend(page.items);
            match page.next {
                Some(n) if !n.is_empty() => {
                    if !seen.insert(n.clone()) {
                        return Err(Error::Validation(format!(
                            "GitCafe returned a repeated pagination cursor for '{path}'"
                        )));
                    }
                    cursor = Some(n);
                }
                _ => break,
            }
        }
        let (base_oid, head_oid) = oids.unwrap_or_default();
        let mut patches: HashMap<String, CafePatchedFile> = HashMap::new();
        let wanted: Vec<String> = files
            .iter()
            .filter(|f| !f.binary)
            .map(|f| f.path.clone())
            .collect();
        for batch in wanted.chunks(PATCH_BATCH) {
            let body = json!({
                "base": base_ref,
                "baseOid": base_oid,
                "head": head_ref,
                "headOid": head_oid,
                "paths": batch,
            });
            let resp: CafePatchedFiles = self
                .http
                .post_json(&self.repo_path("/compare/files"), &body)
                .await?;
            for f in resp.items {
                patches.insert(f.path.clone(), f);
            }
        }
        let files: Vec<DiffFile> = files
            .into_iter()
            .map(|f| {
                let patch = patches.get(&f.path).and_then(CafePatchedFile::patch_body);
                f.into_model(patch)
            })
            .collect();
        Ok(CompareResult {
            base: base.to_string(),
            head: head.to_string(),
            ahead_by: None,
            behind_by: None,
            commits: Vec::new(),
            total_additions: files.iter().map(|f| f.additions).sum(),
            total_deletions: files.iter().map(|f| f.deletions).sum(),
            files,
        })
    }

    async fn get_tag(&self, name: &str) -> Result<Tag> {
        self.find_ref("tags", name)
            .await?
            .map(|r| r.into_tag(self.web(), &self.repo_ref.owner, &self.repo_ref.name))
            .ok_or_else(|| Error::NotFound(format!("tag '{name}' not found")))
    }

    async fn list_tags(&self) -> Result<Vec<Tag>> {
        let raw: Vec<CafeRef> = paginate(
            &self.http,
            &self.repo_path("/refs"),
            &[("kind", "tags".to_string())],
            200,
            None,
            |_| true,
        )
        .await?;
        Ok(raw
            .into_iter()
            .map(|r| r.into_tag(self.web(), &self.repo_ref.owner, &self.repo_ref.name))
            .collect())
    }

    async fn get_commit(&self, sha: &str) -> Result<Commit> {
        let raw: CafeCommit = self
            .http
            .get_json(&self.repo_path("/commit"), &[self.rev_query(sha).await?])
            .await?;
        Ok(self.commit_model(raw))
    }

    async fn list_commits(&self, opts: &ListCommitsOpts) -> Result<Vec<Commit>> {
        if opts.path.is_some() {
            return Err(not_supported("list_commits path filter"));
        }
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(ref branch) = opts.branch {
            query.push(self.rev_query(branch).await?);
        }
        let author = opts.author.as_ref().map(|a| a.to_ascii_lowercase());
        let raw: Vec<CafeCommit> = paginate(
            &self.http,
            &self.repo_path("/commits"),
            &query,
            200,
            opts.limit,
            |c: &CafeCommit| {
                let when = c
                    .author
                    .as_ref()
                    .and_then(|a| unix_to_datetime(a.timestamp))
                    .or_else(|| unix_to_datetime(c.time));
                if let (Some(since), Some(w)) = (opts.since, when)
                    && w < since
                {
                    return false;
                }
                if let (Some(until), Some(w)) = (opts.until, when)
                    && w > until
                {
                    return false;
                }
                author.as_deref().is_none_or(|needle| {
                    c.author.as_ref().is_some_and(|a| {
                        a.name.to_ascii_lowercase().contains(needle)
                            || a.email.to_ascii_lowercase().contains(needle)
                    })
                })
            },
        )
        .await?;
        Ok(raw.into_iter().map(|c| self.commit_model(c)).collect())
    }

    async fn search_commits(&self, query: &str, opts: &SearchCommitsOpts) -> Result<Vec<Commit>> {
        if opts.path.is_some() {
            return Err(not_supported("search_commits path filter"));
        }
        let mut q: Vec<(&str, String)> = Vec::new();
        if let Some(ref branch) = opts.branch {
            q.push(self.rev_query(branch).await?);
        }
        let needle = query.to_lowercase();
        let raw: Vec<CafeCommit> = paginate(
            &self.http,
            &self.repo_path("/commits"),
            &q,
            200,
            opts.limit,
            |c: &CafeCommit| c.message.to_lowercase().contains(&needle),
        )
        .await?;
        Ok(raw.into_iter().map(|c| self.commit_model(c)).collect())
    }

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        let clean = path.trim_matches('/');
        let mut query = vec![("path", clean.to_string())];
        if let Some(r) = git_ref {
            query.push(self.rev_query(r).await?);
        }
        match self
            .http
            .get_json::<CafeBlob>(&self.repo_path("/blob"), &query)
            .await
        {
            Ok(blob) => {
                let bytes = match blob.content {
                    Some(text) if !blob.binary => text.into_bytes(),
                    _ => self.http.get_bytes(&self.repo_path("/raw"), &query).await?,
                };
                Ok(FileContent {
                    path: blob.path,
                    sha: Some(blob.oid),
                    size: blob.size,
                    bytes,
                })
            }
            // `/blob` serves files up to 1 MiB; stream larger ones from `/raw` (no blob id).
            Err(Error::Validation(ref message)) if message.starts_with("HTTP 413") => {
                let bytes = self.http.get_bytes(&self.repo_path("/raw"), &query).await?;
                Ok(FileContent {
                    path: clean.to_string(),
                    sha: None,
                    size: bytes.len() as u64,
                    bytes,
                })
            }
            Err(e) => Err(e),
        }
    }

    async fn list_tree(
        &self,
        path: &str,
        git_ref: Option<&str>,
        recursive: bool,
    ) -> Result<Vec<FileEntry>> {
        let tree_path = self.repo_path("/tree");
        let mut pinned: Option<(&'static str, String)> = match git_ref {
            Some(r) => Some(self.rev_query(r).await?),
            None => None,
        };
        let mut entries = Vec::new();
        let mut dirs: VecDeque<String> = VecDeque::from([path.trim_matches('/').to_string()]);
        while let Some(dir) = dirs.pop_front() {
            let mut cursor: Option<String> = None;
            let mut seen = HashSet::new();
            loop {
                let mut q = vec![("limit", "200".to_string())];
                if !dir.is_empty() {
                    q.push(("path", dir.clone()));
                }
                if let Some(ref p) = pinned {
                    q.push(p.clone());
                }
                if let Some(ref c) = cursor {
                    q.push(("after", c.clone()));
                }
                let page: CafeTreePage = self.http.get_json(&tree_path, &q).await?;
                // Pin later requests to the resolved commit so a moving branch stays consistent.
                if pinned.as_ref().is_none_or(|(k, _)| *k == "ref") {
                    pinned = Some(("oid", page.oid.clone()));
                }
                for item in page.items {
                    let entry = item.into_model();
                    if recursive && entry.kind == FileKind::Dir {
                        dirs.push_back(entry.path.clone());
                    }
                    entries.push(entry);
                }
                match page.next {
                    Some(n) if !n.is_empty() => {
                        if !seen.insert(n.clone()) {
                            return Err(Error::Validation(format!(
                                "GitCafe returned a repeated pagination cursor for '{tree_path}'"
                            )));
                        }
                        cursor = Some(n);
                    }
                    _ => break,
                }
            }
        }
        Ok(entries)
    }

    async fn search_code(
        &self,
        query: &str,
        opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>> {
        if opts.limit == Some(0) {
            return Ok(Vec::new());
        }
        let max = opts.limit.unwrap_or(100).clamp(1, 1000);
        let ext = opts
            .extension
            .as_deref()
            .map(|e| e.trim().trim_start_matches('.'))
            .filter(|e| !e.is_empty())
            .map(|e| format!(".{e}"));
        // When filtering by extension client-side, ask GitCafe for the maximum match window so
        // earlier non-matching files don't starve the requested `limit`.
        let server_max = if ext.is_some() { 1000 } else { max };
        let mut q = vec![
            ("pattern", query.to_string()),
            ("maxMatches", server_max.to_string()),
            ("contextLines", "0".to_string()),
        ];
        if let Some(ref r) = opts.git_ref {
            q.push(self.rev_query(r).await?);
        }
        if let Some(ref p) = opts.path {
            q.push(("path", p.trim_matches('/').to_string()));
        }
        let raw: CafeSearch = self.http.get_json(&self.repo_path("/search"), &q).await?;
        let commit = raw.commit;
        let blob_ref = commit
            .clone()
            .or_else(|| opts.git_ref.clone())
            .unwrap_or_else(|| "HEAD".to_string());
        Ok(raw
            .matches
            .into_iter()
            .filter(|m| ext.as_deref().is_none_or(|e| m.path.ends_with(e)))
            .take(max)
            .map(|m| CodeSearchResult {
                name: m.path.rsplit('/').next().unwrap_or(&m.path).to_string(),
                url: Some(format!(
                    "{}/blob/{blob_ref}/{}#L{}",
                    self.repo_url(),
                    m.path,
                    m.line_number
                )),
                sha: None,
                git_ref: commit.clone(),
                line: Some(m.line_number),
                snippet: Some(m.line),
                path: m.path,
            })
            .collect())
    }

    async fn get_issue(&self, number: u64) -> Result<Issue> {
        Ok(self.issue_model(self.raw_issue(number).await?))
    }

    async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        let mut query = Vec::new();
        match opts.state {
            IssueStateFilter::Open => query.push(("statuses", "open".to_string())),
            IssueStateFilter::Closed => query.push(("statuses", "closed".to_string())),
            IssueStateFilter::All => {}
        }
        let raw: Vec<CafeIssue> = paginate(
            &self.http,
            &self.repo_path("/issues/"),
            &query,
            100,
            opts.limit,
            |i: &CafeIssue| {
                opts.labels
                    .iter()
                    .all(|wanted| i.labels.iter().any(|l| l.name.eq_ignore_ascii_case(wanted)))
            },
        )
        .await?;
        Ok(raw.into_iter().map(|i| self.issue_model(i)).collect())
    }

    async fn search_issues(&self, query: &str, opts: &SearchIssuesOpts) -> Result<Vec<Issue>> {
        let mut q = vec![("q", query.to_string())];
        match opts.state {
            Some(IssueStateFilter::Open) => q.push(("statuses", "open".to_string())),
            Some(IssueStateFilter::Closed) => q.push(("statuses", "closed".to_string())),
            Some(IssueStateFilter::All) | None => {}
        }
        let raw: Vec<CafeIssue> = paginate(
            &self.http,
            &self.repo_path("/issues/"),
            &q,
            100,
            opts.limit,
            |i: &CafeIssue| {
                opts.labels
                    .iter()
                    .all(|wanted| i.labels.iter().any(|l| l.name.eq_ignore_ascii_case(wanted)))
            },
        )
        .await?;
        Ok(raw.into_iter().map(|i| self.issue_model(i)).collect())
    }

    async fn create_issue(&self, req: &CreateIssue) -> Result<Issue> {
        let label_ids = self.label_ids(&req.labels).await?;
        let assignee_ids = self.actor_ids(&req.assignees).await?;
        let mut body = json!({ "title": req.title, "description": req.body });
        if !label_ids.is_empty() {
            body["labelIds"] = json!(label_ids);
        }
        if !assignee_ids.is_empty() {
            body["assigneeIds"] = json!(assignee_ids);
        }
        let created: CafeIssue = self
            .http
            .post_json(&self.repo_path("/issues/"), &body)
            .await?;
        // The create receipt (`Issue`) omits labels and assignees; read the full record.
        self.get_issue(created.number).await
    }

    async fn update_issue(&self, number: u64, req: &UpdateIssue) -> Result<Issue> {
        let mut current = self.raw_issue(number).await?;
        let mut version = current.version;
        // Before the first change: a name that is not there must not leave half of them.
        let label_ids = match req.labels {
            Some(ref labels) => Some(self.label_ids(labels).await?),
            None => None,
        };
        let actor_ids = match req.assignees {
            Some(ref assignees) => Some(self.actor_ids(assignees).await?),
            None => None,
        };
        let issue_path = self.repo_path(&format!("/issues/{number}"));

        if req.title.is_some() || req.body.is_some() {
            let mut body = json!({ "expectedVersion": version });
            if let Some(ref t) = req.title {
                body["title"] = json!(t);
            }
            if let Some(ref b) = req.body {
                body["description"] = json!(b);
            }
            current = self.http.patch_json(&issue_path, &body).await?;
            version = current.version;
        }

        if let Some(state) = req.state
            && issue_state(&current.state_type) != state
        {
            let action = match state {
                IssueState::Closed => "close",
                IssueState::Open => "reopen",
            };
            current = self
                .http
                .post_json(
                    &format!("{issue_path}/{action}"),
                    &json!({ "expectedVersion": version }),
                )
                .await?;
            version = current.version;
        }

        if let Some(ids) = label_ids {
            let receipt: CafeVersionReceipt = self
                .http
                .put_json(
                    &format!("{issue_path}/labels"),
                    &json!({ "expectedVersion": version, "labelIds": ids }),
                )
                .await?;
            version = receipt.version;
        }

        if let Some(ids) = actor_ids {
            let _receipt: CafeVersionReceipt = self
                .http
                .put_json(
                    &format!("{issue_path}/assignees"),
                    &json!({ "expectedVersion": version, "actorIds": ids }),
                )
                .await?;
        }

        self.get_issue(number).await
    }

    async fn list_issue_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let raw: Vec<CafeIssueComment> = paginate(
            &self.http,
            &self.repo_path(&format!("/issues/{number}/comments/")),
            &[],
            100,
            None,
            |_| true,
        )
        .await?;
        Ok(raw
            .into_iter()
            .map(|c| self.issue_comment_model(number, c))
            .collect())
    }

    async fn add_issue_comment(&self, number: u64, body: &str) -> Result<Comment> {
        let raw: CafeIssueComment = self
            .http
            .post_json(
                &self.repo_path(&format!("/issues/{number}/comments/")),
                &json!({ "body": body }),
            )
            .await?;
        Ok(self.issue_comment_model(number, raw))
    }

    async fn update_issue_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let version = self.issue_comment_version(number, comment_id).await?;
        let path = self.repo_path(&format!(
            "/issues/{number}/comments/{}",
            encode_segment(comment_id)
        ));
        let raw: CafeIssueComment = self
            .http
            .patch_json(&path, &json!({ "body": body, "expectedVersion": version }))
            .await?;
        Ok(self.issue_comment_model(number, raw))
    }

    async fn delete_issue_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        let version = self.issue_comment_version(number, comment_id).await?;
        let path = self.repo_path(&format!(
            "/issues/{number}/comments/{}",
            encode_segment(comment_id)
        ));
        self.http
            .delete_with_body(&path, Some(&json!({ "expectedVersion": version })))
            .await
    }

    async fn list_issue_reactions(&self, number: u64) -> Result<Vec<Reaction>> {
        let groups = self.reaction_groups(number, false, "issue", None).await?;
        Ok(groups
            .into_iter()
            .flat_map(|g| g.into_models(self.web()))
            .collect())
    }

    async fn add_issue_reaction(&self, number: u64, content: &str) -> Result<Reaction> {
        let id = self.subject_id(number, false).await?;
        self.add_reaction(number, false, "issue", id, content).await
    }

    async fn remove_issue_reaction(&self, number: u64, reaction: &str) -> Result<()> {
        self.remove_reaction(number, false, "issue", None, reaction)
            .await
    }

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        Ok(self.pull_model(&self.raw_pull(number).await?))
    }

    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>> {
        let mut query = Vec::new();
        if opts.state == PullRequestStateFilter::Open {
            query.push(("state", "open".to_string()));
        }
        let raw: Vec<CafePull> = paginate(
            &self.http,
            &self.repo_path("/pulls/"),
            &query,
            100,
            opts.limit,
            |p: &CafePull| {
                let state_ok = match opts.state {
                    PullRequestStateFilter::Open => p.state == "open",
                    PullRequestStateFilter::Closed => p.state == "closed" || p.state == "merged",
                    PullRequestStateFilter::All => true,
                };
                state_ok
                    && opts
                        .head_branch
                        .as_deref()
                        .is_none_or(|b| p.source_branch == b)
            },
        )
        .await?;
        Ok(raw.iter().map(|p| self.pull_model(p)).collect())
    }

    async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest> {
        // `owner/repo:branch` opens a cross-fork pull request from another repository.
        let (source_repo_id, source) = match req.head_branch.split_once(':') {
            Some((repo_spec, branch)) if repo_spec.contains('/') => {
                let (o, r) = repo_spec.split_once('/').unwrap_or((repo_spec, ""));
                let path = format!("/repos/{}/{}/", encode_segment(o), encode_segment(r));
                let fork: CafeRepo = self.http.get_json(&path, &[]).await?;
                (fork.id, branch.to_string())
            }
            _ => (self.repo_detail().await?.id, req.head_branch.clone()),
        };
        let body = json!({
            "repo": source_repo_id,
            "source": source,
            "target": req.base_branch,
            "title": req.title,
            "description": req.body,
        });
        let mut pull: CafePull = self
            .http
            .post_json(&self.repo_path("/pulls/"), &body)
            .await?;
        if req.draft && !pull.draft {
            pull = self
                .http
                .post_json(
                    &self.repo_path(&format!("/pulls/{}/draft", pull.number)),
                    &json!({ "expectedVersion": pull.version }),
                )
                .await?;
        }
        Ok(self.pull_model(&pull))
    }

    async fn update_pull_request(
        &self,
        number: u64,
        req: &UpdatePullRequest,
    ) -> Result<PullRequest> {
        let mut pull = self.raw_pull(number).await?;
        let pr_path = self.repo_path(&format!("/pulls/{number}"));
        if req.title.is_some() || req.body.is_some() || req.base_branch.is_some() {
            let mut body = json!({ "expectedVersion": pull.version });
            if let Some(ref t) = req.title {
                body["title"] = json!(t);
            }
            if let Some(ref b) = req.body {
                body["description"] = json!(b);
            }
            if let Some(ref base) = req.base_branch {
                body["targetBranch"] = json!(base);
            }
            pull = self.http.patch_json(&pr_path, &body).await?;
        }
        if let Some(state) = req.state {
            let action = match (state, pull.state.as_str()) {
                (IssueState::Closed, "open") => Some("close"),
                (IssueState::Open, "closed") => Some("reopen"),
                _ => None,
            };
            if let Some(action) = action {
                pull = self
                    .http
                    .post_json(
                        &format!("{pr_path}/{action}"),
                        &json!({ "expectedVersion": pull.version }),
                    )
                    .await?;
            }
        }
        Ok(self.pull_model(&pull))
    }

    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        let (files, patches) = self.pr_files_with_patches(number).await?;
        Ok(files
            .into_iter()
            .map(|f| {
                let patch = patches.get(&f.path).and_then(CafePatchedFile::patch_body);
                f.into_model(patch)
            })
            .collect())
    }

    async fn get_pr_diff(&self, number: u64) -> Result<String> {
        let (files, patches) = self.pr_files_with_patches(number).await?;
        let mut out = String::new();
        for f in files {
            let rendered = match patches.get(&f.path) {
                Some(p) => p.unified_diff(),
                None => CafePatchedFile {
                    path: f.path,
                    old_path: None,
                    status: f.status,
                    binary: f.binary,
                    too_large: f.too_large,
                    hunks_omitted: false,
                    hunks: Vec::new(),
                }
                .unified_diff(),
            };
            out.push_str(&rendered);
        }
        Ok(out)
    }

    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let raw: Vec<CafePullComment> = paginate(
            &self.http,
            &self.repo_path(&format!("/pulls/{number}/comments/")),
            &[("filter", "general".to_string())],
            100,
            None,
            |c: &CafePullComment| c.deleted_at.is_none(),
        )
        .await?;
        Ok(raw
            .into_iter()
            .map(|c| self.pull_comment_model(number, c))
            .collect())
    }

    async fn add_pr_comment(&self, number: u64, body: &str) -> Result<Comment> {
        let raw: CafePullComment = self
            .http
            .post_json(
                &self.repo_path(&format!("/pulls/{number}/comments/")),
                &json!({ "body": body }),
            )
            .await?;
        Ok(self.pull_comment_model(number, raw))
    }

    async fn update_pr_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let detail = self.pull_comment_detail(number, comment_id).await?;
        let path = self.repo_path(&format!(
            "/pulls/{number}/comments/{}",
            encode_segment(comment_id)
        ));
        let raw: CafePullComment = self
            .http
            .patch_json(
                &path,
                &json!({ "body": body, "expectedVersion": detail.version }),
            )
            .await?;
        Ok(self.pull_comment_model(number, raw))
    }

    async fn delete_pr_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        let detail = self.pull_comment_detail(number, comment_id).await?;
        let path = self.repo_path(&format!(
            "/pulls/{number}/comments/{}",
            encode_segment(comment_id)
        ));
        self.http
            .delete_with_body(&path, Some(&json!({ "expectedVersion": detail.version })))
            .await
    }

    async fn list_comment_reactions(
        &self,
        number: u64,
        comment_id: &str,
        is_pr: bool,
    ) -> Result<Vec<Reaction>> {
        let kind = if is_pr {
            "pull_request_comment"
        } else {
            "issue_comment"
        };
        let groups = self
            .reaction_groups(number, is_pr, kind, Some(comment_id))
            .await?;
        Ok(groups
            .into_iter()
            .flat_map(|g| g.into_models(self.web()))
            .collect())
    }

    async fn add_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        content: &str,
        is_pr: bool,
    ) -> Result<Reaction> {
        let kind = if is_pr {
            "pull_request_comment"
        } else {
            "issue_comment"
        };
        self.add_reaction(number, is_pr, kind, comment_id.to_string(), content)
            .await
    }

    async fn remove_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        reaction: &str,
        is_pr: bool,
    ) -> Result<()> {
        let kind = if is_pr {
            "pull_request_comment"
        } else {
            "issue_comment"
        };
        self.remove_reaction(number, is_pr, kind, Some(comment_id.to_string()), reaction)
            .await
    }

    async fn list_pr_reactions(&self, number: u64) -> Result<Vec<Reaction>> {
        let groups = self
            .reaction_groups(number, true, "pull_request", None)
            .await?;
        Ok(groups
            .into_iter()
            .flat_map(|g| g.into_models(self.web()))
            .collect())
    }

    async fn add_pr_reaction(&self, number: u64, content: &str) -> Result<Reaction> {
        let id = self.subject_id(number, true).await?;
        self.add_reaction(number, true, "pull_request", id, content)
            .await
    }

    async fn remove_pr_reaction(&self, number: u64, reaction: &str) -> Result<()> {
        self.remove_reaction(number, true, "pull_request", None, reaction)
            .await
    }

    async fn list_pr_review_threads(&self, number: u64) -> Result<Vec<ReviewThread>> {
        let raw: Vec<CafePullComment> = paginate(
            &self.http,
            &self.repo_path(&format!("/pulls/{number}/comments/")),
            &[("filter", "inline".to_string())],
            100,
            None,
            |c: &CafePullComment| c.deleted_at.is_none(),
        )
        .await?;
        let mut order: Vec<String> = Vec::new();
        let mut threads: HashMap<String, Vec<CafePullComment>> = HashMap::new();
        for c in raw {
            let key = c.thread_id.clone().unwrap_or_else(|| c.id.clone());
            if !threads.contains_key(&key) {
                order.push(key.clone());
            }
            threads.entry(key).or_default().push(c);
        }
        Ok(order
            .into_iter()
            .filter_map(|id| {
                let comments = threads.remove(&id)?;
                let root = comments
                    .iter()
                    .find(|c| c.id == id)
                    .or_else(|| comments.first())?;
                let path = root.path.clone();
                let line = root.line;
                let is_resolved = root.resolved_at.is_some();
                Some(ReviewThread {
                    id,
                    path,
                    line,
                    is_resolved,
                    is_outdated: false,
                    comments: comments
                        .into_iter()
                        .map(|c| self.pull_comment_model(number, c))
                        .collect(),
                })
            })
            .collect())
    }

    async fn reply_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let path = self.repo_path(&format!(
            "/pulls/{number}/comments/{}/replies",
            encode_segment(thread_id)
        ));
        let raw: CafePullComment = self.http.post_json(&path, &json!({ "body": body })).await?;
        Ok(self.pull_comment_model(number, raw))
    }

    async fn resolve_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        resolved: bool,
    ) -> Result<()> {
        let detail = self.pull_comment_detail(number, thread_id).await?;
        let action = if resolved { "resolve" } else { "unresolve" };
        let path = self.repo_path(&format!(
            "/pulls/{number}/comments/{}/{action}",
            encode_segment(thread_id)
        ));
        let _: Value = self
            .http
            .post_json(&path, &json!({ "expectedVersion": detail.version }))
            .await?;
        Ok(())
    }

    async fn add_pr_review_comment(&self, req: &CreatePullRequestReviewComment) -> Result<Comment> {
        let commit = if req.commit_id.trim().is_empty() {
            self.raw_pull(req.number)
                .await?
                .head_oid
                .ok_or_else(|| Error::Validation("pull request head is not observed yet".into()))?
        } else {
            req.commit_id.clone()
        };
        let body = line_comment(&req.line_comment(), &commit);
        let raw: CafePullComment = self
            .http
            .post_json(
                &self.repo_path(&format!("/pulls/{}/comments/", req.number)),
                &body,
            )
            .await?;
        Ok(self.pull_comment_model(req.number, raw))
    }

    /// Line comments are collected in a private review draft first, so that all of it is published
    /// at once or not at all.
    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        check_count(&req.comments, 100, ForgeKind::GitCafe)?;
        let pull = self.raw_pull(number).await?;
        let head = pull
            .head_oid
            .ok_or_else(|| Error::Validation("pull request head is not observed yet".into()))?;
        let pinned = req
            .expected_head_sha
            .as_deref()
            .map(|expected| confirm_head(expected, Some(&head), number))
            .transpose()?;
        let verdict = match req.event {
            ReviewEvent::Approve => "approve",
            ReviewEvent::RequestChanges => "request_changes",
            ReviewEvent::Comment => "comment",
        };
        let mut body = json!({
            "verdict": verdict,
            "commitOid": head,
            "expectedVersion": pull.version,
            "requestId": request_key(),
        });
        if !req.body.is_empty() {
            body["body"] = json!(req.body);
        }
        let receipt = if req.comments.is_empty() {
            self.http
                .post_json(&self.repo_path(&format!("/pulls/{number}/reviews")), &body)
                .await
        } else {
            self.submit_draft(number, body, req).await
        };
        let receipt: CafeReviewReceipt = explain_refusal(
            receipt,
            pinned.as_deref(),
            None,
            self.get_pr_head_sha(number),
        )
        .await?;
        Ok(Comment {
            url: Some(format!("{}/pull/{number}", self.repo_url())),
            id: receipt.id,
            body: req.body.clone(),
            author: receipt
                .author
                .map(|a| a.into_model(self.web()))
                .unwrap_or_else(|| user_stub(String::new())),
            created_at: Utc::now(),
            updated_at: None,
            reply_to: None,
        })
    }

    async fn merge_pull_request(&self, number: u64, req: &MergePullRequest) -> Result<()> {
        if req.commit_title.is_some() || req.commit_message.is_some() {
            return Err(not_supported("merge_pull_request commit title / message"));
        }
        let pull = self.raw_pull(number).await?;
        let head = pull
            .head_oid
            .clone()
            .ok_or_else(|| Error::Validation("pull request head is not observed yet".into()))?;
        let pinned = req
            .expected_head_sha
            .as_deref()
            .map(|expected| confirm_head(expected, Some(&head), number))
            .transpose()?;
        let base = if pull.merge_route.as_deref() == Some("provider") {
            pull.observed_base_oid
                .clone()
                .ok_or_else(|| Error::Validation("pull request base is not observed yet".into()))?
        } else {
            self.branch_tip(&pull.target_branch).await?
        };
        let strategy = match req.method {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        };
        let body = json!({
            "requestId": request_key(),
            "expectedVersion": pull.version,
            "headOid": head,
            "baseOid": base,
            "strategy": strategy,
        });
        let outcome: Result<CafeMergeOutcome> = self
            .http
            .post_json(&self.repo_path(&format!("/pulls/{number}/merge")), &body)
            .await;
        let outcome = explain_refusal(
            outcome,
            pinned.as_deref(),
            None,
            self.get_pr_head_sha(number),
        )
        .await?;
        self.wait_merge(number, outcome, pinned.as_deref()).await?;
        if req.delete_branch
            && !pull.is_cross_fork
            && pull.source_repo.as_ref().is_none_or(Value::is_null)
        {
            self.delete_branch_ref(&pull.source_branch).await?;
        }
        Ok(())
    }

    async fn get_release(&self, tag: &str) -> Result<Release> {
        let path = self.repo_path(&format!("/releases/tags/{}", encode_segment(tag)));
        let raw: CafeRelease = self.http.get_json(&path, &[]).await?;
        Ok(self.release_model(raw))
    }

    async fn get_latest_release(&self, opts: &GetLatestReleaseOpts) -> Result<Release> {
        if !opts.include_drafts && !opts.include_prereleases {
            let raw: CafeRelease = self
                .http
                .get_json(&self.repo_path("/releases/latest"), &[])
                .await?;
            return Ok(self.release_model(raw));
        }
        self.list_releases(&ListReleasesOpts {
            include_drafts: opts.include_drafts,
            include_prereleases: opts.include_prereleases,
            limit: Some(1),
        })
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| Error::NotFound("no matching release found".into()))
    }

    async fn list_releases(&self, opts: &ListReleasesOpts) -> Result<Vec<Release>> {
        let raw: Vec<CafeRelease> = paginate(
            &self.http,
            &self.repo_path("/releases"),
            &[],
            100,
            opts.limit,
            |r: &CafeRelease| {
                (opts.include_drafts || !r.draft) && (opts.include_prereleases || !r.prerelease)
            },
        )
        .await?;
        Ok(raw.into_iter().map(|r| self.release_model(r)).collect())
    }

    async fn create_release(&self, req: &CreateRelease) -> Result<Release> {
        let mut body = json!({
            "tagName": req.tag_name,
            "body": req.body,
            "draft": req.draft,
            "prerelease": req.prerelease,
        });
        if let Some(ref name) = req.name {
            body["name"] = json!(name);
        }
        if let Some(ref target) = req.target_commitish {
            body["targetCommitish"] = json!(target);
        }
        let raw: CafeRelease = self
            .http
            .post_json(&self.repo_path("/releases"), &body)
            .await?;
        Ok(self.release_model(raw))
    }

    async fn upload_release_asset(&self, req: &UploadReleaseAsset) -> Result<Asset> {
        let release_path =
            self.repo_path(&format!("/releases/tags/{}", encode_segment(&req.tag_name)));
        let release: CafeRelease = self.http.get_json(&release_path, &[]).await?;
        let digest = Sha256::digest(&req.bytes);
        let sha256: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let content_type = req
            .content_type
            .clone()
            .unwrap_or_else(|| "application/octet-stream".to_string());
        let mut body = json!({
            "name": req.name,
            "contentType": content_type,
            "size": req.bytes.len(),
            "sha256": sha256,
        });
        if let Some(ref label) = req.label {
            body["label"] = json!(label);
        }
        let assets_path =
            self.repo_path(&format!("/releases/{}/assets", encode_segment(&release.id)));
        let reserved: CafeAsset = self.http.post_json(&assets_path, &body).await?;
        let upload_path = format!("{assets_path}/{}", encode_segment(&reserved.id));
        let uploaded: CafeAsset = self
            .http
            .put_bytes(
                &upload_path,
                &[],
                "application/octet-stream",
                req.bytes.clone(),
            )
            .await?;
        Ok(uploaded.into_model(&self.repo_api_base()))
    }

    async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        Err(not_supported("list_workflows"))
    }

    async fn get_workflow(&self, _workflow_id: &str) -> Result<Workflow> {
        Err(not_supported("get_workflow"))
    }

    async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun> {
        let path = self.repo_path(&format!("/actions/runs/{}", encode_segment(run_id)));
        let raw: CafeRunDetail = self.http.get_json(&path, &[]).await?;
        Ok(raw
            .run
            .into_model(self.web(), &self.repo_ref.owner, &self.repo_ref.name))
    }

    async fn list_workflow_runs(&self, opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        let raw = self.list_runs(opts).await?;
        Ok(raw
            .into_iter()
            .map(|r| r.into_model(self.web(), &self.repo_ref.owner, &self.repo_ref.name))
            .collect())
    }

    async fn list_workflow_jobs(&self, run_id: &str) -> Result<Vec<WorkflowJob>> {
        let path = self.repo_path(&format!("/actions/runs/{}", encode_segment(run_id)));
        let raw: CafeRunDetail = self.http.get_json(&path, &[]).await?;
        let run_url = format!("{}/actions/runs/{}", self.repo_url(), raw.run.id);
        Ok(raw
            .jobs
            .into_iter()
            .map(|j| j.into_model(&raw.run.id, &run_url))
            .collect())
    }

    async fn get_job_logs(&self, job_id: &str) -> Result<String> {
        // The tail endpoint returns the newest records; `logs/page?before=<seq>` pages backwards
        // while `earlier` is set (a `from` without `to` is rejected by the server).
        const MAX_PAGES: usize = 1000;
        let job = encode_segment(job_id);
        let tail: CafeLogPage = self
            .http
            .get_json(
                &self.repo_path(&format!("/actions/jobs/{job}/logs")),
                &[("limit", "500".to_string())],
            )
            .await?;
        let page_path = self.repo_path(&format!("/actions/jobs/{job}/logs/page"));
        let mut earlier = tail.earlier;
        let mut floor = tail.chunks.first().map(|c| c.sequence);
        let mut pages = vec![tail.chunks];
        for _ in 0..MAX_PAGES {
            let Some(before) = floor.filter(|f| earlier && *f > 0) else {
                break;
            };
            let page: CafeLogPage = self
                .http
                .get_json(
                    &page_path,
                    &[("before", before.to_string()), ("limit", "500".to_string())],
                )
                .await?;
            let Some(first) = page.chunks.first().map(|c| c.sequence) else {
                break;
            };
            if first >= before {
                break;
            }
            earlier = page.earlier;
            floor = Some(first);
            pages.push(page.chunks);
        }
        let mut out = String::new();
        for chunk in pages.into_iter().rev().flatten() {
            if chunk.starts_line && !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&chunk.text);
        }
        Ok(out)
    }

    async fn dispatch_workflow(&self, req: &DispatchWorkflow) -> Result<DispatchedRun> {
        if !req.inputs.is_empty() {
            return Err(not_supported("dispatch_workflow inputs"));
        }
        let body = json!({
            "workflowPath": req.workflow_id,
            "ref": req.git_ref,
            "requestKey": request_key(),
        });
        let (_status, _headers, raw) = self
            .http
            .post_json_raw(&self.repo_path("/actions/dispatch"), &body)
            .await?;
        Ok(crate::providers::parse_dispatched_run(&raw, |val| {
            let run_id = val
                .get("runId")
                .or_else(|| val.pointer("/run/id"))
                .and_then(crate::providers::json_id_string);
            let url = run_id
                .as_deref()
                .map(|id| format!("{}/actions/runs/{id}", self.repo_url()));
            DispatchedRun { run_id, url }
        }))
    }

    async fn rerun_workflow_run(&self, run_id: &str, failed_only: bool) -> Result<()> {
        if failed_only {
            return Err(not_supported("rerun_workflow_run failed_only"));
        }
        let path = self.repo_path(&format!("/actions/runs/{}/rerun", encode_segment(run_id)));
        self.http.post_empty(&path, None).await
    }

    async fn cancel_workflow_run(&self, run_id: &str) -> Result<()> {
        let path = self.repo_path(&format!("/actions/runs/{}/cancel", encode_segment(run_id)));
        self.http.post_empty(&path, None).await
    }

    async fn list_workflow_artifacts(&self, _run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        Err(not_supported("workflow_artifacts"))
    }

    async fn download_workflow_artifact(&self, _artifact_id: &str) -> Result<Vec<u8>> {
        Err(not_supported("workflow_artifacts"))
    }

    async fn list_labels(&self) -> Result<Vec<Label>> {
        Ok(self
            .list_raw_labels()
            .await?
            .into_iter()
            .map(CafeLabel::into_model)
            .collect())
    }

    async fn create_label(&self, req: &CreateLabel) -> Result<Label> {
        let mut body = json!({
            "name": req.name,
            "color": format!("#{}", req.color.trim_start_matches('#')),
        });
        if let Some(ref d) = req.description {
            body["description"] = json!(d);
        }
        let raw: CafeLabel = self
            .http
            .post_json(&self.repo_path("/labels"), &body)
            .await?;
        Ok(raw.into_model())
    }

    async fn delete_label(&self, name: &str) -> Result<()> {
        let label = self
            .list_raw_labels()
            .await?
            .into_iter()
            .find(|l| l.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| Error::NotFound(format!("label '{name}' not found")))?;
        let path = self.repo_path(&format!("/labels/{}", encode_segment(&label.id)));
        self.http
            .delete_with_body(&path, Some(&json!({ "expectedVersion": label.version })))
            .await
    }

    async fn list_milestones(&self, state: IssueStateFilter) -> Result<Vec<Milestone>> {
        let state = match state {
            IssueStateFilter::Open => "open",
            IssueStateFilter::Closed => "closed",
            IssueStateFilter::All => "all",
        };
        let raw: Vec<CafeMilestone> = paginate(
            &self.http,
            &self.repo_path("/milestones"),
            &[("state", state.to_string())],
            100,
            None,
            |_| true,
        )
        .await?;
        Ok(raw.into_iter().map(CafeMilestone::into_model).collect())
    }

    async fn create_milestone(&self, req: &CreateMilestone) -> Result<Milestone> {
        let mut body = json!({ "title": req.title });
        if let Some(ref d) = req.description {
            body["description"] = json!(d);
        }
        if let Some(due) = req.due_on {
            body["dueDate"] = json!(due.format("%Y-%m-%dT%H:%M:%SZ").to_string());
        }
        let raw: CafeMilestone = self
            .http
            .post_json(&self.repo_path("/milestones"), &body)
            .await?;
        Ok(raw.into_model())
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
        let mut edit = json!({
            "op": "write",
            "path": path.trim_matches('/'),
            "content": BASE64.encode(content),
            "encoding": "base64",
        });
        if let Some(sha) = existing_sha {
            edit["expected"] = json!({ "oid": sha });
        }
        self.commit_edit(branch, message, edit).await
    }

    async fn delete_file(
        &self,
        path: &str,
        branch: &str,
        message: &str,
        existing_sha: Option<&str>,
    ) -> Result<()> {
        let mut edit = json!({ "op": "delete", "path": path.trim_matches('/') });
        if let Some(sha) = existing_sha {
            edit["expected"] = json!({ "oid": sha });
        }
        self.commit_edit(branch, message, edit).await
    }
}

/// GitCafe user / organization owner provider.
pub struct GitCafeOwner {
    http: HttpClient,
    owner_ref: OwnerRef,
    authenticated: bool,
    poll: PollConfig,
}

impl GitCafeOwner {
    pub fn new(owner_ref: OwnerRef, opts: &ClientOptions) -> Result<Self> {
        let (http, authenticated) = make_http(
            &owner_ref.api_base_url,
            &owner_ref.host,
            owner_ref.is_default_host,
            opts,
        )?;
        Ok(Self {
            http,
            owner_ref,
            authenticated,
            poll: PollConfig::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_poll_config(mut self, poll: PollConfig) -> Self {
        self.poll = poll;
        self
    }

    fn repo_detail_path(&self, name: &str) -> String {
        format!(
            "/repos/{}/{}/",
            encode_segment(&self.owner_ref.name),
            encode_segment(name)
        )
    }
}

#[async_trait]
impl ForgeOwner for GitCafeOwner {
    fn forge(&self) -> ForgeKind {
        ForgeKind::GitCafe
    }

    fn name(&self) -> &str {
        &self.owner_ref.name
    }

    fn open_repository(&self, owner: &str, name: &str) -> Result<crate::repository::Repository> {
        let repo_ref = self.owner_ref.repo_ref_with_owner(owner, name);
        let provider = GitCafeRepository {
            http: self.http.clone(),
            repo_ref,
            poll: self.poll,
            author: OnceCell::new(),
        };
        Ok(crate::repository::Repository::new(std::sync::Arc::new(
            provider,
        )))
    }

    async fn get_user(&self) -> Result<User> {
        let path = format!("/explore/owners/{}", encode_segment(&self.owner_ref.name));
        let raw: CafeProfile = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model(&self.owner_ref.web_base_url))
    }

    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        let owner_q = [("owner", self.owner_ref.name.clone())];
        let mut seen = HashSet::new();
        let mut raw: Vec<CafeRepo> = Vec::new();
        // Authenticated callers also see the owner's private repositories they can access.
        if self.authenticated {
            raw = paginate(
                &self.http,
                "/repos",
                &owner_q,
                50,
                opts.limit,
                |r: &CafeRepo| seen.insert(r.id.clone()),
            )
            .await?;
        }
        if opts.limit.is_none_or(|max| raw.len() < max) {
            let remaining = opts.limit.map(|max| max - raw.len());
            let public: Vec<CafeRepo> = paginate(
                &self.http,
                "/explore/repos",
                &owner_q,
                50,
                remaining,
                |r: &CafeRepo| seen.insert(r.id.clone()),
            )
            .await?;
            raw.extend(public);
        }
        Ok(raw
            .into_iter()
            .map(|r| r.into_model(&self.owner_ref.web_base_url, 0))
            .collect())
    }

    async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo> {
        let mut body = json!({
            "name": req.name,
            "visibility": if req.private { "private" } else { "public" },
            "requestKey": request_key(),
        });
        if !req.description.is_empty() {
            body["description"] = json!(req.description);
        }
        let slug = encode_segment(&self.owner_ref.name);
        let mut admission: CafeAdmission = self
            .http
            .post_json(&format!("/orgs/{slug}/repos"), &body)
            .await?;
        let mut poller = Poller::new(self.poll);
        loop {
            match admission.state.as_str() {
                "complete" => break,
                "blocked" | "failed" | "cancelled" | "canceled" | "rejected" => {
                    let detail = admission
                        .last_error
                        .map(|e| format!("{}: {}", e.code, e.message))
                        .unwrap_or_else(|| admission.state.clone());
                    return Err(Error::Validation(format!(
                        "repository '{}' admission {} ({detail})",
                        req.name, admission.state
                    )));
                }
                _ => {}
            }
            if !poller.wait().await {
                return Err(poller.timed_out(&format!(
                    "admission of repository '{}' (state '{}')",
                    req.name, admission.state
                )));
            }
            admission = self
                .http
                .get_json(
                    &format!(
                        "/orgs/{slug}/admissions/{}",
                        encode_segment(&admission.repo_id)
                    ),
                    &[],
                )
                .await?;
        }
        let raw: CafeRepo = self
            .http
            .get_json(&self.repo_detail_path(&req.name), &[])
            .await?;
        Ok(raw.into_model(&self.owner_ref.web_base_url, 0))
    }

    async fn delete_repository(&self, name: &str) -> Result<()> {
        let path = self.repo_detail_path(name);
        let repo: CafeRepo = self.http.get_json(&path, &[]).await?;
        // `202` records the retirement durably; data removal completes asynchronously.
        self.http
            .delete_with_body(
                &path,
                Some(&json!({ "repoId": repo.id, "expectedVersion": repo.version })),
            )
            .await
    }
}
