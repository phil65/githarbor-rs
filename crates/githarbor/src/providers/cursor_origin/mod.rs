#[cfg(test)]
mod tests;
mod types;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::SecondsFormat;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use tokio::sync::OnceCell;
use tokio::task::JoinSet;

use crate::commit_author::{git_config_value, resolve_commit_author};
use crate::error::{Error, Result};
use crate::head::{confirm_head, explain_refusal, parse_expected};
use crate::http::{AuthScheme, HttpClient, encode_file_path, encode_segment, resolve_token};
use crate::model::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitStatus,
    CompareResult, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DiffFile, DispatchWorkflow,
    DispatchedRun, FileContent, FileEntry, FileKind, ForgeKind, GetLatestReleaseOpts, Issue,
    IssueState, IssueStateFilter, Label, LanguageStats, ListCommitsOpts, ListContributorsOpts,
    ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts,
    ListWorkflowRunsOpts, MergeMethod, MergePullRequest, Milestone, PullRequest, PullRequestState,
    PullRequestStateFilter, RateLimit, Reaction, Release, RepoInfo, ReviewEvent, ReviewLineComment,
    ReviewThread, SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts, SubmitReview, Tag,
    UpdateIssue, UpdatePullRequest, UploadReleaseAsset, User, Workflow, WorkflowArtifact,
    WorkflowJob, WorkflowRun,
};
use crate::repository::Repository;
use crate::review::check_count;
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};
use types::*;

const MIRROR_PULLS: &str = "pull requests of a repository mirrored from GitHub (they stay on GitHub; use the GitHub repository)";
const MIRROR_CHECKS: &str = "commit checks of a repository mirrored from GitHub (CI stays on GitHub; use the GitHub repository)";
const MIRROR_WRITES: &str =
    "writes to a repository mirrored from GitHub (GitHub owns it; change the GitHub repository)";

/// `pageSize` cap of every list endpoint.
const PAGE_SIZE: usize = 100;
/// `GET /contents` rejects larger files, `GET /git/blobs` serves up to [`MAX_BLOB_BYTES`].
const MAX_CONTENTS_BYTES: u64 = 1024 * 1024;
const MAX_BLOB_BYTES: u64 = 4 * 1024 * 1024;
/// `maxResults` cap of `POST :grep`.
const MAX_GREP_RESULTS: usize = 1000;
/// Parallel `git/tags` reads while resolving annotated tags to their commits.
const TAG_LOOKUPS: usize = 8;

fn not_supported(feature: &'static str) -> Error {
    Error::NotSupported {
        feature,
        forge: ForgeKind::CursorOrigin,
    }
}

/// SHA-1 (40) or SHA-256 (64) object id.
fn is_full_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn branch_ref_segment(branch: &str) -> String {
    encode_segment(&format!("heads/{}", short_branch(branch)))
}

fn decode_base64(content: &str, context: &str) -> Result<Vec<u8>> {
    let compact: String = content.split_ascii_whitespace().collect();
    BASE64.decode(compact).map_err(|e| Error::Decode {
        context: context.to_string(),
        message: e.to_string(),
    })
}

/// Page size for a list without client-side filtering.
fn page_size(limit: Option<usize>) -> usize {
    limit.map_or(PAGE_SIZE, |l| l.clamp(1, PAGE_SIZE))
}

/// Follow `nextPageToken` until `limit` matching items were collected or the last page was read.
async fn paginate<P: OriginPage>(
    http: &HttpClient,
    path: &str,
    query: &[(&str, String)],
    page_size: usize,
    limit: Option<usize>,
    mut predicate: impl FnMut(&P::Item) -> bool,
) -> Result<Vec<P::Item>> {
    if limit == Some(0) {
        return Ok(Vec::new());
    }
    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut token: Option<String> = None;
    loop {
        let mut q = query.to_vec();
        q.push(("pageSize", page_size.to_string()));
        if let Some(ref t) = token {
            q.push(("pageToken", t.clone()));
        }
        // An empty page can still carry a next token, so only the token ends the loop.
        let (items, next) = http.get_json::<P>(path, &q).await?.into_parts();
        for item in items {
            if predicate(&item) {
                results.push(item);
                if limit.is_some_and(|max| results.len() >= max) {
                    return Ok(results);
                }
            }
        }
        let Some(next) = next else {
            return Ok(results);
        };
        if !seen.insert(next.clone()) {
            return Err(Error::Validation(format!(
                "Cursor Origin returned a repeated page token for '{path}'"
            )));
        }
        token = Some(next);
    }
}

fn make_http(
    api_base_url: &str,
    host: &str,
    is_default_host: bool,
    opts: &ClientOptions,
) -> Result<HttpClient> {
    HttpClient::new(
        api_base_url,
        AuthScheme::Bearer,
        resolve_token(ForgeKind::CursorOrigin, host, is_default_host, opts),
        HeaderMap::new(),
        opts,
    )
}

/// What a tag ref finally points at, plus the metadata of an annotated tag object.
struct PeeledTag {
    sha: String,
    tag: Option<OriginTag>,
}

/// Follow annotated tag objects from `object` down to the tagged commit.
async fn peel_tag(http: &HttpClient, tags_path: &str, object: OriginObject) -> Result<PeeledTag> {
    let mut object = object;
    let mut outer = None;
    // Tags of tags are legal but never deep.
    for _ in 0..8 {
        if object.kind.as_deref() != Some("tag") {
            break;
        }
        let tag: OriginTag = http
            .get_json(&format!("{tags_path}/{}", encode_segment(&object.sha)), &[])
            .await?;
        object = tag.object.clone();
        outer.get_or_insert(tag);
    }
    Ok(PeeledTag {
        sha: object.sha,
        tag: outer,
    })
}

/// Cursor Origin (`https://origin.cursor.com`, web UI under `https://cursor.com/codebase`)
/// repository provider.
///
/// Targets the Origin REST API (`https://api.cursor.com/v1/origin`, OpenAPI `v1alpha1`, early
/// beta). Every request needs a Bearer token: a user access token (`origin auth token`) or an app
/// installation token (`oit_…`). Cursor API keys are not Bearer tokens.
///
/// Origin has no issues, releases, workflow runs, milestones or forks. A repository can be an
/// inbound mirror of a GitHub repository: its code is readable here, its pull requests and CI stay
/// on GitHub, and those methods then return [`Error::NotSupported`] naming the mirror.
///
/// [`Branch::protected`] is always `false`: protection lives in rulesets, which are not evaluated.
pub struct CursorOriginRepository {
    http: HttpClient,
    repo_ref: RepoRef,
    author: OnceCell<(String, String)>,
}

