#[cfg(test)]
mod tests;
mod types;

use std::collections::{BinaryHeap, HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use tokio::task::JoinSet;

use crate::error::{Error, Result};
use crate::head::{confirm_head, confirm_if_expected, explain_refusal};
use crate::http::{
    AuthScheme, HttpClient, cli_host, encode_file_path, encode_segment, resolve_token, search_value,
};
use crate::model::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitStatus,
    CommitStatusState, CompareResult, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DiffFile, DispatchWorkflow,
    DispatchedRun, FileContent, FileEntry, FileKind, ForgeKind, GetLatestReleaseOpts, Issue,
    IssueState, IssueStateFilter, Label, LanguageStats, ListCommitsOpts, ListContributorsOpts,
    ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts,
    ListWorkflowRunsOpts, MergeMethod, MergePullRequest, Milestone, PullRequest, PullRequestState,
    PullRequestStateFilter, RateLimit, Reaction, Release, RepoInfo, ReviewEvent, ReviewLineComment,
    ReviewThread, SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts, SubmitReview, Tag,
    UpdateIssue, UpdatePullRequest, UploadReleaseAsset, User, Workflow, WorkflowArtifact,
    WorkflowJob, WorkflowRun, normalize_reaction_content,
};
use crate::repository::Repository;
use crate::review::check_count;
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};
use types::*;

/// Most rows the forge gives on one page; `GET /commits` gives no more at all.
const PAGE_SIZE: usize = 100;
/// Parallel requests of a method that has to read many single items.
const FAN_OUT: usize = 8;
/// How far `get_commit_status` looks back through the CI runs of the repository.
const MAX_RUN_PAGES: usize = 30;
/// Keeps a search from running on if the forge ignored `page`. It finds at most 1,000 lines of code
/// or 10,000 commits of a repository.
const MAX_SEARCH_PAGES: usize = 1000;
/// Lines of a job log per request. The forge answers 1,000 when no range is given.
const LOG_LINES: usize = 10_000;
/// Before the files and the diff are read again after a push.
const DETAILS_DELAY: Duration = Duration::from_millis(500);
/// A Git pack with no objects, which is what `git push` sends for a new ref to an existing commit:
/// the header (`PACK`, version 2, 0 objects) and its SHA-1.
const EMPTY_PACK: &[u8] =
    b"PACK\0\0\0\x02\0\0\0\0\x02\x9d\x08\x82\x3b\xd8\xa8\xea\xb5\x10\xad\x6a\xc7\x5c\x82\x3c\xfd\x3e\xd3\x1e";
/// The same for a repository with SHA-256 object ids, where the checksum is a SHA-256.
const EMPTY_PACK_SHA256: &[u8] =
    b"PACK\0\0\0\x02\0\0\0\0\x7e\xd8\x90\xd8\xa4\x57\x60\xf3\xee\xcf\x73\x04\x5b\x1d\x10\x47\x08\x5a\xf4\x77\x6d\xc6\x83\xd7\x8e\xac\x82\x20\x3d\xf1\x99\x3f";

fn not_supported(feature: &'static str) -> Error {
    Error::NotSupported {
        feature,
        forge: ForgeKind::TanStackSource,
    }
}

/// SHA-1 (40) or SHA-256 (64) object id: a repository has one of the two formats for good.
fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The id Git gives a file with these bytes in the repository of `commit`.
fn blob_id(bytes: &[u8], commit: &str) -> String {
    fn digest<D: Digest>(bytes: &[u8]) -> String {
        let mut hasher = D::new();
        hasher.update(format!("blob {}\0", bytes.len()));
        hasher.update(bytes);
        hex(&hasher.finalize())
    }
    if commit.len() == 64 {
        digest::<Sha256>(bytes)
    } else {
        digest::<Sha1>(bytes)
    }
}

/// Follows the `next` cursors of one listing and refuses to run in circles.
#[derive(Default)]
struct Cursor {
    current: Option<String>,
    seen: HashSet<String>,
}

impl Cursor {
    fn query(&self, base: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
        let mut query = base.to_vec();
        if let Some(ref cursor) = self.current {
            query.push(("cursor", cursor.clone()));
        }
        query
    }

    /// Move to the page after this one; `false` after the last page.
    fn advance(&mut self, next: Option<String>, path: &str) -> Result<bool> {
        let Some(next) = next.filter(|n| !n.is_empty()) else {
            return Ok(false);
        };
        if !self.seen.insert(next.clone()) {
            return Err(Error::Validation(format!(
                "TanStack Source returned a repeated pagination cursor for '{path}'"
            )));
        }
        self.current = Some(next);
        Ok(true)
    }
}