impl CursorOriginRepository {
    pub fn new(repo_ref: RepoRef, opts: &ClientOptions) -> Result<Self> {
        let http = make_http(
            &repo_ref.api_base_url,
            &repo_ref.host,
            repo_ref.is_default_host,
            opts,
        )?;
        Ok(Self {
            http,
            repo_ref,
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

    fn repo_path(&self, suffix: &str) -> String {
        format!(
            "/repos/{}/{}{suffix}",
            encode_segment(&self.repo_ref.owner),
            encode_segment(&self.repo_ref.name)
        )
    }

    fn full_name(&self) -> String {
        format!("{}/{}", self.repo_ref.owner, self.repo_ref.name)
    }

    fn repo_url(&self) -> String {
        format!("{}/{}", self.repo_ref.web_base_url, self.full_name())
    }

    fn pull_url(&self, number: u64) -> String {
        format!("{}/pull/{number}", self.repo_url())
    }

    fn pull_model(&self, raw: OriginPull, mergeable: Option<bool>) -> PullRequest {
        raw.into_model(&self.repo_ref.web_base_url, &self.full_name(), mergeable)
    }

    async fn raw_repo(&self) -> Result<OriginRepo> {
        self.http.get_json(&self.repo_path(""), &[]).await
    }

    /// Whether GitHub owns this repository. The API hides `mirror` from tokens without
    /// `repository:mirror:read`; such a mirror reads as native.
    async fn is_mirror(&self) -> bool {
        self.raw_repo().await.is_ok_and(|r| r.is_github_owned())
    }

    /// On a mirror Origin answers pull request, check and write requests with a bare 403 / 404 /
    /// 400. Replace that with an error that says where the data really is.
    async fn explain_mirror<T>(&self, result: Result<T>, feature: &'static str) -> Result<T> {
        match result {
            Err(Error::NotFound(_) | Error::Auth(_) | Error::Validation(_))
                if self.is_mirror().await =>
            {
                Err(not_supported(feature))
            }
            other => other,
        }
    }

    async fn raw_pull(&self, number: u64) -> Result<OriginPull> {
        let result = self
            .http
            .get_json(&self.repo_path(&format!("/pulls/{number}")), &[])
            .await;
        self.explain_mirror(result, MIRROR_PULLS).await
    }

    /// Number of the version with this head. Reviews and inline comments anchor to a version, not
    /// to a commit.
    fn version_of(&self, pull: &OriginPull, head: &str) -> Result<u64> {
        pull.version_at(head).ok_or_else(|| {
            Error::Validation(format!(
                "Origin has no pull request version for the head commit {head} yet"
            ))
        })
    }

    async fn git_ref(&self, name: &str) -> Result<OriginGitRef> {
        let path = self.repo_path(&format!("/git/ref/{}", encode_segment(name)));
        self.http.get_json(&path, &[]).await
    }

    async fn branch_tip(&self, branch: &str) -> Result<String> {
        let found = self
            .git_ref(&format!("heads/{}", short_branch(branch)))
            .await?;
        Ok(found.object.sha)
    }

    /// Resolve a branch, tag, symbolic ref or abbreviated SHA to its full commit SHA.
    async fn resolve_commit(&self, rev: &str) -> Result<String> {
        if is_full_sha(rev) {
            return Ok(rev.to_ascii_lowercase());
        }
        let path = self.repo_path(&format!("/git/commits/{}", encode_segment(rev)));
        let commit: OriginSha = self.http.get_json(&path, &[]).await?;
        Ok(commit.sha)
    }

    /// Whether the pull request's current head merges cleanly into the current tip of its base.
    ///
    /// Origin test-merges each version once, against the base tip of that moment. The answer only
    /// holds while that tip is current, so it is checked; otherwise the state is unknown.
    async fn mergeable(&self, pull: &OriginPull) -> Option<bool> {
        if pull.model_state() != PullRequestState::Open {
            return None;
        }
        let version = pull.version.as_ref()?;
        if version.head_sha.as_deref() != pull.head_sha() {
            return None;
        }
        let merge = version.potential_merge_commit.as_ref()?;
        let verdict = match merge.state.as_deref()? {
            "prepared" => true,
            "merge_conflict" => false,
            _ => return None,
        };
        let merged_onto = merge.base_sha.as_deref()?;
        let tip = self.branch_tip(pull.base_branch()).await.ok()?;
        (tip == merged_onto).then_some(verdict)
    }

    async fn list_files(&self, path: &str) -> Result<Vec<OriginFile>> {
        paginate::<FilesPage>(&self.http, path, &[], PAGE_SIZE, None, |_| true).await
    }

    async fn list_pull_files(&self, number: u64) -> Result<Vec<OriginFile>> {
        let result = self
            .list_files(&self.repo_path(&format!("/pulls/{number}/files")))
            .await;
        self.explain_mirror(result, MIRROR_PULLS).await
    }

    async fn raw_comments(&self, number: u64) -> Result<Vec<OriginComment>> {
        let result = paginate::<CommentsPage>(
            &self.http,
            &self.repo_path(&format!("/pulls/{number}/comments")),
            &[],
            PAGE_SIZE,
            None,
            |_| true,
        )
        .await;
        self.explain_mirror(result, MIRROR_PULLS).await
    }

    /// Map comments in thread order: every comment after the first of its thread replies to it.
    fn comment_models<'a>(
        &self,
        number: u64,
        comments: impl Iterator<Item = &'a OriginComment>,
    ) -> Vec<Comment> {
        let mut roots: HashMap<String, String> = HashMap::new();
        comments
            .map(|c| {
                let reply_to = c.thread.as_ref().and_then(|t| match roots.get(&t.id) {
                    Some(root) => Some(root.clone()),
                    None => {
                        roots.insert(t.id.clone(), c.id.clone());
                        None
                    }
                });
                c.clone().into_model(Some(self.pull_url(number)), reply_to)
            })
            .collect()
    }

    async fn create_comment(&self, number: u64, body: &Value) -> Result<Comment> {
        let result: Result<OriginComment> = self
            .http
            .post_json(&self.repo_path(&format!("/pulls/{number}/comments")), body)
            .await;
        let raw = self.explain_mirror(result, MIRROR_PULLS).await?;
        Ok(raw.into_model(Some(self.pull_url(number)), None))
    }

    fn comment_path(&self, comment_id: &str) -> String {
        self.repo_path(&format!("/pulls/comments/{}", encode_segment(comment_id)))
    }

    async fn comment_reactions(&self, comment_id: &str) -> Result<Vec<OriginReaction>> {
        let result: Result<OriginComment> = self
            .http
            .get_json(&self.comment_path(comment_id), &[])
            .await;
        let raw = self.explain_mirror(result, MIRROR_PULLS).await?;
        Ok(raw.reactions.unwrap_or_default())
    }

    async fn tree(&self, rev: &str, recursive: bool) -> Result<OriginTree> {
        let query: &[(&str, String)] = if recursive {
            &[("recursive", "true".to_string())]
        } else {
            &[]
        };
        self.http
            .get_json(
                &self.repo_path(&format!("/git/trees/{}", encode_segment(rev))),
                query,
            )
            .await
    }

    /// Tree entry (mode, type, object id, size) of `path` at `rev`.
    async fn find_entry(&self, rev: &str, path: &str) -> Result<Option<OriginTreeEntry>> {
        let (dir_tree, name) = match path.rsplit_once('/') {
            None => (rev.to_string(), path),
            Some((dir, name)) => {
                let query = [("path", dir.to_string()), ("ref", rev.to_string())];
                let parent: OriginContent = match self
                    .http
                    .get_json(&self.repo_path("/contents"), &query)
                    .await
                {
                    Ok(content) => content,
                    Err(Error::NotFound(_)) => return Ok(None),
                    Err(e) => return Err(e),
                };
                match parent.sha {
                    Some(sha) if parent.kind.as_deref() == Some("dir") => (sha, name),
                    _ => return Ok(None),
                }
            }
        };
        let tree = self.tree(&dir_tree, false).await?;
        let found = tree
            .tree
            .unwrap_or_default()
            .into_iter()
            .find(|e| e.path == name);
        if found.is_none() && tree.truncated == Some(true) {
            return Err(Error::Validation(format!(
                "the directory listing of '{path}' is too large for the Origin API"
            )));
        }
        Ok(found)
    }

    /// Fetch a file that `GET /contents` refused, when the reason was its size.
    async fn get_large_file(
        &self,
        path: &str,
        rev: &str,
        refused: Error,
    ) -> Result<(OriginTreeEntry, Vec<u8>)> {
        let entry = match self.find_entry(rev, path).await {
            Ok(Some(entry)) if entry.size.is_some_and(|s| s > MAX_CONTENTS_BYTES) => entry,
            _ => return Err(refused),
        };
        if entry.size.is_some_and(|s| s > MAX_BLOB_BYTES) {
            return Err(Error::Validation(format!(
                "'{path}' has {} bytes; the Origin API serves files up to 4 MiB, clone the \
                 repository for larger ones",
                entry.size.unwrap_or_default()
            )));
        }
        let blob = self.repo_path(&format!("/git/blobs/{}", encode_segment(&entry.sha)));
        let bytes = self
            .http
            .get_bytes_with_accept(&blob, &[], "application/vnd.origin.raw")
            .await?;
        Ok((entry, bytes))
    }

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

    /// Commit one file change on top of the branch's current tip. `content: None` deletes.
    async fn commit_file(
        &self,
        path: &str,
        branch: &str,
        content: Option<&[u8]>,
        message: &str,
        existing_sha: Option<&str>,
    ) -> Result<()> {
        let path = path.trim_matches('/');
        let (name, email) = self.commit_author().await?.clone();
        let tip = self.branch_tip(branch).await?;
        // The API guards the branch tip, not single files, and an omitted `mode` makes an
        // executable a plain file: look the current entry up at that tip.
        let entry = if content.is_some() || existing_sha.is_some() {
            self.find_entry(&tip, path).await?
        } else {
            None
        };
        if let Some(expected) = existing_sha
            && entry.as_ref().map(|e| e.sha.as_str()) != Some(expected)
        {
            return Err(Error::Validation(format!(
                "'{path}' on '{branch}' is no longer at {expected}"
            )));
        }
        let mut file = json!({ "path": path });
        match content {
            Some(bytes) => {
                file["content"] = json!(BASE64.encode(bytes));
                file["encoding"] = json!("base64");
                match entry.as_ref().and_then(|e| e.mode.as_deref()) {
                    Some("100755") => file["mode"] = json!("executable"),
                    Some("120000") => file["mode"] = json!("symlink"),
                    _ => {}
                }
            }
            None => file["delete"] = json!(true),
        }
        let body = json!({
            "targetBranch": short_branch(branch),
            "expectedHeadSha": tip,
            "message": message,
            "author": { "name": name, "email": email },
            "files": [file],
        });
        let result = self
            .http
            .post_empty(&self.repo_path("/git/commits:createFromFiles"), Some(&body))
            .await;
        self.explain_mirror(result, MIRROR_WRITES).await
    }

    /// Delete the merged head branch, unless it got new commits or is already gone.
    async fn delete_merged_branch(&self, branch: &str, merged_sha: &str) -> Result<()> {
        match self.branch_tip(branch).await {
            Ok(tip) if tip == merged_sha => {}
            Ok(_) => {
                return Err(Error::Validation(
                    "it has commits that were not merged".to_string(),
                ));
            }
            // The repository deletes merged branches itself (`deleteBranchOnMerge`).
            Err(Error::NotFound(_)) => return Ok(()),
            Err(e) => return Err(e),
        }
        let path = self.repo_path(&format!("/git/refs/{}", branch_ref_segment(branch)));
        match self.http.delete(&path).await {
            Err(Error::NotFound(_)) => Ok(()),
            other => other,
        }
    }

    fn tag_model(name: &str, peeled: PeeledTag) -> Tag {
        let (message, tagger) = peeled.tag.map_or((None, None), |t| (t.message, t.tagger));
        Tag {
            name: name.to_string(),
            sha: peeled.sha,
            message,
            created_at: tagger.as_ref().and_then(|t| t.date),
            author: tagger.and_then(OriginSignature::into_model),
            url: None,
            verified: false,
        }
    }
}

/// A comment on lines of a version's diff. Origin takes any line of a changed file.
fn line_comment(comment: &ReviewLineComment) -> Value {
    let mut inline = json!({
        "path": comment.path,
        "side": if comment.is_old_side() { "left" } else { "right" },
        "startLine": comment.range_start().unwrap_or(comment.line),
    });
    if comment.range_start().is_some() {
        inline["endLine"] = json!(comment.line);
    }
    json!({ "body": comment.body, "inline": inline })
}

#[async_trait]
impl ForgeRepository for CursorOriginRepository {
    fn forge(&self) -> ForgeKind {
        ForgeKind::CursorOrigin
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
            workflows: false,
            commit_search: true,
            code_search: true,
            review_comments: true,
            releases: false,
            languages: false,
            diff_to_pr: cfg!(feature = "diff"),
        }
    }

    async fn get_info(&self) -> Result<RepoInfo> {
        Ok(self
            .raw_repo()
            .await?
            .into_model(&self.repo_ref.web_base_url, &self.repo_ref.owner))
    }

    async fn get_owner_user(&self) -> Result<User> {
        // There is no profile endpoint; the repository names its owner's canonical slug.
        let owner = self.raw_repo().await?.owner;
        Ok(user_stub(
            owner.map_or_else(|| self.repo_ref.owner.clone(), |o| o.slug),
        ))
    }

    async fn get_languages(&self) -> Result<LanguageStats> {
        Err(not_supported("languages"))
    }

    async fn get_contributors(&self, _opts: &ListContributorsOpts) -> Result<Vec<User>> {
        Err(not_supported("contributors"))
    }

    async fn get_rate_limit(&self) -> Result<Option<RateLimit>> {
        // Free: reading the budget does not consume points.
        let raw: OriginRateLimit = self.http.get_json("/rate_limit", &[]).await?;
        Ok(raw.into_model().or_else(|| self.http.last_rate_limit()))
    }

    async fn get_commit_status(&self, git_ref: &str) -> Result<CommitStatus> {
        let sha = self.resolve_commit(git_ref).await?;
        let result = paginate::<CheckRunsPage>(
            &self.http,
            &self.repo_path(&format!("/commits/{sha}/check-runs")),
            &[],
            PAGE_SIZE,
            None,
            |_| true,
        )
        .await;
        let runs = self.explain_mirror(result, MIRROR_CHECKS).await?;
        if runs.is_empty() && self.is_mirror().await {
            return Err(not_supported(MIRROR_CHECKS));
        }
        let checks: Vec<_> = runs.into_iter().map(OriginCheckRun::into_model).collect();
        Ok(CommitStatus {
            sha,
            state: combined_state(&checks),
            checks,
        })
    }

    async fn get_branch(&self, name: &str) -> Result<Branch> {
        let tip = self.branch_tip(name).await?;
        let repo = self.raw_repo().await?;
        Ok(branch_model(
            short_branch(name),
            tip,
            repo.default_branch.as_deref(),
        ))
    }

    async fn list_branches(&self) -> Result<Vec<Branch>> {
        let repo = self.raw_repo().await?;
        let raw = paginate::<BranchesPage>(
            &self.http,
            &self.repo_path("/branches"),
            &[],
            PAGE_SIZE,
            None,
            |_| true,
        )
        .await?;
        Ok(raw
            .into_iter()
            .map(|b| b.into_model(repo.default_branch.as_deref()))
            .collect())
    }

    async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch> {
        let sha = self.resolve_commit(base_commit).await?;
        let name = short_branch(name);
        let body = json!({ "ref": format!("refs/heads/{name}"), "sha": sha });
        let result: Result<OriginGitRef> = self
            .http
            .post_json(&self.repo_path("/git/refs"), &body)
            .await;
        let created = self.explain_mirror(result, MIRROR_WRITES).await?;
        Ok(branch_model(name, created.object.sha, None))
    }

    /// Origin returns no commit list for a comparison: `commits` stays empty, `ahead_by` counts.
    async fn compare_branches(&self, base: &str, head: &str) -> Result<CompareResult> {
        // "refs containing `/` must use their SHA"
        let mut revs = [base.to_string(), head.to_string()];
        for rev in &mut revs {
            if rev.contains('/') {
                *rev = self.resolve_commit(rev).await?;
            }
        }
        let compare_path = |base: &str, head: &str| {
            let range = encode_segment(&format!("{base}...{head}"));
            self.repo_path(&format!("/compare/{range}"))
        };
        let summary: OriginComparison = self
            .http
            .get_json(&compare_path(&revs[0], &revs[1]), &[])
            .await?;
        // Pin the files to the commits just compared: Origin re-resolves names on every page and
        // rejects the page token once a branch has moved.
        let pinned = |commit: &Option<OriginSha>, rev: &str| {
            commit
                .as_ref()
                .map_or_else(|| rev.to_string(), |c| c.sha.clone())
        };
        let files_path = compare_path(
            &pinned(&summary.base_commit, &revs[0]),
            &pinned(&summary.head_commit, &revs[1]),
        );
        let files: Vec<DiffFile> = self
            .list_files(&format!("{files_path}/files"))
            .await?
            .into_iter()
            .map(OriginFile::into_model)
            .collect();
        Ok(CompareResult {
            base: base.to_string(),
            head: head.to_string(),
            ahead_by: summary.ahead_by(),
            behind_by: summary.behind_by(),
            commits: Vec::new(),
            total_additions: files.iter().map(|f| f.additions).sum(),
            total_deletions: files.iter().map(|f| f.deletions).sum(),
            files,
        })
    }

    async fn get_tag(&self, name: &str) -> Result<Tag> {
        let name = name.strip_prefix("refs/tags/").unwrap_or(name);
        let found = self.git_ref(&format!("tags/{name}")).await?;
        let peeled = peel_tag(&self.http, &self.repo_path("/git/tags"), found.object).await?;
        Ok(Self::tag_model(name, peeled))
    }

    /// Costs one extra request per annotated tag: the ref listing only names the tag object, not
    /// the commit it points at.
    async fn list_tags(&self) -> Result<Vec<Tag>> {
        let refs: OriginGitRefs = self
            .http
            .get_json(
                &self.repo_path("/git/matching-refs"),
                &[("ref", "tags/".to_string())],
            )
            .await?;
        let refs: Vec<_> = refs
            .into_vec()
            .into_iter()
            .filter_map(|r| {
                let name = r.name.strip_prefix("refs/tags/")?.to_string();
                Some((name, r.object))
            })
            .collect();
        let tags_path = self.repo_path("/git/tags");
        let mut tags = Vec::with_capacity(refs.len());
        for batch in refs.chunks(TAG_LOOKUPS) {
            let mut lookups = JoinSet::new();
            for (index, (name, object)) in batch.iter().cloned().enumerate() {
                let http = self.http.clone();
                let tags_path = tags_path.clone();
                lookups.spawn(async move {
                    let peeled = peel_tag(&http, &tags_path, object).await?;
                    Ok::<_, Error>((index, Self::tag_model(&name, peeled)))
                });
            }
            let mut found = Vec::with_capacity(batch.len());
            while let Some(joined) = lookups.join_next().await {
                found.push(joined.map_err(|e| Error::Decode {
                    context: "tag lookup".to_string(),
                    message: e.to_string(),
                })??);
            }
            found.sort_by_key(|(index, _)| *index);
            tags.extend(found.into_iter().map(|(_, tag)| tag));
        }
        Ok(tags)
    }

    async fn get_commit(&self, sha: &str) -> Result<Commit> {
        let raw: OriginCommit = self
            .http
            .get_json(
                &self.repo_path(&format!("/commits/{}", encode_segment(sha))),
                &[],
            )
            .await?;
        let files = paginate::<FilesPage>(
            &self.http,
            &self.repo_path(&format!("/commits/{}/files", raw.sha)),
            &[("excludePatch", "true".to_string())],
            PAGE_SIZE,
            None,
            |_| true,
        )
        .await?;
        let mut commit = raw.into_model();
        commit.files_changed = files.into_iter().map(|f| f.filename).collect();
        Ok(commit)
    }

    async fn list_commits(&self, opts: &ListCommitsOpts) -> Result<Vec<Commit>> {
        let mut query = Vec::new();
        if let Some(ref rev) = opts.branch {
            query.push(("sha", rev.clone()));
        }
        if let Some(ref path) = opts.path {
            query.push(("path", path.clone()));
        }
        if let Some(since) = opts.since {
            query.push(("since", since.to_rfc3339_opts(SecondsFormat::Secs, true)));
        }
        if let Some(until) = opts.until {
            query.push(("until", until.to_rfc3339_opts(SecondsFormat::Secs, true)));
        }
        // Commits carry Git identities, not accounts: the server filters exact emails only.
        let mut needle = None;
        match opts.author.as_deref().map(str::trim) {
            Some(email) if email.contains('@') && !email.starts_with('@') => {
                query.push(("authorEmails", email.to_string()));
            }
            Some(name) if !name.is_empty() => needle = Some(name.to_lowercase()),
            _ => {}
        }
        let size = if needle.is_some() {
            PAGE_SIZE
        } else {
            page_size(opts.limit)
        };
        let raw = paginate::<CommitsPage>(
            &self.http,
            &self.repo_path("/commits"),
            &query,
            size,
            opts.limit,
            |c| {
                needle
                    .as_deref()
                    .is_none_or(|n| c.commit.author.as_ref().is_some_and(|a| a.matches(n)))
            },
        )
        .await?;
        Ok(raw.into_iter().map(OriginCommit::into_model).collect())
    }

    /// Origin has no commit search: the history is walked and messages are matched here.
    async fn search_commits(&self, query: &str, opts: &SearchCommitsOpts) -> Result<Vec<Commit>> {
        let mut q = Vec::new();
        if let Some(ref rev) = opts.branch {
            q.push(("sha", rev.clone()));
        }
        if let Some(ref path) = opts.path {
            q.push(("path", path.clone()));
        }
        let needle = query.to_lowercase();
        let raw = paginate::<CommitsPage>(
            &self.http,
            &self.repo_path("/commits"),
            &q,
            PAGE_SIZE,
            opts.limit,
            |c| {
                c.commit
                    .message
                    .as_deref()
                    .is_some_and(|m| m.to_lowercase().contains(&needle))
            },
        )
        .await?;
        Ok(raw.into_iter().map(OriginCommit::into_model).collect())
    }

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        let path = path.trim_matches('/');
        let mut query = vec![("path", path.to_string())];
        if let Some(r) = git_ref {
            query.push(("ref", r.to_string()));
        }
        let raw: OriginContent = match self
            .http
            .get_json(&self.repo_path("/contents"), &query)
            .await
        {
            Ok(raw) => raw,
            Err(refused @ Error::Validation(_)) => {
                let (entry, bytes) = self
                    .get_large_file(path, git_ref.unwrap_or("HEAD"), refused)
                    .await?;
                return Ok(FileContent {
                    path: path.to_string(),
                    sha: Some(entry.sha),
                    size: bytes.len() as u64,
                    bytes,
                });
            }
            Err(e) => return Err(e),
        };
        if raw.kind.as_deref() == Some("dir") {
            return Err(Error::Validation(format!(
                "'{path}' is a directory, not a file"
            )));
        }
        let bytes = decode_base64(raw.content.as_deref().unwrap_or_default(), path)?;
        Ok(FileContent {
            path: path.to_string(),
            sha: raw.sha,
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
        let rev = git_ref.unwrap_or("HEAD");
        let path = path.trim_matches('/');
        let root = if path.is_empty() {
            rev.to_string()
        } else {
            let entry = self
                .find_entry(rev, path)
                .await?
                .ok_or_else(|| Error::NotFound(format!("'{path}' does not exist at '{rev}'")))?;
            if entry.file_kind() != FileKind::Dir {
                let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
                return Ok(vec![entry.into_model(dir)]);
            }
            entry.sha
        };
        let mut entries = Vec::new();
        let mut dirs = VecDeque::from([(root, path.to_string())]);
        while let Some((tree_sha, dir)) = dirs.pop_front() {
            let tree = self.tree(&tree_sha, recursive).await?;
            if tree.truncated != Some(true) {
                entries.extend(
                    tree.tree
                        .unwrap_or_default()
                        .into_iter()
                        .map(|e| e.into_model(&dir)),
                );
                continue;
            }
            // Cut at 100,000 entries / 7 MiB: list this level and walk each subtree by itself.
            let level = if recursive {
                self.tree(&tree_sha, false).await?
            } else {
                tree
            };
            if level.truncated == Some(true) {
                return Err(Error::Validation(format!(
                    "the directory listing of '{dir}' is too large for the Origin API"
                )));
            }
            for entry in level.tree.unwrap_or_default() {
                let sha = entry.sha.clone();
                let model = entry.into_model(&dir);
                if model.kind == FileKind::Dir {
                    dirs.push_back((sha, model.path.clone()));
                }
                entries.push(model);
            }
        }
        Ok(entries)
    }

    /// Literal, case-insensitive text search (`POST :grep`). The API returns at most 1,000 matches
    /// and cannot page further.
    async fn search_code(
        &self,
        query: &str,
        opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>> {
        if opts.limit == Some(0) {
            return Ok(Vec::new());
        }
        let ext = opts
            .extension
            .as_deref()
            .map(|e| e.trim().trim_start_matches('.').to_lowercase())
            .filter(|e| !e.is_empty());
        let mut body = json!({
            "query": query,
            "literal": true,
            "caseInsensitive": true,
            // Counts occurrences, not lines, in unspecified order: always ask for the maximum.
            "maxResults": MAX_GREP_RESULTS,
        });
        if let Some(ref r) = opts.git_ref {
            body["ref"] = json!(r);
        }
        if let Some(path) = opts.path.as_deref().map(|p| p.trim_matches('/'))
            && !path.is_empty()
        {
            body["filterPath"] = json!(path);
        }
        if let Some(ref e) = ext
            && e.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
        {
            body["includes"] = json!([format!("*.{e}")]);
        }
        let raw: OriginGrep = self
            .http
            .post_json(&format!("{}:grep", self.repo_path("")), &body)
            .await?;
        if raw.limit_hit == Some(true) {
            tracing::warn!(
                repo = %self.full_name(),
                "code search hit the Origin API limit of {MAX_GREP_RESULTS} matches; results are incomplete"
            );
        }
        let suffix = ext.map(|e| format!(".{e}"));
        let mut matches: Vec<_> = raw
            .matches
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.kind.as_deref() != Some("context"))
            .filter(|m| {
                suffix
                    .as_deref()
                    .is_none_or(|s| m.path.to_lowercase().ends_with(s))
            })
            .collect();
        matches.sort_by(|a, b| (&a.path, a.line_number).cmp(&(&b.path, b.line_number)));
        matches.truncate(opts.limit.unwrap_or(usize::MAX));
        Ok(matches
            .into_iter()
            .map(|m| CodeSearchResult {
                name: m.path.rsplit('/').next().unwrap_or(&m.path).to_string(),
                url: opts.git_ref.as_deref().map(|r| {
                    format!(
                        "{}/blob/{}/{}",
                        self.repo_url(),
                        encode_file_path(r),
                        encode_file_path(&m.path)
                    )
                }),
                sha: None,
                git_ref: opts.git_ref.clone(),
                line: m.line_number,
                snippet: m.line,
                path: m.path,
            })
            .collect())
    }

    async fn get_issue(&self, _number: u64) -> Result<Issue> {
        Err(not_supported("issues"))
    }

    async fn list_issues(&self, _opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        Err(not_supported("issues"))
    }

    async fn search_issues(&self, _query: &str, _opts: &SearchIssuesOpts) -> Result<Vec<Issue>> {
        Err(not_supported("issues"))
    }

    async fn create_issue(&self, _req: &CreateIssue) -> Result<Issue> {
        Err(not_supported("issues"))
    }

    async fn update_issue(&self, _number: u64, _req: &UpdateIssue) -> Result<Issue> {
        Err(not_supported("issues"))
    }

    async fn list_issue_comments(&self, _number: u64) -> Result<Vec<Comment>> {
        Err(not_supported("issues"))
    }

    async fn add_issue_comment(&self, _number: u64, _body: &str) -> Result<Comment> {
        Err(not_supported("issues"))
    }

    async fn update_issue_comment(
        &self,
        _number: u64,
        _comment_id: &str,
        _body: &str,
    ) -> Result<Comment> {
        Err(not_supported("issues"))
    }

    async fn delete_issue_comment(&self, _number: u64, _comment_id: &str) -> Result<()> {
        Err(not_supported("issues"))
    }

    async fn list_issue_reactions(&self, _number: u64) -> Result<Vec<Reaction>> {
        Err(not_supported("issues"))
    }

    async fn add_issue_reaction(&self, _number: u64, _content: &str) -> Result<Reaction> {
        Err(not_supported("issues"))
    }

    async fn remove_issue_reaction(&self, _number: u64, _reaction: &str) -> Result<()> {
        Err(not_supported("issues"))
    }

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        let raw = self.raw_pull(number).await?;
        let mergeable = self.mergeable(&raw).await;
        Ok(self.pull_model(raw, mergeable))
    }

    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>> {
        if opts.limit == Some(0) {
            return Ok(Vec::new());
        }
        let state = match opts.state {
            PullRequestStateFilter::Open => "open",
            // Includes merged pull requests.
            PullRequestStateFilter::Closed => "closed",
            PullRequestStateFilter::All => "all",
        };
        let mut query = vec![("state", state.to_string())];
        if let Some(ref branch) = opts.head_branch {
            query.push(("head", branch.clone()));
        }
        let result = paginate::<PullsPage>(
            &self.http,
            &self.repo_path("/pulls"),
            &query,
            page_size(opts.limit),
            opts.limit,
            |_| true,
        )
        .await;
        let raw = self.explain_mirror(result, MIRROR_PULLS).await?;
        // A mirror has no Origin pull requests: "none" would be wrong, they are on GitHub.
        if raw.is_empty() && self.is_mirror().await {
            return Err(not_supported(MIRROR_PULLS));
        }
        Ok(raw.into_iter().map(|p| self.pull_model(p, None)).collect())
    }

    async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest> {
        // `:` cannot occur in a branch name; `owner:branch` names another repository's branch.
        if req.head_branch.contains(':') {
            return Err(not_supported("cross-repository pull requests"));
        }
        let body = json!({
            "title": req.title,
            "body": req.body,
            "head": short_branch(&req.head_branch),
            "base": short_branch(&req.base_branch),
            "draft": req.draft,
        });
        let result: Result<OriginPull> =
            self.http.post_json(&self.repo_path("/pulls"), &body).await;
        let raw = self.explain_mirror(result, MIRROR_PULLS).await?;
        Ok(self.pull_model(raw, None))
    }

    async fn update_pull_request(
        &self,
        number: u64,
        req: &UpdatePullRequest,
    ) -> Result<PullRequest> {
        let mut body = serde_json::Map::new();
        if let Some(ref title) = req.title {
            body.insert("title".into(), json!(title));
        }
        if let Some(ref text) = req.body {
            body.insert("body".into(), json!(text));
        }
        if let Some(ref base) = req.base_branch {
            body.insert("base".into(), json!(short_branch(base)));
        }
        match req.state {
            Some(IssueState::Closed) => {
                body.insert("state".into(), json!("closed"));
            }
            Some(IssueState::Open) => {
                // `state: "open"` alone also marks a draft ready for review: send it only to
                // reopen, and keep a draft a draft.
                let current = self.raw_pull(number).await?;
                if current.model_state() != PullRequestState::Open {
                    body.insert("state".into(), json!("open"));
                    if current.draft == Some(true) {
                        body.insert("draft".into(), json!(true));
                    }
                }
            }
            None => {}
        }
        if body.is_empty() {
            return self.get_pull_request(number).await;
        }
        let result: Result<OriginPull> = self
            .http
            .patch_json(&self.repo_path(&format!("/pulls/{number}")), &body)
            .await;
        let raw = self.explain_mirror(result, MIRROR_PULLS).await?;
        Ok(self.pull_model(raw, None))
    }

    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        Ok(self
            .list_pull_files(number)
            .await?
            .into_iter()
            .map(OriginFile::into_model)
            .collect())
    }