/// Read pages until `limit` matching items were collected or the last page was read.
async fn paginate<T, F>(
    http: &HttpClient,
    path: &str,
    query: &[(&'static str, String)],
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
    let mut cursor = Cursor::default();
    loop {
        let page: Page<T> = http.get_json(path, &cursor.query(query)).await?;
        for item in page.items {
            if predicate(&item) {
                results.push(item);
                if limit.is_some_and(|max| results.len() >= max) {
                    return Ok(results);
                }
            }
        }
        if !cursor.advance(page.next, path)? {
            return Ok(results);
        }
    }
}

/// Run `task` for every item, at most [`FAN_OUT`] at a time, and keep the order of the items.
async fn fan_out<T, R, F, Fut>(items: Vec<T>, task: F) -> Result<Vec<R>>
where
    R: Send + 'static,
    F: Fn(T) -> Fut,
    Fut: Future<Output = Result<R>> + Send + 'static,
{
    let mut results: Vec<(usize, R)> = Vec::with_capacity(items.len());
    let mut waiting = items.into_iter().enumerate();
    let mut running = JoinSet::new();
    loop {
        while running.len() < FAN_OUT
            && let Some((index, item)) = waiting.next()
        {
            let work = task(item);
            running.spawn(async move { (index, work.await) });
        }
        let Some(joined) = running.join_next().await else {
            break;
        };
        let (index, result) = joined.map_err(std::io::Error::other)?;
        results.push((index, result?));
    }
    results.sort_by_key(|(index, _)| *index);
    Ok(results.into_iter().map(|(_, result)| result).collect())
}

fn make_http(
    api_base_url: &str,
    host: &str,
    is_default_host: bool,
    opts: &ClientOptions,
) -> Result<HttpClient> {
    // A login of the `src` CLI is for one port of a host.
    let authority = cli_host(ForgeKind::TanStackSource, api_base_url);
    let token = resolve_token(
        ForgeKind::TanStackSource,
        authority.as_deref().unwrap_or(host),
        is_default_host,
        opts,
    );
    HttpClient::new(
        api_base_url,
        AuthScheme::Bearer,
        token,
        HeaderMap::new(),
        opts,
    )
}

/// The profile of an organization, or what is known of a person: no route gives the profile of
/// another user, so that one has only the name and the addresses built from it.
async fn owner_profile(http: &HttpClient, web: &str, name: &str) -> Result<User> {
    let path = format!("/orgs/{}", encode_segment(name));
    match http.get_json::<SrcOrg>(&path, &[]).await {
        Ok(org) => Ok(org.into_model(web)),
        Err(Error::NotFound(_)) => {
            // 404 for a name that is neither a user nor an organization.
            let _: Vec<SrcRepo> = http
                .get_json("/repos", &[("owner", name.to_string())])
                .await?;
            Ok(user(web, name))
        }
        Err(e) => Err(e),
    }
}

/// TanStack Source (`https://source.tanstack.com`) repository provider.
///
/// Targets the REST API v1 in its beta of 2026-12-27 (`/api/v1`, documented in `/llms.txt`) with
/// Bearer auth and `cursor` / `next` pagination.
///
/// - The web and Git addresses name the owner `@owner`, the API `owner`; [`RepoRef::owner`] is the
///   plain name.
/// - A public repository can have private pull requests and issues. The forge gives them only to a
///   caller who may read them, among the public ones; `visibility` tells them apart, also in
///   lists. A private pull request has its branch in a companion repository, which a single read
///   names as `head_repo`. This provider never opens one. A merge can make one public: a setting of
///   the repository (`publishPrivatePullsOnMerge`, off by default) does so after every merge.
/// - Rows of `list_issues`, `search_issues` and `list_pull_requests` have an empty `body`: the
///   forge leaves it out of lists.
/// - Branches and tags come from the Git server, since the REST API lists only their names.
pub struct TanStackSourceRepository {
    http: HttpClient,
    repo_ref: RepoRef,
}

impl TanStackSourceRepository {
    pub fn new(repo_ref: RepoRef, opts: &ClientOptions) -> Result<Self> {
        let http = make_http(
            &repo_ref.api_base_url,
            &repo_ref.host,
            repo_ref.is_default_host,
            opts,
        )?;
        Ok(Self { http, repo_ref })
    }

    /// The repository on the web server, for requests.
    fn web_path(&self) -> String {
        format!(
            "{}/@{}/{}",
            self.repo_ref.web_base_url,
            encode_segment(&self.repo_ref.owner),
            encode_segment(&self.repo_ref.name)
        )
    }

    fn site(&self) -> Site<'_> {
        Site {
            web: &self.repo_ref.web_base_url,
            owner: &self.repo_ref.owner,
            name: &self.repo_ref.name,
        }
    }

    fn repo_path(&self, suffix: &str) -> String {
        format!(
            "/repos/{}/{}{suffix}",
            encode_segment(&self.repo_ref.owner),
            encode_segment(&self.repo_ref.name)
        )
    }

    /// Send a write whose answer is not needed to know that it succeeded. The forge refuses with
    /// an error status, so an answer that is not JSON is `null`, not a failure.
    async fn write(&self, method: &str, path: &str, body: &Value) -> Result<Value> {
        write(&self.http, method, path, body).await
    }

    /// `POST` something new and read its id from the answer.
    async fn create<T: DeserializeOwned>(&self, path: &str, body: &Value) -> Result<T> {
        let answer = self.write("POST", path, body).await?;
        serde_json::from_value(answer).map_err(|e| Error::Decode {
            context: path.to_string(),
            message: format!("it was created, but the answer does not name it: {e}"),
        })
    }

    async fn repo_detail(&self) -> Result<SrcRepo> {
        self.http.get_json(&self.repo_path(""), &[]).await
    }

    // ---- commits and refs ----

    /// At most [`PAGE_SIZE`] commits, newest first, from `git_ref` (or the default branch).
    async fn commit_page(
        &self,
        git_ref: Option<&str>,
        path: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SrcCommit>> {
        let mut query = vec![("limit", limit.clamp(1, PAGE_SIZE).to_string())];
        if let Some(r) = git_ref {
            query.push(("ref", r.to_string()));
        }
        if let Some(p) = path {
            query.push(("path", p.trim_matches('/').to_string()));
        }
        self.http
            .get_json(&self.repo_path("/commits"), &query)
            .await
    }

    /// The commit at the tip of a branch, a tag or a (short) commit id.
    async fn tip(&self, git_ref: &str) -> Result<SrcCommit> {
        self.commit_page(Some(git_ref), None, 1)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| Error::NotFound(format!("'{git_ref}' has no commit")))
    }

    async fn resolve_commit(&self, git_ref: &str) -> Result<String> {
        if is_oid(git_ref) {
            return Ok(git_ref.to_ascii_lowercase());
        }
        Ok(self.tip(git_ref).await?.sha)
    }

    /// Commits that pass `keep`, newest first. `GET /commits` has no cursor and stops at 100, so
    /// the rest of the history is walked over the parents: the newest commit that is reachable
    /// and not given yet comes next, and an unknown one is read with the 100 commits below it.
    async fn walk_commits(
        &self,
        git_ref: Option<&str>,
        limit: Option<usize>,
        since: Option<DateTime<Utc>>,
        keep: impl Fn(&SrcCommit) -> bool,
    ) -> Result<Vec<SrcCommit>> {
        let wanted = limit.unwrap_or(usize::MAX);
        if wanted == 0 {
            return Ok(Vec::new());
        }
        let mut results: Vec<SrcCommit> = Vec::new();
        let mut given: HashSet<String> = HashSet::new();
        let mut known: HashMap<String, SrcCommit> = HashMap::new();
        let mut heads: BinaryHeap<(Option<DateTime<Utc>>, String)> = BinaryHeap::new();
        let mut too_old = 0;

        let first = self.commit_page(git_ref, None, PAGE_SIZE).await?;
        let is_complete = first.len() < PAGE_SIZE;
        let mut open: Vec<String> = Vec::new();
        for commit in first {
            given.insert(commit.sha.clone());
            open.extend(commit.parents.iter().cloned());
            if since.is_some_and(|s| commit.authored_at().is_some_and(|at| at < s)) {
                too_old += 1;
            }
            if keep(&commit) {
                results.push(commit);
                if results.len() >= wanted {
                    return Ok(results);
                }
            }
        }
        if is_complete {
            return Ok(results);
        }
        loop {
            for parent in std::mem::take(&mut open) {
                if !given.insert(parent.clone()) {
                    continue;
                }
                if !known.contains_key(&parent) {
                    for commit in self.commit_page(Some(&parent), None, PAGE_SIZE).await? {
                        known.entry(commit.sha.clone()).or_insert(commit);
                    }
                }
                if let Some(commit) = known.get(&parent) {
                    heads.push((commit.authored_at(), parent));
                }
            }
            // Author dates are not in strict order, so one old commit does not end the walk.
            if too_old >= PAGE_SIZE {
                return Ok(results);
            }
            let Some(commit) = heads.pop().and_then(|(_, sha)| known.remove(&sha)) else {
                return Ok(results);
            };
            open.extend(commit.parents.iter().cloned());
            if since.is_some_and(|s| commit.authored_at().is_some_and(|at| at < s)) {
                too_old += 1;
            } else {
                too_old = 0;
            }
            if keep(&commit) {
                results.push(commit);
                if results.len() >= wanted {
                    return Ok(results);
                }
            }
        }
    }

    /// The refs below `prefix` with their commits. The REST API names the branches and tags
    /// without commits, so they come from the advertisement of the Git server, which takes the
    /// same Bearer token.
    async fn git_refs(&self, prefix: &str) -> Result<Vec<GitRef>> {
        let url = format!("{}.git/info/refs", self.web_path());
        let raw = self
            .http
            .get_bytes(&url, &[("service", "git-upload-pack".to_string())])
            .await?;
        parse_ref_advertisement(&raw, prefix).ok_or_else(|| Error::Decode {
            context: url,
            message: "not a complete Git ref advertisement".to_string(),
        })
    }

    /// The patterns of the branch rules, or none where the caller may not read them.
    async fn branch_rules(&self) -> Result<Vec<SrcBranchRule>> {
        match self.http.get_json(&self.repo_path("/ci/rules"), &[]).await {
            Err(Error::Auth(_) | Error::NotFound(_)) => Ok(Vec::new()),
            other => other,
        }
    }

    /// Create `git_ref` at `sha`. No route makes a plain branch or tag, so this is a push: an
    /// upload in parts whose pack is empty, as the commit is in the repository already.
    async fn push_new_ref(&self, git_ref: &str, sha: &str) -> Result<()> {
        let pack = if sha.len() == 64 {
            EMPTY_PACK_SHA256
        } else {
            EMPTY_PACK
        };
        let uploads = self.repo_path("/git/uploads");
        let upload: SrcUpload = self.http.post_json(&uploads, &json!({})).await?;
        let upload = format!("{uploads}/{}", encode_segment(&upload.id));
        let sent: Result<Value> = self
            .http
            .put_bytes(
                &format!("{upload}/parts/1"),
                &[],
                "application/octet-stream",
                pack.to_vec(),
            )
            .await;
        if let Err(e) = sent {
            // Best effort: the forge drops an upload that nobody finishes after an hour.
            let _ = self.http.delete(&upload).await;
            return Err(e);
        }
        let body = json!({
            "parts": 1,
            "updates": [{ "ref": git_ref, "old": null, "new": sha }],
        });
        let answer = self
            .write("POST", &format!("{upload}/finish"), &body)
            .await?;
        let pushed = serde_json::from_value::<SrcPushResult>(answer)
            .unwrap_or_default()
            .refs
            .into_iter()
            .find(|r| r.name == git_ref);
        let reason = match pushed {
            Some(pushed) if pushed.ok => return Ok(()),
            Some(refused) => refused.error,
            // The answer does not tell, the ref does.
            None if self.tip(git_ref).await.is_ok_and(|tip| tip.sha == sha) => return Ok(()),
            None => None,
        };
        Err(Error::Validation(format!(
            "TanStack Source did not create '{git_ref}': {}",
            reason.as_deref().unwrap_or("no reason given")
        )))
    }

    // ---- files ----

    async fn contents(&self, path: &str, git_ref: Option<&str>) -> Result<SrcContents> {
        contents(&self.http, &self.repo_path("/contents"), path, git_ref).await
    }

    // ---- issues, comments and reactions ----

    /// An issue or a pull request with its whole timeline.
    async fn raw_issue(&self, number: u64) -> Result<SrcIssue> {
        let path = self.repo_path(&format!("/issues/{number}"));
        let mut cursor = Cursor::default();
        let mut issue: SrcIssue = self.http.get_json(&path, &[]).await?;
        while cursor.advance(issue.next.take(), &path)? {
            let page: SrcIssue = self.http.get_json(&path, &cursor.query(&[])).await?;
            issue.timeline.extend(page.timeline);
            issue.next = page.next;
        }
        issue.count_comments();
        Ok(issue)
    }

    fn item_page(&self, number: u64, is_pr: bool) -> String {
        let route = if is_pr { "pull" } else { "issues" };
        format!("{}/{route}/{number}", self.site().repo_url())
    }

    async fn comments(&self, number: u64, is_pr: bool) -> Result<Vec<Comment>> {
        let page = self.item_page(number, is_pr);
        Ok(self
            .raw_issue(number)
            .await?
            .timeline
            .into_iter()
            .filter(SrcTimelineEntry::is_conversation)
            .filter_map(|e| e.into_comment(self.site(), &page))
            .collect())
    }

    /// A comment, a review or a line comment as the timeline has it after `body` was written to it.
    /// `None` when that cannot be read, or when screening holds the comment back.
    async fn written_comment(
        &self,
        number: u64,
        is_pr: bool,
        id: &str,
        body: &str,
    ) -> Option<Comment> {
        let issue = self.raw_issue(number).await.ok()?;
        let entry = issue
            .timeline
            .into_iter()
            .find(|e| e.id.is_some_and(|i| i.to_string() == id))?;
        // Screening may also show a held comment without its text.
        let is_withheld = entry.is_withheld();
        let mut comment = entry.into_comment(self.site(), &self.item_page(number, is_pr))?;
        if is_withheld {
            comment.body = body.to_string();
        }
        Some(comment)
    }

    /// What was posted, whose answer is only its id. It exists at this point, so this never fails:
    /// without the timeline it is built from what was sent.
    async fn posted_comment(
        &self,
        number: u64,
        is_pr: bool,
        id: u64,
        body: &str,
        reply_to: Option<u64>,
    ) -> Comment {
        let id = id.to_string();
        if let Some(comment) = self.written_comment(number, is_pr, &id, body).await {
            return comment;
        }
        #[derive(serde::Deserialize)]
        struct Viewer {
            username: String,
        }
        // A token that is limited to repositories may not read its account.
        let author = match self.http.get_json::<Viewer>("/user", &[]).await {
            Ok(viewer) => self.site().user(&viewer.username),
            Err(_) => unknown_user(),
        };
        Comment {
            url: Some(format!("{}#comment-{id}", self.item_page(number, is_pr))),
            id,
            body: body.to_string(),
            author,
            created_at: Utc::now(),
            updated_at: None,
            reply_to: reply_to.map(|r| r.to_string()),
        }
    }

    async fn add_comment(&self, number: u64, is_pr: bool, body: &str) -> Result<Comment> {
        let path = self.repo_path(&format!("/issues/{number}/comments"));
        let created: SrcCreatedComment = self.create(&path, &json!({ "body": body })).await?;
        Ok(self
            .posted_comment(number, is_pr, created.id, body, None)
            .await)
    }

    fn comment_path(&self, comment_id: &str) -> String {
        self.repo_path(&format!("/issues/comments/{}", encode_segment(comment_id)))
    }

    /// A comment that the timeline does not show can be edited all the same. Its author and its
    /// time are then unknown (empty, and 1970 as for other missing times): the caller may edit the
    /// comments of others.
    async fn edit_comment(
        &self,
        number: u64,
        is_pr: bool,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        self.write(
            "PATCH",
            &self.comment_path(comment_id),
            &json!({ "body": body }),
        )
        .await?;
        let edited = self.written_comment(number, is_pr, comment_id, body).await;
        Ok(edited.unwrap_or_else(|| Comment {
            id: comment_id.to_string(),
            body: body.to_string(),
            author: unknown_user(),
            created_at: Default::default(),
            updated_at: Some(Utc::now()),
            reply_to: None,
            url: Some(format!(
                "{}#comment-{comment_id}",
                self.item_page(number, is_pr)
            )),
        }))
    }

    async fn reactions(&self, subject: &str) -> Result<Vec<Reaction>> {
        let raw: Vec<SrcReaction> = self
            .http
            .get_json(&format!("{subject}/reactions"), &[])
            .await?;
        Ok(raw
            .into_iter()
            .flat_map(|r| r.into_models(self.site()))
            .collect())
    }

    async fn react(&self, subject: &str, content: &str) -> Result<Reaction> {
        let content = normalize_reaction_content(content);
        self.http
            .post_empty(
                &format!("{subject}/reactions"),
                Some(&json!({ "content": content })),
            )
            .await?;
        Ok(Reaction {
            id: None,
            content,
            user: None,
            created_at: None,
        })
    }

    async fn unreact(&self, subject: &str, reaction: &str) -> Result<()> {
        let content = normalize_reaction_content(reaction);
        self.http
            .delete(&format!("{subject}/reactions/{}", encode_segment(&content)))
            .await
    }

    /// Issues and pull requests share their numbers, and most of their routes.
    fn item_path(&self, number: u64) -> String {
        self.repo_path(&format!("/issues/{number}"))
    }

    async fn list_raw_issues(
        &self,
        state: IssueStateFilter,
        labels: &[String],
        search: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<Issue>> {
        let mut query = vec![("state", state_filter(state).to_string())];
        // The route takes one label, the rest are matched here.
        if let Some(first) = labels.first() {
            query.push(("label", first.clone()));
        }
        if let Some(text) = search {
            query.push(("query", text.to_string()));
        }
        let raw: Vec<SrcIssue> = paginate(
            &self.http,
            &self.repo_path("/issues"),
            &query,
            limit,
            |i: &SrcIssue| {
                labels
                    .iter()
                    .all(|wanted| i.labels.iter().any(|l| l.eq_ignore_ascii_case(wanted)))
            },
        )
        .await?;
        Ok(raw.into_iter().map(|i| i.into_model(self.site())).collect())
    }

    /// Replace the labels and the assignees, each on its own route and whether or not the other
    /// one succeeds. `None` leaves them as they are.
    async fn set_labels_and_assignees(
        &self,
        number: u64,
        labels: Option<&[String]>,
        assignees: Option<&[String]>,
    ) -> (Result<()>, Result<()>) {
        let set = async |field: &str, names: Option<&[String]>| match names {
            Some(names) => {
                let path = format!("{}/{field}", self.item_path(number));
                self.http.put_empty(&path, &json!({ field: names })).await
            }
            None => Ok(()),
        };
        (
            set("labels", labels).await,
            set("assignees", assignees).await,
        )
    }

    // ---- pull requests ----

    async fn raw_pull(&self, number: u64) -> Result<SrcPull> {
        self.http
            .get_json(&self.repo_path(&format!("/pulls/{number}")), &[])
            .await
    }

    async fn raw_details(&self, number: u64, kind: &str) -> Result<SrcPullDetails> {
        let path = self.repo_path(&format!("/pulls/{number}/{kind}"));
        self.http.get_json(&path, &[]).await
    }

    /// The diff of a pull request and, on request, its files, of the head that its detail reports.
    /// The answers name their commits themselves, so those of another head are noticed.
    async fn pull_details(
        &self,
        number: u64,
        with_files: bool,
    ) -> Result<(SrcPullDetails, Option<SrcPullDetails>)> {
        let mut first = true;
        loop {
            let files = async {
                if with_files {
                    self.raw_details(number, "files").await.map(Some)
                } else {
                    Ok(None)
                }
            };
            let diff = self.raw_details(number, "diff");
            let (pull, diff, files) = tokio::try_join!(self.raw_pull(number), diff, files)?;
            // Nothing can be merged unseen any more once it is closed.
            let head = pull.head_sha.filter(|_| pull.state == "open");
            let head = head.unwrap_or_default();
            let other = [Some(&diff), files.as_ref()]
                .into_iter()
                .flatten()
                .filter_map(|d| d.head_sha.as_deref())
                .find(|shown| !head.is_empty() && !shown.is_empty() && *shown != head);
            let Some(shown) = other else {
                return Ok((diff, files));
            };
            if !first {
                return Err(Error::Validation(format!(
                    "TanStack Source still shows {shown}, but the head of pull request #{number} \
                     is {head}; try again in a moment"
                )));
            }
            first = false;
            tokio::time::sleep(DETAILS_DELAY).await;
        }
    }

    async fn review_comment(
        &self,
        number: u64,
        body: &Value,
        text: &str,
        reply_to: Option<u64>,
    ) -> Result<Comment> {
        let path = self.repo_path(&format!("/pulls/{number}/comments"));
        let created: SrcCreatedComment = self.create(&path, body).await?;
        Ok(self
            .posted_comment(number, true, created.id, text, reply_to)
            .await)
    }

    // ---- releases ----

    fn release_path(&self, tag: &str) -> String {
        self.repo_path(&format!("/releases/tags/{}", encode_segment(tag)))
    }

    // ---- CI ----

    fn run_path(&self, run_id: &str) -> String {
        self.repo_path(&format!("/ci/runs/{}", encode_segment(run_id)))
    }

    async fn raw_workflow(&self, workflow: &str) -> Result<SrcWorkflow> {
        self.http
            .get_json(
                &self.repo_path(&format!("/ci/workflows/{}", encode_segment(workflow))),
                &[],
            )
            .await
    }

    /// The name of a workflow, which the run routes need, from its name or its file.
    async fn workflow_name(&self, workflow: &str) -> Result<String> {
        if workflow.contains('/') || workflow.ends_with(".ts") {
            return Ok(self.raw_workflow(workflow).await?.name);
        }
        Ok(workflow.to_string())
    }

    /// The newest CI run of each workflow on `sha`, per event and pull request, and whether every
    /// run of the commit was seen.
    ///
    /// Runs cannot be filtered by commit. They come newest first, and a commit has no run from
    /// before it was written, so its author date (less a day, for clocks that are off) ends the
    /// search.
    async fn commit_runs(&self, sha: &str) -> Result<(Vec<SrcRun>, bool)> {
        let path = self.repo_path(&format!("/commits/{sha}"));
        let written = match self.http.get_json::<SrcCommit>(&path, &[]).await {
            Ok(commit) => commit
                .authored_at()
                .and_then(|at| at.checked_sub_signed(TimeDelta::days(1))),
            Err(Error::NotFound(_)) => None,
            Err(e) => return Err(e),
        };
        let path = self.repo_path("/ci/runs");
        let query = [("limit", PAGE_SIZE.to_string())];
        let mut cursor = Cursor::default();
        let mut runs: Vec<SrcRun> = Vec::new();
        let mut seen: HashSet<(String, String, Option<u64>)> = HashSet::new();
        for _ in 0..MAX_RUN_PAGES {
            let page: Page<SrcRun> = self.http.get_json(&path, &cursor.query(&query)).await?;
            let is_past = page
                .items
                .last()
                .and_then(|r| r.created_at)
                .zip(written)
                .is_some_and(|(run, commit)| run < commit);
            for run in page.items {
                if run.head_sha.as_deref() == Some(sha)
                    && seen.insert((run.workflow.clone(), run.event.clone(), run.pull_number))
                {
                    runs.push(run);
                }
            }
            if !cursor.advance(page.next, &path)? || is_past {
                return Ok((runs, true));
            }
        }
        Ok((runs, false))
    }
}

/// Send a write and take any success for one, whatever its answer looks like.
async fn write(http: &HttpClient, method: &str, path: &str, body: &Value) -> Result<Value> {
    unless_unreadable(http.request_json(method, path, Some(body)).await, path)
}

/// A success of `path` whose answer is not JSON, as `null`.
fn unless_unreadable(answer: Result<Value>, path: &str) -> Result<Value> {
    match answer {
        // The context of an error status is the status.
        Err(Error::Decode { ref context, .. }) if context == path => Ok(Value::Null),
        answer => answer,
    }
}

/// The forge's answer to a write that succeeded, or what was sent if the answer is unreadable.
fn answer_or_sent<T: DeserializeOwned>(answer: Value, sent: Value) -> Result<T> {
    serde_json::from_value(answer)
        .or_else(|_| serde_json::from_value(sent))
        .map_err(|e| Error::Decode {
            context: "the answer to a write that succeeded".to_string(),
            message: e.to_string(),
        })
}

/// `GET .../contents/{path}`.
async fn contents(
    http: &HttpClient,
    base: &str,
    path: &str,
    git_ref: Option<&str>,
) -> Result<SrcContents> {
    let query: Vec<(&str, String)> = git_ref
        .map(|r| ("ref", r.to_string()))
        .into_iter()
        .collect();
    let path = format!("{base}/{}", encode_file_path(path));
    http.get_json(&path, &query).await
}

/// A line comment about `commit`, which must be the head.
fn line_comment(comment: &ReviewLineComment, commit: &str) -> Value {
    let mut body = json!({
        "path": comment.path,
        "side": if comment.is_old_side() { "old" } else { "new" },
        "line": comment.line,
        "commitId": commit,
        "body": comment.body,
    });
    if let Some(start) = comment.range_start() {
        body["startLine"] = json!(start);
    }
    body
}

#[async_trait]
impl ForgeRepository for TanStackSourceRepository {
    fn forge(&self) -> ForgeKind {
        ForgeKind::TanStackSource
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
        // Only the search counts forks.
        let found: Result<Page<SrcFoundRepo>> = self
            .http
            .get_json(
                "/search/repos",
                &[
                    ("q", raw.name.clone()),
                    ("owner", raw.owner.clone()),
                    ("match", "name".to_string()),
                    ("includeForks", "include".to_string()),
                    ("limit", PAGE_SIZE.to_string()),
                ],
            )
            .await;
        let forks = found
            .ok()
            .and_then(|page| {
                page.items
                    .into_iter()
                    .find(|r| r.owner == raw.owner && r.name == raw.name)
            })
            .map_or(0, |r| r.fork_count);
        Ok(raw.into_model(self.site().web, forks))
    }

    async fn get_owner_user(&self) -> Result<User> {
        owner_profile(&self.http, self.site().web, &self.repo_ref.owner).await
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

    /// The check runs of the commit (jobs of CI workflows, hidden workflows, and the checks synced
    /// from GitHub) plus every CI run on it that is not green. A run that waits for an approval,
    /// failed before its first job or was cancelled in the queue has no check runs, so the check
    /// runs alone would show a commit as passed whose CI never ran.
    ///
    /// The required checks of a pull request (`GET /pulls/{n}/checks`) are the merge gate of its
    /// base branch, not a property of the commit, and are not part of this.
    async fn get_commit_status(&self, git_ref: &str) -> Result<CommitStatus> {
        let sha = self.resolve_commit(git_ref).await?;
        // One array with every run of the commit; the route has no pages.
        let check_runs: Vec<SrcCheckRun> = self
            .http
            .get_json(&self.repo_path("/check-runs"), &[("sha", sha.clone())])
            .await?;
        let (runs, is_complete) = self.commit_runs(&sha).await?;
        let checks: Vec<_> = check_runs
            .into_iter()
            .filter(|r| !r.superseded)
            .map(|r| r.into_model(self.site()))
            .chain(
                runs.into_iter()
                    .filter(|r| r.state() != CommitStatusState::Success)
                    .map(|r| r.into_check(self.site())),
            )
            .collect();
        let has = |state| checks.iter().any(|c| c.state == state);
        let state = if has(CommitStatusState::Error) {
            CommitStatusState::Error
        } else if has(CommitStatusState::Failure) {
            CommitStatusState::Failure
        } else if has(CommitStatusState::Pending) {
            CommitStatusState::Pending
        } else if has(CommitStatusState::Unknown) || checks.is_empty() || !is_complete {
            CommitStatusState::Unknown
        } else {
            CommitStatusState::Success
        };
        Ok(CommitStatus { sha, state, checks })
    }

    async fn get_branch(&self, name: &str) -> Result<Branch> {
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        let full_ref = format!("refs/heads/{name}");
        let (tip, repo, rules) =
            tokio::try_join!(self.tip(&full_ref), self.repo_detail(), self.branch_rules())?;
        let commit = tip.into_model(self.site());
        Ok(Branch {
            name: name.to_string(),
            sha: commit.sha,
            protected: rules.iter().any(|r| rule_matches(&r.pattern, name)),
            default: repo.default_branch.as_deref() == Some(name),
            last_commit_date: commit.created_at,
            last_commit_message: Some(commit.message),
            last_commit_author: commit.author,
        })
    }

    async fn list_branches(&self) -> Result<Vec<Branch>> {
        let (refs, repo, rules) = tokio::try_join!(
            self.git_refs("refs/heads/"),
            self.repo_detail(),
            self.branch_rules()
        )?;
        Ok(refs
            .into_iter()
            .map(|r| Branch {
                protected: rules
                    .iter()
                    .any(|rule| rule_matches(&rule.pattern, &r.name)),
                default: repo.default_branch.as_deref() == Some(r.name.as_str()),
                name: r.name,
                sha: r.sha,
                last_commit_date: None,
                last_commit_message: None,
                last_commit_author: None,
            })
            .collect())
    }

    async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch> {
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        let sha = self.resolve_commit(base_commit).await?;
        self.push_new_ref(&format!("refs/heads/{name}"), &sha)
            .await?;
        // It exists now, also if it cannot be read back.
        Ok(self.get_branch(name).await.unwrap_or_else(|_| Branch {
            name: name.to_string(),
            sha,
            protected: false,
            default: false,
            last_commit_date: None,
            last_commit_message: None,
            last_commit_author: None,
        }))
    }

    async fn compare_branches(&self, _base: &str, _head: &str) -> Result<CompareResult> {
        Err(not_supported("compare_branches"))
    }

    async fn get_tag(&self, name: &str) -> Result<Tag> {
        let name = name.strip_prefix("refs/tags/").unwrap_or(name);
        let commit = self.tip(&format!("refs/tags/{name}")).await?;
        Ok(self.tag_model(name.to_string(), commit.sha))
    }

    async fn list_tags(&self) -> Result<Vec<Tag>> {
        Ok(self
            .git_refs("refs/tags/")
            .await?
            .into_iter()
            .map(|r| self.tag_model(r.name, r.sha))
            .collect())
    }

    async fn get_commit(&self, sha: &str) -> Result<Commit> {
        // The single route takes commit ids and tags, not branches.
        let sha = self.resolve_commit(sha).await?;
        let raw: SrcCommit = self
            .http
            .get_json(&self.repo_path(&format!("/commits/{sha}")), &[])
            .await?;
        Ok(raw.into_model(self.site()))
    }

    async fn list_commits(&self, opts: &ListCommitsOpts) -> Result<Vec<Commit>> {
        let author = opts.author.as_ref().map(|a| a.to_lowercase());
        let keep = |c: &SrcCommit| {
            let at = c.authored_at();
            opts.since.zip(at).is_none_or(|(since, at)| at >= since)
                && opts.until.zip(at).is_none_or(|(until, at)| at <= until)
                && author.as_deref().is_none_or(|needle| c.is_by(needle))
        };
        let branch = opts.branch.as_deref();
        let raw = if let Some(ref path) = opts.path {
            let page = self.commit_page(branch, Some(path), PAGE_SIZE).await?;
            let is_cut = page.len() >= PAGE_SIZE;
            let mut kept: Vec<SrcCommit> = page.into_iter().filter(|c| keep(c)).collect();
            if is_cut && opts.limit.is_none_or(|max| kept.len() < max) {
                return Err(Error::Validation(format!(
                    "TanStack Source lists only the newest {PAGE_SIZE} commits of a path; set a \
                     limit that they can fill"
                )));
            }
            kept.truncate(opts.limit.unwrap_or(PAGE_SIZE));
            kept
        } else {
            self.walk_commits(branch, opts.limit, opts.since, keep)
                .await?
        };
        Ok(raw.into_iter().map(|c| c.into_model(self.site())).collect())
    }

    /// Search needs a token that is not limited to repositories; the forge answers 30 a minute.
    async fn search_commits(&self, query: &str, opts: &SearchCommitsOpts) -> Result<Vec<Commit>> {
        let mut q = vec![("q", format!("repo:{} {query}", self.site().full_name()))];
        if let Some(ref r) = opts.branch {
            q.push(("ref", r.clone()));
        }
        if let Some(ref p) = opts.path {
            q.push(("path", p.trim_matches('/').to_string()));
        }
        let found: Vec<SrcFoundCommit> = self
            .search("/search/commits", &q, opts.limit, |c: &SrcFoundCommit| {
                let here = c.repository.as_ref().is_none_or(|r| r.is(self.site()));
                here.then_some(1)
            })
            .await?;
        Ok(found
            .into_iter()
            .take(opts.limit.unwrap_or(usize::MAX))
            .map(|c| c.into_model(self.site()))
            .collect())
    }

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        let clean = path.trim_matches('/');
        let file = self.contents(clean, git_ref).await?;
        if file.entries.is_some() {
            return Err(Error::Validation(format!("'{clean}' is a directory")));
        }
        // The forge decodes `content` as text. Its bytes are the file's only when nothing was
        // replaced, which a U+FFFD shows, or dropped (a byte order mark), which the length shows.
        let bytes = match file.content {
            Some(text)
                if !file.binary
                    && !file.truncated
                    && !text.contains('\u{fffd}')
                    && file.size == Some(text.len() as u64) =>
            {
                text.into_bytes()
            }
            _ => {
                let url = format!(
                    "{}/raw/{}/{}",
                    self.web_path(),
                    file.sha,
                    encode_file_path(clean)
                );
                self.http.get_bytes(&url, &[]).await?
            }
        };
        Ok(FileContent {
            path: clean.to_string(),
            // The answer names the commit, not the blob.
            sha: Some(blob_id(&bytes, &file.sha)),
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
        let root = self.contents(path, git_ref).await?;
        // Later reads name the commit, so a push in between cannot mix two trees.
        let commit = root.sha.clone();
        let mut level = vec![(path.trim_matches('/').to_string(), root)];
        let mut entries: Vec<FileEntry> = Vec::new();
        while !level.is_empty() {
            let mut dirs = Vec::new();
            for (dir, listing) in level {
                let Some(rows) = listing.entries else {
                    return Err(Error::Validation(format!("'{dir}' is not a directory")));
                };
                if listing.truncated {
                    return Err(Error::Validation(format!(
                        "TanStack Source lists only the first 1,000 entries of a folder, and \
                         '{dir}' has more"
                    )));
                }
                for entry in rows.into_iter().map(SrcEntry::into_model) {
                    if recursive && entry.kind == FileKind::Dir {
                        dirs.push(entry.path.clone());
                    }
                    entries.push(entry);
                }
            }
            level = fan_out(dirs, |dir| {
                let http = self.http.clone();
                let base = self.repo_path("/contents");
                let commit = commit.clone();
                async move {
                    let listing = contents(&http, &base, &dir, Some(&commit)).await?;
                    Ok((dir, listing))
                }
            })
            .await?;
        }
        Ok(entries)
    }

    /// Search needs a token that is not limited to repositories; the forge answers 30 a minute.
    async fn search_code(
        &self,
        query: &str,
        opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>> {
        let mut text = format!("repo:{}", self.site().full_name());
        if let Some(p) = opts.path.as_deref().map(|p| p.trim_matches('/'))
            && !p.is_empty()
        {
            text.push_str(&format!(" path:{}", search_value(p)));
        }
        if let Some(ext) = opts
            .extension
            .as_deref()
            .map(|e| e.trim().trim_start_matches('.'))
            && !ext.is_empty()
        {
            text.push_str(&format!(" extension:{}", search_value(ext)));
        }
        let mut q = vec![("q", format!("{text} {query}"))];
        if let Some(ref r) = opts.git_ref {
            q.push(("ref", r.clone()));
        }
        let files: Vec<SrcFoundFile> = self
            .search("/search/code", &q, opts.limit, |f: &SrcFoundFile| {
                let here = f.repository.as_ref().is_none_or(|r| r.is(self.site()));
                here.then(|| f.text_matches.len().max(1))
            })
            .await?;
        let mut results = Vec::new();
        for file in files {
            let name = file.path.rsplit('/').next().unwrap_or_default().to_string();
            let hit = |m: Option<SrcTextMatch>| {
                let (line, snippet, url) =
                    m.map_or((None, None, None), |m| (m.line, m.fragment, m.html_url));
                CodeSearchResult {
                    path: file.path.clone(),
                    name: name.clone(),
                    sha: file.sha.clone(),
                    git_ref: opts.git_ref.clone(),
                    line,
                    snippet,
                    url: url.or_else(|| file.html_url.clone()),
                }
            };
            if file.text_matches.is_empty() {
                results.push(hit(None));
            } else {
                results.extend(file.text_matches.into_iter().map(|m| hit(Some(m))));
            }
        }
        results.truncate(opts.limit.unwrap_or(usize::MAX));
        Ok(results)
    }

    async fn get_issue(&self, number: u64) -> Result<Issue> {
        Ok(self.raw_issue(number).await?.into_model(self.site()))
    }

    async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        self.list_raw_issues(opts.state, &opts.labels, None, opts.limit)
            .await
    }

    async fn search_issues(&self, query: &str, opts: &SearchIssuesOpts) -> Result<Vec<Issue>> {
        self.list_raw_issues(
            opts.state.unwrap_or(IssueStateFilter::All),
            &opts.labels,
            Some(query),
            opts.limit,
        )
        .await
    }

    /// Labels and assignees have routes of their own, which need more access than opening an issue.
    /// Those that are refused are missing in the result, as on GitHub: an error would hide that the
    /// issue exists.
    async fn create_issue(&self, req: &CreateIssue) -> Result<Issue> {
        let created: SrcCreatedItem = self
            .create(
                &self.repo_path("/issues"),
                &json!({ "title": req.title, "body": req.body }),
            )
            .await?;
        let number = created.number;
        let (labeled, assigned) = self
            .set_labels_and_assignees(
                number,
                (!req.labels.is_empty()).then_some(&req.labels),
                (!req.assignees.is_empty()).then_some(&req.assignees),
            )
            .await;
        for (what, result) in [("labels", &labeled), ("assignees", &assigned)] {
            if let Err(error) = result {
                tracing::warn!(number, %error, "the new issue did not get its {what}");
            }
        }
        match self.get_issue(number).await {
            Ok(issue) => Ok(issue),
            Err(_) => {
                let mut sent = json!({
                    "number": number,
                    "visibility": created.visibility,
                    "title": req.title,
                    "body": req.body,
                    "state": "open",
                    "createdAt": Utc::now().timestamp_millis(),
                });
                if labeled.is_ok() {
                    sent["labels"] = json!(req.labels);
                }
                if assigned.is_ok() {
                    sent["assignees"] = json!(req.assignees);
                }
                let sent: SrcIssue = answer_or_sent(Value::Null, sent)?;
                Ok(sent.into_model(self.site()))
            }
        }
    }

    /// An error names each part that failed, and says so when others were changed.
    async fn update_issue(&self, number: u64, req: &UpdateIssue) -> Result<Issue> {
        // Read first: after the write, a failed read must not look like a failed write.
        let mut before = self.raw_issue(number).await?;
        let patch = patch_body(req.title.as_ref(), req.body.as_ref(), req.state);
        if let Some(ref body) = patch {
            self.write("PATCH", &self.item_path(number), body).await?;
        }
        let (labeled, assigned) = self
            .set_labels_and_assignees(number, req.labels.as_deref(), req.assignees.as_deref())
            .await;
        let is_changed = patch.is_some()
            || (req.labels.is_some() && labeled.is_ok())
            || (req.assignees.is_some() && assigned.is_ok());
        match (labeled, assigned) {
            (Ok(()), Ok(())) => {}
            // Nothing else was written, so the error says it all.
            (Err(e), Ok(())) | (Ok(()), Err(e)) if !is_changed => return Err(e),
            (labeled, assigned) => {
                let failed: Vec<String> = [("labels", labeled), ("assignees", assigned)]
                    .into_iter()
                    .filter_map(|(what, r)| r.err().map(|e| format!("not its {what}: {e}")))
                    .collect();
                let start = if is_changed {
                    "was updated, but"
                } else {
                    "was not updated,"
                };
                return Err(Error::Validation(format!(
                    "#{number} {start} {}",
                    failed.join("; ")
                )));
            }
        }
        Ok(match self.get_issue(number).await {
            Ok(issue) => issue,
            Err(_) => {
                if let Some(ref labels) = req.labels {
                    before.labels = labels.clone();
                }
                let mut issue = before.into_model(self.site());
                if let Some(ref title) = req.title {
                    issue.title = title.clone();
                }
                if let Some(ref body) = req.body {
                    issue.body = body.clone();
                }
                if let Some(state) = req.state {
                    issue.closed_at = match state {
                        IssueState::Closed => issue.closed_at.or_else(|| Some(Utc::now())),
                        IssueState::Open => None,
                    };
                    issue.state = state;
                }
                if let Some(ref people) = req.assignees {
                    issue.assignees = people.iter().map(|p| self.site().user(p)).collect();
                }
                issue.updated_at = Some(Utc::now());
                issue
            }
        })
    }

    async fn list_issue_comments(&self, number: u64) -> Result<Vec<Comment>> {
        self.comments(number, false).await
    }

    async fn add_issue_comment(&self, number: u64, body: &str) -> Result<Comment> {
        self.add_comment(number, false, body).await
    }

    async fn update_issue_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        self.edit_comment(number, false, comment_id, body).await
    }

    async fn delete_issue_comment(&self, _number: u64, comment_id: &str) -> Result<()> {
        self.http.delete(&self.comment_path(comment_id)).await
    }

    async fn list_issue_reactions(&self, number: u64) -> Result<Vec<Reaction>> {
        self.reactions(&self.item_path(number)).await
    }

    async fn add_issue_reaction(&self, number: u64, content: &str) -> Result<Reaction> {
        self.react(&self.item_path(number), content).await
    }

    async fn remove_issue_reaction(&self, number: u64, reaction: &str) -> Result<()> {
        self.unreact(&self.item_path(number), reaction).await
    }

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        let path = self.item_path(number);
        // Only the issue route has the times of the last change and of the close.
        let (pull, item) = tokio::join!(
            self.raw_pull(number),
            self.http.get_json::<SrcIssue>(&path, &[])
        );
        let mut pull = pull?.into_model(self.site());
        if let Ok(item) = item {
            pull.updated_at = pull.updated_at.or(item.updated_at);
            pull.closed_at = item.closed_at.or(pull.closed_at);
        }
        Ok(pull)
    }

    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>> {
        // A closed list has the merged ones too.
        let state = match opts.state {
            PullRequestStateFilter::Open => "open",
            PullRequestStateFilter::Closed => "closed",
            PullRequestStateFilter::All => "all",
        };
        let mut query = vec![("state", state.to_string())];
        let head = opts.head_branch.as_deref();
        if let Some(head) = head {
            query.push(("head", head.to_string()));
        }
        let raw: Vec<SrcPull> = paginate(
            &self.http,
            &self.repo_path("/pulls"),
            &query,
            opts.limit,
            |p: &SrcPull| head.is_none() || p.head.as_deref() == head,
        )
        .await?;
        Ok(raw.into_iter().map(|p| p.into_model(self.site())).collect())
    }

    async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest> {
        // The forge names the branch of a fork `owner:branch`; take `owner/repo:branch` too.
        let head = match req.head_branch.split_once(':') {
            Some((fork, branch)) => {
                let owner = fork.split('/').next().unwrap_or(fork);
                format!("{}:{branch}", owner.trim_start_matches('@'))
            }
            None => req.head_branch.clone(),
        };
        let body = json!({
            "title": req.title,
            "body": req.body,
            "head": head,
            "base": req.base_branch,
            "draft": req.draft,
        });
        let created: SrcCreatedItem = self.create(&self.repo_path("/pulls"), &body).await?;
        match self.get_pull_request(created.number).await {
            Ok(pull) => Ok(pull),
            Err(_) => {
                let mut sent = body;
                sent["number"] = json!(created.number);
                sent["visibility"] = created.visibility;
                sent["state"] = json!("open");
                sent["createdAt"] = json!(Utc::now().timestamp_millis());
                let sent: SrcPull = answer_or_sent(Value::Null, sent)?;
                Ok(sent.into_model(self.site()))
            }
        }
    }

    /// A new base must be a branch of this repository. When it is the head branch of another open
    /// pull request, the forge links the two as a stack and merges that head into this one at once.
    async fn update_pull_request(
        &self,
        number: u64,
        req: &UpdatePullRequest,
    ) -> Result<PullRequest> {
        // Read first: after the write, a failed read must not look like a failed write.
        let mut before = self.get_pull_request(number).await?;
        let mut patch = patch_body(req.title.as_ref(), req.body.as_ref(), req.state);
        if let Some(ref base) = req.base_branch {
            patch.get_or_insert_with(|| json!({}))["base"] = json!(base);
        }
        if let Some(body) = patch {
            let path = self.repo_path(&format!("/pulls/{number}"));
            self.write("PATCH", &path, &body).await?;
        }
        Ok(match self.get_pull_request(number).await {
            Ok(pull) => pull,
            Err(_) => {
                if let Some(ref title) = req.title {
                    before.title = title.clone();
                }
                if let Some(ref body) = req.body {
                    before.body = body.clone();
                }
                if let Some(ref base) = req.base_branch {
                    before.target_branch = base.clone();
                    // Both were about the old base.
                    before.mergeable = None;
                    before.changed_files = None;
                }
                // One that is closed or merged already stays what it is.
                match (before.state, req.state) {
                    (PullRequestState::Open, Some(IssueState::Closed)) => {
                        before.state = PullRequestState::Closed;
                        before.closed_at = Some(Utc::now());
                        before.mergeable = None;
                    }
                    (PullRequestState::Closed, Some(IssueState::Open)) => {
                        before.state = PullRequestState::Open;
                        before.closed_at = None;
                    }
                    _ => {}
                }
                before.updated_at = Some(Utc::now());
                before
            }
        })
    }

    /// The files come with no patch, so the diff is read too. A file that the forge cut off has
    /// none.
    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        let (diff, files) = self.pull_details(number, true).await?;
        let files = files.unwrap_or_default();
        if files.head_sha != diff.head_sha {
            return Err(Error::Validation(format!(
                "pull request #{number} changed while its files were read; try again"
            )));
        }
        let Some(files) = files.files else {
            return Err(Error::Validation(format!(
                "the files of pull request #{number} are unavailable: {}",
                files.refusal()
            )));
        };
        let mut patches: HashMap<String, String> =
            split_patch(diff.patch.as_deref().unwrap_or_default())
                .into_iter()
                .collect();
        Ok(files
            .into_iter()
            .map(|f| DiffFile {
                patch: patches.remove(&f.path).filter(|_| !f.truncated),
                path: f.path,
                status: f.status,
                additions: f.additions,
                deletions: f.deletions,
            })
            .collect())
    }

    async fn get_pr_diff(&self, number: u64) -> Result<String> {
        let (diff, _) = self.pull_details(number, false).await?;
        if diff.truncated {
            return Err(Error::Validation(format!(
                "the diff of pull request #{number} is over the size limits of TanStack Source \
                 and comes incomplete; list its files instead"
            )));
        }
        let refusal = diff.refusal();
        diff.patch.ok_or_else(|| {
            Error::Validation(format!(
                "the diff of pull request #{number} is unavailable: {refusal}"
            ))
        })
    }

    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        self.comments(number, true).await
    }

    async fn add_pr_comment(&self, number: u64, body: &str) -> Result<Comment> {
        self.add_comment(number, true, body).await
    }

    async fn update_pr_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        self.edit_comment(number, true, comment_id, body).await
    }

    async fn delete_pr_comment(&self, _number: u64, comment_id: &str) -> Result<()> {
        self.http.delete(&self.comment_path(comment_id)).await
    }

    async fn list_comment_reactions(
        &self,
        _number: u64,
        comment_id: &str,
        _is_pr: bool,
    ) -> Result<Vec<Reaction>> {
        self.reactions(&self.comment_path(comment_id)).await
    }

    async fn add_comment_reaction(
        &self,
        _number: u64,
        comment_id: &str,
        content: &str,
        _is_pr: bool,
    ) -> Result<Reaction> {
        self.react(&self.comment_path(comment_id), content).await
    }

    async fn remove_comment_reaction(
        &self,
        _number: u64,
        comment_id: &str,
        reaction: &str,
        _is_pr: bool,
    ) -> Result<()> {
        self.unreact(&self.comment_path(comment_id), reaction).await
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

    async fn list_pr_review_threads(&self, number: u64) -> Result<Vec<ReviewThread>> {
        let raw: Vec<SrcThread> = self
            .http
            .get_json(&self.repo_path(&format!("/pulls/{number}/comments")), &[])
            .await?;
        let page = self.item_page(number, true);
        Ok(raw
            .into_iter()
            .map(|t| {
                let root = t.id.to_string();
                ReviewThread {
                    path: t.path,
                    line: t.line,
                    is_resolved: t.resolved,
                    is_outdated: t.outdated,
                    comments: t
                        .comments
                        .into_iter()
                        .filter_map(|c| c.into_comment(self.site(), &page))
                        .map(|mut c| {
                            c.reply_to = (c.id != root).then(|| root.clone());
                            c
                        })
                        .collect(),
                    id: root,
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
        let thread: u64 = thread_id.trim().parse().map_err(|_| {
            Error::Validation(format!("'{thread_id}' is not a TanStack Source thread id"))
        })?;
        self.review_comment(
            number,
            &json!({ "replyTo": thread, "body": body }),
            body,
            Some(thread),
        )
        .await
    }

    async fn resolve_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        resolved: bool,
    ) -> Result<()> {
        let path = self.repo_path(&format!(
            "/pulls/{number}/threads/{}",
            encode_segment(thread_id)
        ));
        self.http
            .put_empty(&path, &json!({ "resolved": resolved }))
            .await
    }

    async fn add_pr_review_comment(&self, req: &CreatePullRequestReviewComment) -> Result<Comment> {
        let commit = if req.commit_id.trim().is_empty() {
            self.raw_pull(req.number).await?.head_sha.ok_or_else(|| {
                Error::Validation(format!(
                    "pull request #{} has no head commit to comment on",
                    req.number
                ))
            })?
        } else {
            req.commit_id.clone()
        };
        let body = line_comment(&req.line_comment(), &commit);
        self.review_comment(req.number, &body, &req.body, None)
            .await
    }

    /// Submitting a review also publishes the caller's pending review comments, if there are any.
    ///
    /// The forge refuses line comments about another commit than the head, and with them the
    /// review. It has no such check for a review without any, so the head is read right before.
    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        let verdict = match req.event {
            ReviewEvent::Approve => "approved",
            ReviewEvent::RequestChanges => "changes_requested",
            ReviewEvent::Comment => "commented",
        };
        let path = self.repo_path(&format!("/pulls/{number}/reviews"));
        let mut body = json!({ "verdict": verdict, "body": req.body });
        let pinned = confirm_if_expected(
            req.expected_head_sha.as_deref(),
            number,
            self.get_pr_head_sha(number),
        )
        .await?;
        if !req.comments.is_empty() {
            check_count(&req.comments, 100, ForgeKind::TanStackSource)?;
            let head = match pinned {
                Some(ref head) => head.clone(),
                None => self.get_pr_head_sha(number).await?.ok_or_else(|| {
                    Error::Validation(format!(
                        "pull request #{number} has no head commit to comment on"
                    ))
                })?,
            };
            let comments: Vec<_> = req
                .comments
                .iter()
                .map(|c| line_comment(c, &head))
                .collect();
            body["comments"] = json!(comments);
        }
        let created: SrcCreatedComment = explain_refusal(
            self.create(&path, &body).await,
            pinned.as_deref(),
            None,
            self.get_pr_head_sha(number),
        )
        .await?;
        Ok(self
            .posted_comment(number, true, created.id, &req.body, None)
            .await)
    }

    async fn get_pr_head_sha(&self, number: u64) -> Result<Option<String>> {
        let head = self.raw_pull(number).await?.head_sha;
        Ok(head.filter(|sha| !sha.is_empty()))
    }

    /// Merges exactly the head commit that the pull request has now. In a stack, the linked pull
    /// requests below it merge first. Without `delete_branch`, a repository with "delete head
    /// branches" (the forge's default) still deletes the branch, as on GitHub.
    async fn merge_pull_request(&self, number: u64, req: &MergePullRequest) -> Result<()> {
        let pull = self.raw_pull(number).await?;
        let source = pull.source(self.site());
        let head = pull.head_sha.filter(|s| !s.is_empty()).ok_or_else(|| {
            Error::Validation(format!("pull request #{number} has no known head commit"))
        })?;
        let pinned = req
            .expected_head_sha
            .as_deref()
            .map(|expected| confirm_head(expected, Some(&head), number))
            .transpose()?;
        let mut body = json!({
            "merge_method": match req.method {
                MergeMethod::Merge => "merge",
                MergeMethod::Squash => "squash",
                MergeMethod::Rebase => "rebase",
            },
            "sha": head,
        });
        if let Some(ref title) = req.commit_title {
            body["commit_title"] = json!(title);
        }
        if let Some(ref message) = req.commit_message {
            body["commit_message"] = json!(message);
        }
        // Only for a branch that is known to be in this repository.
        if req.delete_branch && source.from_fork == Some(false) {
            body["delete_branch"] = json!(true);
        }
        let path = self.repo_path(&format!("/pulls/{number}/merge"));
        let answer = explain_refusal(
            self.write("PUT", &path, &body).await,
            pinned.as_deref(),
            None,
            self.get_pr_head_sha(number),
        )
        .await?;
        // A refusal has an error status, so only an explicit `false` speaks against a success.
        if answer["merged"] == json!(false) {
            return Err(Error::Validation(format!(
                "pull request #{number} was not merged: {}",
                answer["message"].as_str().unwrap_or("no reason given")
            )));
        }
        Ok(())
    }

    async fn get_release(&self, tag: &str) -> Result<Release> {
        let raw: SrcRelease = self.http.get_json(&self.release_path(tag), &[]).await?;
        Ok(raw.into_model(self.site()))
    }

    async fn get_latest_release(&self, opts: &GetLatestReleaseOpts) -> Result<Release> {
        if !opts.include_drafts && !opts.include_prereleases {
            let raw: SrcRelease = self
                .http
                .get_json(&self.repo_path("/releases/latest"), &[])
                .await?;
            return Ok(raw.into_model(self.site()));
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
        let raw: Vec<SrcRelease> = paginate(
            &self.http,
            &self.repo_path("/releases"),
            &[("limit", PAGE_SIZE.to_string())],
            opts.limit,
            |r: &SrcRelease| {
                (opts.include_drafts || !r.draft) && (opts.include_prereleases || !r.prerelease)
            },
        )
        .await?;
        // A row only counts its files; read the releases that have some.
        let raw = fan_out(raw, |release| {
            let http = self.http.clone();
            let path = self.release_path(&release.tag);
            async move {
                if release.file_count == 0 {
                    return Ok(release);
                }
                http.get_json(&path, &[]).await
            }
        })
        .await?;
        Ok(raw.into_iter().map(|r| r.into_model(self.site())).collect())
    }

    /// The forge makes no tag for a release. With a `target_commitish`, a missing tag is pushed
    /// there first; without one, the tag must exist.
    async fn create_release(&self, req: &CreateRelease) -> Result<Release> {
        if let Some(ref target) = req.target_commitish {
            let tag_ref = format!("refs/tags/{}", req.tag_name);
            match self.tip(&tag_ref).await {
                Ok(_) => {}
                Err(Error::NotFound(_)) => {
                    let sha = self.resolve_commit(target).await?;
                    self.push_new_ref(&tag_ref, &sha).await?;
                }
                Err(e) => return Err(e),
            }
        }
        let mut body = json!({
            "tag": req.tag_name,
            "body": req.body,
            "draft": req.draft,
            "prerelease": req.prerelease,
        });
        if let Some(ref name) = req.name {
            body["name"] = json!(name);
        }
        let answer = self
            .write("POST", &self.repo_path("/releases"), &body)
            .await?;
        let raw: SrcRelease = answer_or_sent(answer, body)?;
        Ok(raw.into_model(self.site()))
    }

    async fn upload_release_asset(&self, req: &UploadReleaseAsset) -> Result<Asset> {
        let path = format!(
            "{}/files/{}",
            self.release_path(&req.tag_name),
            encode_segment(&req.name)
        );
        let digest = hex(&Sha256::digest(&req.bytes));
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("x-content-sha256"),
            HeaderValue::from_str(&digest).expect("hex digits are a valid header value"),
        );
        let answer = self
            .http
            .put_bytes_with_headers::<Value>(
                &path,
                req.content_type
                    .as_deref()
                    .unwrap_or("application/octet-stream"),
                &headers,
                req.bytes.clone(),
            )
            .await;
        let raw: SrcReleaseFile = answer_or_sent(
            unless_unreadable(answer, &path)?,
            json!({
                "name": req.name,
                "size": req.bytes.len(),
                "contentType": req.content_type,
            }),
        )?;
        Ok(raw.into_model(self.site(), &req.tag_name))
    }

    async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        let raw: Vec<SrcWorkflow> = self
            .http
            .get_json(&self.repo_path("/ci/workflows"), &[])
            .await?;
        Ok(raw.into_iter().map(|w| w.into_model(self.site())).collect())
    }

    async fn get_workflow(&self, workflow_id: &str) -> Result<Workflow> {
        Ok(self
            .raw_workflow(workflow_id)
            .await?
            .into_model(self.site()))
    }

    async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun> {
        let raw: SrcRun = self.http.get_json(&self.run_path(run_id), &[]).await?;
        Ok(raw.into_model(self.site()))
    }

    async fn list_workflow_runs(&self, opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        let mut query = vec![("limit", PAGE_SIZE.to_string())];
        if let Some(ref workflow) = opts.workflow_id {
            query.push(("workflow", self.workflow_name(workflow).await?));
        }
        if let Some(ref branch) = opts.branch {
            query.push(("ref", branch.clone()));
        }
        // `status` also takes the conclusion of a run that ended, as on GitHub.
        let mut conclusion = None;
        if let Some(ref status) = opts.status {
            let status = match status.as_str() {
                "in_progress" => "running",
                "waiting" | "action_required" => "waiting_approval",
                "canceled" => "cancelled",
                "success" | "failure" => {
                    conclusion = Some(status.clone());
                    "completed"
                }
                // The forge answers a status that it does not have with the ones it has.
                other => other,
            };
            query.push(("status", status.to_string()));
        }
        let raw: Vec<SrcRun> = paginate(
            &self.http,
            &self.repo_path("/ci/runs"),
            &query,
            opts.limit,
            |r: &SrcRun| conclusion.is_none() || r.conclusion == conclusion,
        )
        .await?;
        Ok(raw.into_iter().map(|r| r.into_model(self.site())).collect())
    }

    /// The id of a job is `{run}/{key}`, such as `<uuid>/test (shard: 1)`: the routes of a job
    /// need both.
    async fn list_workflow_jobs(&self, run_id: &str) -> Result<Vec<WorkflowJob>> {
        let path = self.run_path(run_id);
        let timing_path = format!("{path}/timing");
        // Only the timing names the steps; the jobs are complete without it.
        let (run, timing) = tokio::join!(
            self.http.get_json::<SrcRun>(&path, &[]),
            self.http.get_json::<SrcTiming>(&timing_path, &[])
        );
        let run = run?;
        let mut steps: HashMap<String, _> = timing
            .map(|t| t.jobs)
            .unwrap_or_default()
            .into_iter()
            .map(|j| (j.key.clone(), j.into_steps()))
            .collect();
        let url = run.url(self.site());
        Ok(run
            .jobs
            .into_iter()
            .map(|j| {
                let steps = steps.remove(&j.key).unwrap_or_default();
                j.into_model(&run.id, &url, steps)
            })
            .collect())
    }

    async fn get_job_logs(&self, job_id: &str) -> Result<String> {
        let Some((run, key)) = job_id.split_once('/') else {
            return Err(Error::Validation(format!(
                "'{job_id}' is not a TanStack Source job id: expected '<run id>/<job key>', as \
                 list_workflow_jobs gives it"
            )));
        };
        let path = format!("{}/jobs/{}/logs", self.run_path(run), encode_segment(key));
        let mut log = String::new();
        let mut from = 1;
        loop {
            let query = [
                ("from", from.to_string()),
                ("to", (from + LOG_LINES - 1).to_string()),
            ];
            let bytes = self.http.get_bytes(&path, &query).await?;
            let text = String::from_utf8_lossy(&bytes);
            // The forge may give fewer lines than asked for, so only an empty answer is the end.
            let lines = text.lines().count();
            if lines == 0 {
                return Ok(log);
            }
            if !log.is_empty() && !log.ends_with('\n') {
                log.push('\n');
            }
            log.push_str(&text);
            from += lines;
        }
    }

    async fn dispatch_workflow(&self, req: &DispatchWorkflow) -> Result<DispatchedRun> {
        #[derive(serde::Deserialize)]
        struct SrcDispatchResp {
            id: Option<String>,
            html_url: Option<String>,
        }
        let name = self.workflow_name(&req.workflow_id).await?;
        let path = self.repo_path(&format!("/ci/workflows/{}/runs", encode_segment(&name)));
        let (_status, _headers, raw) = self
            .http
            .post_json_raw(&path, &json!({ "ref": req.git_ref, "inputs": req.inputs }))
            .await?;
        if raw.trim().is_empty() {
            return Ok(DispatchedRun::default());
        }
        let resp: SrcDispatchResp = serde_json::from_str(&raw).map_err(|e| Error::Decode {
            context: path,
            message: e.to_string(),
        })?;
        let run_id = resp.id.filter(|s| !s.is_empty());
        let url = resp.html_url.filter(|s| !s.is_empty()).or_else(|| {
            run_id
                .as_deref()
                .map(|id| format!("{}/ci/{id}", self.site().repo_url()))
        });
        Ok(DispatchedRun { run_id, url })
    }

    async fn rerun_workflow_run(&self, run_id: &str, failed_only: bool) -> Result<()> {
        self.http
            .post_empty(
                &format!("{}/rerun", self.run_path(run_id)),
                Some(&json!({ "failedOnly": failed_only })),
            )
            .await
    }

    async fn cancel_workflow_run(&self, run_id: &str) -> Result<()> {
        self.http
            .post_empty(&format!("{}/cancel", self.run_path(run_id)), None)
            .await
    }

    async fn list_workflow_artifacts(&self, run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        let raw: Vec<SrcCiArtifact> = self
            .http
            .get_json(&format!("{}/artifacts", self.run_path(run_id)), &[])
            .await?;
        Ok(raw.into_iter().map(SrcCiArtifact::into_model).collect())
    }

    async fn download_workflow_artifact(&self, artifact_id: &str) -> Result<Vec<u8>> {
        let path = self.repo_path(&format!("/artifacts/{}", encode_segment(artifact_id)));
        self.http.get_bytes(&path, &[]).await
    }

    async fn list_labels(&self) -> Result<Vec<Label>> {
        let raw: Vec<SrcLabel> = self.http.get_json(&self.repo_path("/labels"), &[]).await?;
        Ok(raw.into_iter().map(SrcLabel::into_model).collect())
    }

    async fn create_label(&self, req: &CreateLabel) -> Result<Label> {
        let mut body = json!({
            "name": req.name,
            "color": req.color.trim_start_matches('#'),
        });
        if let Some(ref description) = req.description {
            body["description"] = json!(description);
        }
        let answer = self
            .write("POST", &self.repo_path("/labels"), &body)
            .await?;
        let raw: SrcLabel = answer_or_sent(answer, body)?;
        Ok(raw.into_model())
    }

    async fn delete_label(&self, name: &str) -> Result<()> {
        self.http
            .delete(&self.repo_path(&format!("/labels/{}", encode_segment(name))))
            .await
    }

    async fn list_milestones(&self, state: IssueStateFilter) -> Result<Vec<Milestone>> {
        let query = [
            ("state", state_filter(state).to_string()),
            ("limit", PAGE_SIZE.to_string()),
        ];
        let path = self.repo_path("/milestones");
        let raw: Vec<SrcMilestone> = paginate(&self.http, &path, &query, None, |_| true).await?;
        Ok(raw.into_iter().map(|m| m.into_model(self.site())).collect())
    }

    /// The forge keeps only the day of `due_on` (in UTC).
    async fn create_milestone(&self, req: &CreateMilestone) -> Result<Milestone> {
        let due_on = req.due_on.map(|due| due.format("%Y-%m-%d").to_string());
        let mut body = json!({ "title": req.title });
        if let Some(ref description) = req.description {
            body["description"] = json!(description);
        }
        if let Some(ref day) = due_on {
            body["dueOn"] = json!(day);
        }
        let mut raw: SrcMilestone = self.create(&self.repo_path("/milestones"), &body).await?;
        // The answer may only name what was created, as that of a new issue does.
        if raw.title.is_empty() {
            raw.title = req.title.clone();
        }
        raw.description = raw.description.or_else(|| req.description.clone());
        raw.due_on = raw.due_on.or(due_on);
        Ok(raw.into_model(self.site()))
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
        let mut body = json!({
            "message": message,
            "content": BASE64.encode(content),
            "branch": branch,
        });
        if let Some(sha) = existing_sha {
            body["sha"] = json!(sha);
        }
        let path = self.repo_path(&format!("/contents/{}", encode_file_path(path)));
        self.http.put_empty(&path, &body).await
    }

    async fn delete_file(
        &self,
        path: &str,
        branch: &str,
        message: &str,
        existing_sha: Option<&str>,
    ) -> Result<()> {
        // Required: the blob id of the file, or the commit that it was read at.
        let sha = match existing_sha {
            Some(sha) => sha.to_string(),
            None => self.contents(path, Some(branch)).await?.sha,
        };
        let path = self.repo_path(&format!("/contents/{}", encode_file_path(path)));
        let body = json!({ "message": message, "sha": sha, "branch": branch });
        self.http.delete_with_body(&path, Some(&body)).await
    }
}

fn state_filter(state: IssueStateFilter) -> &'static str {
    match state {
        IssueStateFilter::Open => "open",
        IssueStateFilter::Closed => "closed",
        IssueStateFilter::All => "all",
    }
}