    async fn get_pr_diff(&self, number: u64) -> Result<String> {
        Ok(self
            .list_pull_files(number)
            .await?
            .iter()
            .map(OriginFile::unified_diff)
            .collect())
    }

    /// General discussion only; comments on the diff come with `list_pr_review_threads`.
    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let raw = self.raw_comments(number).await?;
        Ok(self.comment_models(number, raw.iter().filter(|c| !c.is_inline())))
    }

    async fn add_pr_comment(&self, number: u64, body: &str) -> Result<Comment> {
        self.create_comment(number, &json!({ "body": body })).await
    }

    async fn update_pr_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let result: Result<OriginComment> = self
            .http
            .patch_json(&self.comment_path(comment_id), &json!({ "body": body }))
            .await;
        let raw = self.explain_mirror(result, MIRROR_PULLS).await?;
        Ok(raw.into_model(Some(self.pull_url(number)), None))
    }

    async fn delete_pr_comment(&self, _number: u64, comment_id: &str) -> Result<()> {
        let result = self.http.delete(&self.comment_path(comment_id)).await;
        self.explain_mirror(result, MIRROR_PULLS).await
    }

    async fn list_comment_reactions(
        &self,
        _number: u64,
        comment_id: &str,
        is_pr: bool,
    ) -> Result<Vec<Reaction>> {
        if !is_pr {
            return Err(not_supported("issues"));
        }
        Ok(self
            .comment_reactions(comment_id)
            .await?
            .into_iter()
            .map(OriginReaction::into_model)
            .collect())
    }

    async fn add_comment_reaction(
        &self,
        _number: u64,
        comment_id: &str,
        content: &str,
        is_pr: bool,
    ) -> Result<Reaction> {
        if !is_pr {
            return Err(not_supported("issues"));
        }
        let content = canonical_reaction(content);
        let emoji = match reaction_emoji(&content) {
            Some(emoji) => emoji,
            // Origin stores any short string as given; a mistyped shortcode is not an emoji.
            None if content.is_ascii() => {
                return Err(Error::Validation(format!(
                    "unknown reaction '{content}': use a known shortcode or the emoji itself"
                )));
            }
            None => content.as_str(),
        };
        // 204: the API does not describe the stored reaction.
        let result = self
            .http
            .post_empty(
                &format!("{}/reactions", self.comment_path(comment_id)),
                Some(&json!({ "emoji": emoji })),
            )
            .await;
        self.explain_mirror(result, MIRROR_PULLS).await?;
        Ok(Reaction {
            id: None,
            content,
            user: None,
            created_at: None,
        })
    }

    async fn remove_comment_reaction(
        &self,
        _number: u64,
        comment_id: &str,
        reaction: &str,
        is_pr: bool,
    ) -> Result<()> {
        if !is_pr {
            return Err(not_supported("issues"));
        }
        let wanted = canonical_reaction(reaction);
        // The path takes the emoji exactly as placed (with or without a variation selector).
        // Removing one that only others placed is a no-op on Origin's side.
        let placed: HashSet<String> = self
            .comment_reactions(comment_id)
            .await?
            .into_iter()
            .filter(|r| r.shortcode() == wanted)
            .filter_map(|r| r.emoji)
            .collect();
        if placed.is_empty() {
            return Err(Error::NotFound(format!(
                "no '{reaction}' reaction on comment '{comment_id}'"
            )));
        }
        for emoji in placed {
            self.http
                .delete(&format!(
                    "{}/reactions/{}",
                    self.comment_path(comment_id),
                    encode_segment(&emoji)
                ))
                .await?;
        }
        Ok(())
    }

    async fn list_pr_reactions(&self, _number: u64) -> Result<Vec<Reaction>> {
        Err(not_supported("pull request reactions (only comments)"))
    }

    async fn add_pr_reaction(&self, _number: u64, _content: &str) -> Result<Reaction> {
        Err(not_supported("pull request reactions (only comments)"))
    }

    async fn remove_pr_reaction(&self, _number: u64, _reaction: &str) -> Result<()> {
        Err(not_supported("pull request reactions (only comments)"))
    }

    /// Threads on the diff, grouped from the flat comment list. Origin keeps a thread's anchor on
    /// the version it was filed against; `is_outdated` says that version is not the latest, so
    /// `line` may no longer match the head.
    async fn list_pr_review_threads(&self, number: u64) -> Result<Vec<ReviewThread>> {
        let raw = self.raw_comments(number).await?;
        let inline: Vec<_> = raw.iter().filter(|c| c.is_inline()).collect();
        if inline.is_empty() {
            return Ok(Vec::new());
        }
        let pull = self.raw_pull(number).await?;
        let head = pull.head_sha();
        let mut order: Vec<&OriginThread> = Vec::new();
        let mut members: HashMap<&str, Vec<&OriginComment>> = HashMap::new();
        for comment in inline {
            let Some(thread) = comment.thread.as_ref() else {
                continue;
            };
            let comments = members.entry(thread.id.as_str()).or_default();
            if comments.is_empty() {
                order.push(thread);
            }
            comments.push(comment);
        }
        Ok(order
            .into_iter()
            .map(|thread| {
                let filed_on = thread.version.as_ref().and_then(|v| v.head_sha.as_deref());
                ReviewThread {
                    id: thread.id.clone(),
                    path: thread.path().map(str::to_string),
                    line: thread.line(),
                    is_resolved: thread.resolved_at.is_some(),
                    is_outdated: matches!((filed_on, head), (Some(f), Some(h)) if f != h),
                    comments: self.comment_models(
                        number,
                        members
                            .remove(thread.id.as_str())
                            .unwrap_or_default()
                            .into_iter(),
                    ),
                }
            })
            .collect())
    }

    async fn reply_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        body: &str,
    ) -> Result<Comment> {
        self.create_comment(number, &json!({ "body": body, "threadId": thread_id }))
            .await
    }

    async fn resolve_pr_review_thread(
        &self,
        _number: u64,
        thread_id: &str,
        resolved: bool,
    ) -> Result<()> {
        let path = self.repo_path(&format!("/pulls/threads/{}", encode_segment(thread_id)));
        let result: Result<Value> = self
            .http
            .patch_json(&path, &json!({ "resolved": resolved }))
            .await;
        self.explain_mirror(result, MIRROR_PULLS).await?;
        Ok(())
    }

    async fn add_pr_review_comment(&self, req: &CreatePullRequestReviewComment) -> Result<Comment> {
        let mut body = line_comment(&req.line_comment());
        // Only the latest version is readable, so a commit id must name the current head.
        let commit = req.commit_id.trim();
        if !commit.is_empty() {
            let pull = self.raw_pull(req.number).await?;
            let version = pull.version_at(commit).ok_or_else(|| {
                Error::Validation(format!(
                    "{commit} is not the current head of pull request #{}",
                    req.number
                ))
            })?;
            body["versionNumber"] = json!(version.to_string());
        }
        self.create_comment(req.number, &body).await
    }

    /// A review is about a numbered version, so with an expected head a push in between cannot
    /// turn it into one of commits that nobody read.
    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        let verdict = match req.event {
            ReviewEvent::Approve => "approve",
            ReviewEvent::RequestChanges => "request_changes",
            ReviewEvent::Comment => "comment",
        };
        let mut body = json!({ "verdict": verdict, "body": req.body });
        let mut pinned = None;
        if let Some(ref expected) = req.expected_head_sha {
            parse_expected(expected)?;
            let pull = self.raw_pull(number).await?;
            let head = confirm_head(expected, pull.head_sha(), number)?;
            body["versionNumber"] = json!(self.version_of(&pull, &head)?.to_string());
            pinned = Some(head);
        }
        // Without a version they are about the latest one. Either none of them is written or all.
        if !req.comments.is_empty() {
            check_count(&req.comments, 50, ForgeKind::CursorOrigin)?;
            let comments: Vec<_> = req.comments.iter().map(line_comment).collect();
            body["comments"] = json!(comments);
        }
        let result: Result<OriginReview> = self
            .http
            .post_json(&self.repo_path(&format!("/pulls/{number}/reviews")), &body)
            .await;
        // An app may not approve a version that is not the latest.
        let result = explain_refusal(
            result,
            pinned.as_deref(),
            None,
            self.get_pr_head_sha(number),
        )
        .await;
        let raw = self.explain_mirror(result, MIRROR_PULLS).await?;
        Ok(raw.into_model(self.pull_url(number)))
    }

    async fn get_pr_head_sha(&self, number: u64) -> Result<Option<String>> {
        Ok(self.raw_pull(number).await?.head_sha().map(str::to_string))
    }

    async fn merge_pull_request(&self, number: u64, req: &MergePullRequest) -> Result<()> {
        if req.commit_title.is_some() || req.commit_message.is_some() {
            return Err(not_supported("merge_pull_request commit title / message"));
        }
        let method = match req.method {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => return Err(not_supported("merge_pull_request rebase")),
        };
        let pull = self.raw_pull(number).await?;
        let head = pull
            .head_sha()
            .ok_or_else(|| Error::Validation(format!("pull request #{number} has no head commit")))?
            .to_string();
        let pinned = req
            .expected_head_sha
            .as_deref()
            .map(|expected| confirm_head(expected, Some(&head), number))
            .transpose()?;
        // Origin lands a stacked pull request together with every open one below it. Merging more
        // than was asked for is refused.
        if let Some(parent) = pull
            .stack
            .as_ref()
            .and_then(|s| s.parent_pull_request.as_ref())
            && pull.model_state() == PullRequestState::Open
            && self.raw_pull(parent.number).await?.model_state() == PullRequestState::Open
        {
            return Err(Error::Validation(format!(
                "pull request #{number} is stacked on #{0}, which is still open, and Origin would \
                 merge both; merge #{0} first",
                parent.number
            )));
        }
        let result = self
            .http
            .post_empty(
                &self.repo_path(&format!("/pulls/{number}/merge")),
                Some(&json!({ "mergeMethod": method, "expectedHeadSha": head })),
            )
            .await;
        let result = explain_refusal(
            result,
            pinned.as_deref(),
            None,
            self.get_pr_head_sha(number),
        )
        .await;
        self.explain_mirror(result, MIRROR_PULLS).await?;
        // Origin has no forks, so the head branch is always this repository's own.
        let branch = pull.head_branch();
        if req.delete_branch && !branch.is_empty() {
            self.delete_merged_branch(branch, &head)
                .await
                .map_err(|e| {
                    Error::Validation(format!(
                        "pull request #{number} was merged, but its branch '{branch}' was not \
                         deleted: {e}"
                    ))
                })?;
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
        Err(not_supported("releases"))
    }

    async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        Err(not_supported("workflows"))
    }

    async fn get_workflow(&self, _workflow_id: &str) -> Result<Workflow> {
        Err(not_supported("workflows"))
    }

    async fn get_workflow_run(&self, _run_id: &str) -> Result<WorkflowRun> {
        Err(not_supported("workflows"))
    }

    async fn list_workflow_runs(&self, _opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        Err(not_supported("workflows"))
    }

    async fn list_workflow_jobs(&self, _run_id: &str) -> Result<Vec<WorkflowJob>> {
        Err(not_supported("workflows"))
    }

    async fn get_job_logs(&self, _job_id: &str) -> Result<String> {
        Err(not_supported("workflows"))
    }

    async fn dispatch_workflow(&self, _req: &DispatchWorkflow) -> Result<DispatchedRun> {
        Err(not_supported("workflows"))
    }

    async fn rerun_workflow_run(&self, _run_id: &str, _failed_only: bool) -> Result<()> {
        Err(not_supported("workflows"))
    }

    async fn cancel_workflow_run(&self, _run_id: &str) -> Result<()> {
        Err(not_supported("workflows"))
    }

    async fn list_workflow_artifacts(&self, _run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        Err(not_supported("workflows"))
    }

    async fn download_workflow_artifact(&self, _artifact_id: &str) -> Result<Vec<u8>> {
        Err(not_supported("workflows"))
    }

    async fn list_labels(&self) -> Result<Vec<Label>> {
        let raw = paginate::<LabelsPage>(
            &self.http,
            &self.repo_path("/labels"),
            &[],
            PAGE_SIZE,
            None,
            |_| true,
        )
        .await?;
        Ok(raw.into_iter().map(OriginLabel::into_model).collect())
    }

    async fn create_label(&self, req: &CreateLabel) -> Result<Label> {
        let mut body = json!({
            "name": req.name,
            "color": req.color.trim_start_matches('#'),
        });
        if let Some(ref description) = req.description {
            body["description"] = json!(description);
        }
        let result: Result<OriginLabel> =
            self.http.post_json(&self.repo_path("/labels"), &body).await;
        let raw = self.explain_mirror(result, MIRROR_WRITES).await?;
        Ok(raw.into_model())
    }

    async fn delete_label(&self, name: &str) -> Result<()> {
        let result = self
            .http
            .delete(&self.repo_path(&format!("/labels/{}", encode_segment(name))))
            .await;
        self.explain_mirror(result, MIRROR_WRITES).await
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
        existing_sha: Option<&str>,
    ) -> Result<()> {
        self.commit_file(path, branch, Some(content), message, existing_sha)
            .await
    }

    async fn delete_file(
        &self,
        path: &str,
        branch: &str,
        message: &str,
        existing_sha: Option<&str>,
    ) -> Result<()> {
        self.commit_file(path, branch, None, message, existing_sha)
            .await
    }
}