/// The changed fields of an issue or a pull request, or `None` when nothing changes.
fn patch_body(
    title: Option<&String>,
    body: Option<&String>,
    state: Option<IssueState>,
) -> Option<Value> {
    let mut patch = serde_json::Map::new();
    if let Some(title) = title {
        patch.insert("title".into(), json!(title));
    }
    if let Some(body) = body {
        patch.insert("body".into(), json!(body));
    }
    if let Some(state) = state {
        let state = match state {
            IssueState::Open => "open",
            IssueState::Closed => "closed",
        };
        patch.insert("state".into(), json!(state));
    }
    (!patch.is_empty()).then_some(Value::Object(patch))
}

impl TanStackSourceRepository {
    fn tag_model(&self, name: String, sha: String) -> Tag {
        Tag {
            url: Some(format!(
                "{}/tree/{}",
                self.site().repo_url(),
                encode_file_path(&name)
            )),
            name,
            sha,
            message: None,
            created_at: None,
            author: None,
            verified: false,
        }
    }

    /// Read the pages of a search until `limit` results, as `weight` counts them, or the end. Those
    /// without a weight are left out: the text of a search can have a `repo:` or `owner:` of its own.
    async fn search<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&'static str, String)],
        limit: Option<usize>,
        weight: impl Fn(&T) -> Option<usize>,
    ) -> Result<Vec<T>> {
        let mut results = Vec::new();
        let (mut read, mut collected) = (0, 0);
        if limit == Some(0) {
            return Ok(results);
        }
        for page in 1..=MAX_SEARCH_PAGES {
            let mut q = query.to_vec();
            q.push(("per_page", PAGE_SIZE.to_string()));
            q.push(("page", page.to_string()));
            let found: SrcSearchPage<T> = self.http.get_json(path, &q).await?;
            let is_empty = found.items.is_empty();
            read += found.items.len();
            for item in found.items {
                if let Some(weight) = weight(&item) {
                    collected += weight;
                    results.push(item);
                }
            }
            // A page may be shorter than asked for, so only the total or an empty page ends it.
            let is_last = is_empty || found.total_count.is_some_and(|all| read >= all);
            if is_last || limit.is_some_and(|max| collected >= max) {
                break;
            }
        }
        Ok(results)
    }
}

/// TanStack Source user / organization provider.
pub struct TanStackSourceOwner {
    http: HttpClient,
    owner_ref: OwnerRef,
}

impl TanStackSourceOwner {
    pub fn new(owner_ref: OwnerRef, opts: &ClientOptions) -> Result<Self> {
        let http = make_http(
            &owner_ref.api_base_url,
            &owner_ref.host,
            owner_ref.is_default_host,
            opts,
        )?;
        Ok(Self { http, owner_ref })
    }
}

#[async_trait]
impl ForgeOwner for TanStackSourceOwner {
    fn forge(&self) -> ForgeKind {
        ForgeKind::TanStackSource
    }

    fn name(&self) -> &str {
        &self.owner_ref.name
    }

    fn open_repository(&self, owner: &str, name: &str) -> Result<Repository> {
        Ok(Repository::new(Arc::new(TanStackSourceRepository {
            http: self.http.clone(),
            repo_ref: self.owner_ref.repo_ref_with_owner(owner, name),
        })))
    }

    async fn get_user(&self) -> Result<User> {
        owner_profile(
            &self.http,
            &self.owner_ref.web_base_url,
            &self.owner_ref.name,
        )
        .await
    }

    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        // One array with every repository the caller can read; the route has no pages.
        let raw: Vec<SrcRepo> = self
            .http
            .get_json("/repos", &[("owner", self.owner_ref.name.clone())])
            .await?;
        Ok(raw
            .into_iter()
            .take(opts.limit.unwrap_or(usize::MAX))
            .map(|r| r.into_model(&self.owner_ref.web_base_url, 0))
            .collect())
    }

    async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo> {
        let body = json!({
            "owner": self.owner_ref.name,
            "name": req.name,
            "description": req.description,
            "visibility": if req.private { "private" } else { "public" },
        });
        let answer = write(&self.http, "POST", "/repos", &body).await?;
        let raw: SrcRepo = answer_or_sent(answer, body)?;
        Ok(raw.into_model(&self.owner_ref.web_base_url, 0))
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