/// Cursor Origin namespace (team or user) owner provider.
pub struct CursorOriginOwner {
    http: HttpClient,
    owner_ref: OwnerRef,
}

impl CursorOriginOwner {
    pub fn new(owner_ref: OwnerRef, opts: &ClientOptions) -> Result<Self> {
        let http = make_http(
            &owner_ref.api_base_url,
            &owner_ref.host,
            owner_ref.is_default_host,
            opts,
        )?;
        Ok(Self { http, owner_ref })
    }

    fn repos_path(&self) -> String {
        format!("/repos/{}", encode_segment(&self.owner_ref.name))
    }
}

#[async_trait]
impl ForgeOwner for CursorOriginOwner {
    fn forge(&self) -> ForgeKind {
        ForgeKind::CursorOrigin
    }

    fn name(&self) -> &str {
        &self.owner_ref.name
    }

    fn open_repository(&self, owner: &str, name: &str) -> Result<Repository> {
        let provider = CursorOriginRepository {
            http: self.http.clone(),
            repo_ref: self.owner_ref.repo_ref_with_owner(owner, name),
            author: OnceCell::new(),
        };
        Ok(Repository::new(Arc::new(provider)))
    }

    /// Origin has no public profiles: only namespaces the token's user can list are found.
    async fn get_user(&self) -> Result<User> {
        let wanted = &self.owner_ref.name;
        let found =
            paginate::<NamespacesPage>(&self.http, "/namespaces", &[], PAGE_SIZE, Some(1), |n| {
                n.namespace.slug.eq_ignore_ascii_case(wanted)
            })
            .await?;
        found
            .into_iter()
            .next()
            .map(|n| user_stub(n.namespace.slug))
            .ok_or_else(|| {
                Error::NotFound(format!(
                    "namespace '{wanted}' is not among those the current user can list"
                ))
            })
    }

    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        let listed = paginate::<RepositoriesPage>(
            &self.http,
            &self.repos_path(),
            &[],
            page_size(opts.limit),
            opts.limit,
            |_| true,
        )
        .await;
        let raw = match listed {
            // The owner listing is for user tokens; an app installation token lists the
            // repositories it was granted.
            Err(denied @ Error::Auth(_)) => paginate::<RepositoriesPage>(
                &self.http,
                "/installation/repos",
                &[],
                PAGE_SIZE,
                opts.limit,
                |r| {
                    r.owner
                        .as_ref()
                        .is_some_and(|o| o.slug.eq_ignore_ascii_case(&self.owner_ref.name))
                },
            )
            .await
            .map_err(|e| match e {
                // Not an installation token either: the owner listing's answer says more.
                Error::Auth(_) => denied,
                other => other,
            })?,
            other => other?,
        };
        Ok(raw
            .into_iter()
            .map(|r| r.into_model(&self.owner_ref.web_base_url, &self.owner_ref.name))
            .collect())
    }

    /// Origin has no public repositories: `private: false` is refused rather than answered with an
    /// `internal` (team-readable) one.
    async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo> {
        if !req.description.trim().is_empty() {
            return Err(not_supported("repository descriptions"));
        }
        if !req.private {
            return Err(not_supported(
                "public repositories (create it with private = true)",
            ));
        }
        let raw: OriginRepo = self
            .http
            .post_json(
                &self.repos_path(),
                &json!({ "name": req.name, "visibility": "private" }),
            )
            .await?;
        Ok(raw.into_model(&self.owner_ref.web_base_url, &self.owner_ref.name))
    }

    async fn delete_repository(&self, name: &str) -> Result<()> {
        self.http
            .delete(&format!("{}/{}", self.repos_path(), encode_segment(name)))
            .await
    }
}
