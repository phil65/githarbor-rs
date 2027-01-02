use std::collections::{BTreeMap, HashSet};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use reqwest::header::HeaderMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::commit_files::confirm_branch;
use crate::concurrent::map_concurrent;
use crate::draft;
use crate::error::{Error, Result};
use crate::events::{
    Changes, EventLog, EventSources, ForgeEvent, LogPage, MAX_ITEMS, OVERLAP, last_change,
};
use crate::head::{confirm_if_expected, explain_refusal};
use crate::http::{
    AuthScheme, HttpClient, encode_file_path, encode_segment, parse_next_link, resolve_token,
    total_count,
};
use crate::model::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitFiles,
    CommitStatus, CommitStatusState, CompareResult, ContributorSort, CreateIssue, CreateLabel,
    CreateMilestone, CreatePullRequest, CreatePullRequestReviewComment, CreateRelease,
    CreateRepoRequest, DiffFile, DispatchWorkflow, DispatchedRun, FileChange, FileContent,
    FileEntry, FileKind, ForgeKind, GetLatestReleaseOpts, Issue, IssueState, IssueStateFilter,
    Label, LanguageStats, LanguageUnit, ListCommitsOpts, ListContributorsOpts, ListIssuesOpts,
    ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod,
    MergePullRequest, Milestone, PullRequest, PullRequestState, PullRequestStateFilter, RateLimit,
    Reaction, Release, RepoInfo, Review, ReviewEvent, ReviewLineComment, ReviewThread,
    SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts, StatusCheck, SubmitReview, Tag,
    UpdateIssue, UpdatePullRequest, UploadReleaseAsset, User, Workflow, WorkflowArtifact,
    WorkflowJob, WorkflowRun, normalize_reaction_content,
};
use crate::review::{Written, is_ambiguous};
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};
use compare::{files_of_commits, files_of_diff};
use types::*;

/// Tasks of a poll for events that are looked through for restarted runs.
const MAX_TASKS: usize = 1000;
/// Restarted runs that a poll for events reads.
const MAX_RESTARTED: usize = 50;

/// Older runs that were started again.
#[derive(Default)]
struct Restarted {
    runs: Vec<WorkflowRun>,
    /// When the newest task was started.
    until: Option<DateTime<Utc>>,
    /// There are more of them.
    truncated: bool,
}

fn canonical_run_status(s: &str) -> &str {
    match s {
        "running" | "in_progress" => "in_progress",
        "queued" | "waiting" | "pending" => "queued",
        "failure" | "failed" => "failure",
        "cancelled" | "canceled" => "cancelled",
        other => other,
    }
}

fn run_matches_status(run: &WorkflowRun, want: &str) -> bool {
    let want = want.trim().to_ascii_lowercase();
    if want.is_empty() {
        return true;
    }
    if want == "completed" {
        return run.is_finished();
    }
    let want = canonical_run_status(&want);
    let matches_field = |have: &str| {
        let lower = have.trim().to_ascii_lowercase();
        canonical_run_status(&lower) == want
    };
    matches_field(&run.status) || run.conclusion.as_deref().is_some_and(matches_field)
}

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

    pub(crate) fn from_http(http: HttpClient, repo_ref: RepoRef) -> Self {
        Self { http, repo_ref }
    }

    /// The newest comment of the repository, and all others of its second.
    ///
    /// The list starts with the oldest comment and has no other order, so the page is counted.
    async fn newest_comments(&self) -> Result<LogPage> {
        let path = self.repo_path("/issues/comments");
        let query = [("limit", "1".to_string())];
        let (first, headers): (Vec<GtComment>, HeaderMap) =
            self.http.get_json_with_headers(&path, &query).await?;
        if first.is_empty() {
            return Ok(LogPage::default());
        }
        let total = total_count(&headers).ok_or_else(|| Error::Decode {
            context: path.clone(),
            message: "no X-Total-Count header".into(),
        })?;
        // One less for each that was deleted meanwhile.
        for page in (1..=total).rev().take(5) {
            let query = [("limit", "1".to_string()), ("page", page.to_string())];
            let last: Vec<GtComment> = self.http.get_json(&path, &query).await?;
            if let Some(comment) = last.first() {
                return self.new_comments(Some(comment.created_at)).await;
            }
        }
        Err(Error::Decode {
            context: path,
            message: "the newest comment was not found".into(),
        })
    }

    /// Read pages of the runs or the tasks, the newest first, until there are `max` items to `keep` or
    /// a page has no `more`. The flag says whether it stopped for `max` with pages left.
    ///
    /// Forgejo sends no `Link` header here, and *all* there ever was when no page is given.
    async fn actions_pages<R: DeserializeOwned, T>(
        &self,
        list: &str,
        max: usize,
        convert: impl Fn(R) -> T,
        more: impl Fn(&[T]) -> bool,
        keep: impl Fn(&T) -> bool,
    ) -> Result<(Vec<T>, bool)> {
        let path = self.repo_path(&format!("/actions/{list}"));
        let mut found = Vec::new();
        let mut read = 0;
        for number in 1.. {
            let query = [("limit", "50".to_string()), ("page", number.to_string())];
            let page: GtActions<R> = self.http.get_json(&path, &query).await?;
            let items: Vec<T> = page
                .workflow_runs
                .unwrap_or_default()
                .into_iter()
                .map(&convert)
                .collect();
            read += items.len();
            let pages_left = !items.is_empty() && page.total_count.is_some_and(|all| read < all);
            let go_on = pages_left && more(&items);
            found.extend(items.into_iter().filter(&keep));
            if !go_on {
                break;
            }
            if found.len() >= max {
                return Ok((found, true));
            }
        }
        Ok((found, false))
    }

    /// All runs that a runner has or that wait for one.
    async fn unfinished_runs(&self) -> Result<Vec<WorkflowRun>> {
        // Forgejo and Gitea have other names, and refuse those they do not know.
        for names in [["running", "waiting"], ["in_progress", "queued"]] {
            let mut query = vec![("limit", "50".to_string()), ("page", "1".to_string())];
            query.extend(names.map(|name| ("status", name.to_string())));
            let path = self.repo_path("/actions/runs");
            let page: Result<GtActions<GtWorkflowRun>> = self.http.get_json(&path, &query).await;
            match page {
                Ok(page) => {
                    let runs = page.workflow_runs.unwrap_or_default().into_iter();
                    let runs = runs.map(GtWorkflowRun::into_model);
                    // Older versions ignore the filter.
                    return Ok(runs.filter(|run| !run.is_finished()).collect());
                }
                Err(Error::Validation(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(Vec::new())
    }

    /// Runs that are not `listed`, but had a job started at or after `since`.
    ///
    /// The list of runs is sorted by age, the one of tasks by when a runner took them.
    async fn restarted_runs(
        &self,
        listed: &[WorkflowRun],
        since: Option<DateTime<Utc>>,
    ) -> Result<Restarted> {
        // At the start: what may count as new for the next poll.
        let Some(since) = since.or_else(|| listed.iter().filter_map(last_change).max()) else {
            return Ok(Restarted::default());
        };
        let recent = |task: &GtTask| task.created_at.is_some_and(|at| at >= since);
        let more = |page: &[GtTask]| page.last().is_some_and(recent);
        let tasks = self
            .actions_pages("tasks", MAX_TASKS, |task: GtTask| task, more, recent)
            .await;
        let (tasks, mut truncated) = match tasks {
            // Versions without this list.
            Err(Error::NotFound(_)) => return Ok(Restarted::default()),
            tasks => tasks?,
        };
        let until = tasks.iter().filter_map(|task| task.created_at).max();
        let mut known: HashSet<u64> = listed.iter().filter_map(|run| run.run_number).collect();
        let mut wanted: Vec<(u64, String)> = tasks
            .into_iter()
            .filter_map(|task| Some((task.run_number?, task.url)))
            .filter(|(number, _)| known.insert(*number))
            .collect();
        // The newest are first.
        truncated |= wanted.len() > MAX_RESTARTED;
        wanted.truncate(MAX_RESTARTED);
        // A task has the number of its run, not the id. Pages of runs have the id in their address
        // on Gitea, the number on Forgejo, which can filter by it. Ids are of the whole server and only
        // get further ahead, so when they are the numbers here, they were for all older runs.
        let last_part = |url: &str| url.rsplit('/').next()?.parse::<u64>().ok();
        let id = |run: &WorkflowRun| run.id.parse::<u64>().ok();
        let same = listed.iter().all(|run| run.run_number == id(run));
        let id_in_url = listed
            .iter()
            .any(|run| run.url.as_deref().and_then(last_part) == id(run));
        let mut runs = Vec::new();
        for (number, url) in wanted {
            let known_id = match (same, id_in_url) {
                (true, _) => Some(number),
                (_, true) => last_part(&url),
                _ => None,
            };
            let found = if let Some(id) = known_id {
                self.get_workflow_run(&id.to_string()).await.map(Some)
            } else {
                let query = [
                    ("run_number", number.to_string()),
                    ("limit", "50".to_string()),
                    ("page", "1".to_string()),
                ];
                let path = self.repo_path("/actions/runs");
                let page: Result<GtActions<GtWorkflowRun>> =
                    self.http.get_json(&path, &query).await;
                page.map(|page| {
                    let runs = page.workflow_runs.unwrap_or_default().into_iter();
                    runs.map(GtWorkflowRun::into_model)
                        .find(|run| run.run_number == Some(number))
                })
            };
            match found {
                Err(Error::NotFound(_)) => {}
                found => runs.extend(found?),
            }
        }
        Ok(Restarted {
            runs,
            until,
            truncated,
        })
    }

    /// Comments created at or after `since`, the oldest first. Not those on a diff: they come with
    /// the review.
    async fn new_comments(&self, since: Option<DateTime<Utc>>) -> Result<LogPage> {
        #[derive(Deserialize)]
        struct Listed {
            issue_url: Option<String>,
            pull_request_url: Option<String>,
            #[serde(flatten)]
            comment: GtComment,
        }
        let mut query = vec![("limit", "50".to_string())];
        if let Some(since) = since {
            // By the last edit, so older ones are in it too.
            let since = since.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            query.push(("since", since));
        }
        let is_new = |listed: &Listed| Some(listed.comment.created_at) >= since;
        let (mut found, mut more) = (0, false);
        let (raw, _) = self
            .http
            .paginate_numbered_while(
                &self.repo_path("/issues/comments"),
                &query,
                usize::MAX,
                |page: &[Listed], pages_left| {
                    found += page.iter().filter(|listed| is_new(listed)).count();
                    // The next poll goes on from the last one, so there has to be some progress.
                    let last = page.last().map(|listed| listed.comment.created_at);
                    let progress = since.is_none_or(|since| last > Some(since + OVERLAP * 2));
                    more = pages_left && found >= MAX_ITEMS && progress;
                    !more
                },
            )
            .await?;
        let event = |listed: Listed| {
            let given = |url: Option<String>| url.filter(|url| !url.is_empty());
            let pull = given(listed.pull_request_url);
            let on_pull = pull.is_some();
            let url = pull.or(given(listed.issue_url))?;
            let number = url.rsplit('/').next()?.parse().ok()?;
            let comment = listed.comment.into_model();
            let id = format!("comment:{}", comment.id);
            Some(ForgeEvent::comment(
                id,
                on_pull,
                number,
                comment.created_at,
                comment,
            ))
        };
        // Edits count as well once all is read. Else edited old comments come again every time.
        let time = |listed: &Listed| {
            let comment = &listed.comment;
            match more {
                true => comment.created_at,
                false => comment
                    .updated_at
                    .max(Some(comment.created_at))
                    .unwrap_or(comment.created_at),
            }
        };
        let newest = raw.iter().map(time).max();
        let new = raw.into_iter().filter(is_new);
        Ok(LogPage {
            newest,
            events: new.filter_map(event).collect(),
            more,
            ..Default::default()
        })
    }

    fn repo_path(&self, suffix: &str) -> String {
        format!(
            "/repos/{}/{}{suffix}",
            encode_segment(&self.repo_ref.owner),
            encode_segment(&self.repo_ref.name)
        )
    }

    /// A branch without `default`, which takes another request.
    async fn read_branch(&self, name: &str) -> Result<Branch> {
        let path = self.repo_path(&format!("/branches/{}", encode_segment(name)));
        let raw: GtBranch = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model(false))
    }

    async fn resolve_default_branch(&self) -> Result<String> {
        Ok(self.get_info().await?.default_branch)
    }

    /// Ids of labels of the repository or else of its organization, which issues can have, too.
    async fn resolve_label_ids(&self, names: &[String]) -> Result<Vec<u64>> {
        let names = names.iter().map(|name| name.trim());
        let names: Vec<&str> = names.filter(|name| !name.is_empty()).collect();
        let find = |labels: &[GtLabel], name: &str| {
            let label = labels.iter().find(|l| l.name.eq_ignore_ascii_case(name));
            label.and_then(|l| l.id)
        };
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let query = [("limit", "50".to_string())];
        let mut labels: Vec<GtLabel> = self
            .http
            .paginate_link(&self.repo_path("/labels"), &query, None)
            .await?;
        if names.iter().any(|name| find(&labels, name).is_none()) {
            let path = format!("/orgs/{}/labels", encode_segment(&self.repo_ref.owner));
            match self.http.paginate_link(&path, &query, None).await {
                Ok(more) => labels.extend::<Vec<GtLabel>>(more),
                // The owner is a user.
                Err(Error::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        let ids = names.iter().map(|name| {
            find(&labels, name)
                .ok_or_else(|| Error::Validation(format!("Gitea label not found: '{name}'")))
        });
        ids.collect()
    }
}

/// What makes a pull request a draft at the start of its title, in any case. The server can have
/// other prefixes in its settings.
const DRAFT_PREFIXES: &[&str] = &["WIP:", "[WIP]"];

/// Whether an issue has all of these labels. The server leaves out those that the repository does not
/// have, a misspelled one or one of the organization, and then lists issues without them.
fn has_labels(issue: &GtIssue, wanted: &[String]) -> bool {
    let has = |name: &str| {
        // Some databases compare names without case.
        let name = name.trim().to_lowercase();
        let mut labels = issue.labels.iter().flatten();
        name.is_empty() || labels.any(|label| label.name.trim().to_lowercase() == name)
    };
    // The server takes one list separated by commas.
    wanted
        .iter()
        .all(|name| has(name) || name.split(',').all(has))
}

/// A comment of a review. Its two line fields are named like GitHub's diff positions, but hold line
/// numbers.
fn line_comment(comment: &ReviewLineComment) -> serde_json::Value {
    let first = comment.range_start().unwrap_or(comment.line);
    let position = if comment.is_old_side() {
        "old_position"
    } else {
        "new_position"
    };
    let mut body = serde_json::json!({
        "path": comment.path,
        position: first,
        "body": comment.body,
    });
    if first < comment.line {
        body["extra_lines_count"] = serde_json::json!(comment.line - first);
    }
    body
}

/// What the API calls a verdict, also as the state of the published review.
fn event_name(event: ReviewEvent) -> &'static str {
    match event {
        ReviewEvent::Approve => "APPROVED",
        ReviewEvent::RequestChanges => "REQUEST_CHANGES",
        ReviewEvent::Comment => "COMMENT",
    }
}

/// Whether a server of this version has comments on several lines: Forgejo since 16.0. Its versions
/// look like `16.0.1+gitea-1.22.0`; Gitea would ignore the field and comment on the first line.
fn has_line_ranges(version: &str) -> bool {
    version.contains("+gitea-")
        && version
            .split('.')
            .next()
            .and_then(|major| major.parse::<u32>().ok())
            .is_some_and(|major| major >= 16)
}

/// Whether a server of this version has a route that came with Forgejo 18 and Gitea `gitea`
/// (major, minor). Forgejo versions look like `17.0.4+gitea-1.22.0`.
fn has_thread_route(version: &str, gitea: (u32, u32)) -> bool {
    let mut parts = version
        .trim_start_matches('v')
        .split(['.', '-', '+'])
        .map(|n| n.parse::<u32>().unwrap_or(0));
    let found = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    if version.contains("+gitea-") {
        found >= (18, 0)
    } else {
        found >= gitea
    }
}

#[derive(Deserialize)]
struct GtReviewComment {
    id: u64,
    body: String,
    path: Option<String>,
    position: Option<u64>,
    original_position: Option<u64>,
    user: Option<GtUser>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    html_url: Option<String>,
    resolver: Option<serde_json::Value>,
}

/// Side of a diff.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    Old,
    New,
}

/// Number of a line, and the file it counts in.
type DiffLine = (u64, Side);

impl GtReviewComment {
    /// Of the two fields, the one for the other side is 0.
    fn line(&self) -> Option<DiffLine> {
        let given = |line: Option<u64>| line.filter(|&n| n > 0);
        given(self.position)
            .map(|line| (line, Side::New))
            .or_else(|| given(self.original_position).map(|line| (line, Side::Old)))
    }

    fn into_model(self, reply_to: Option<String>) -> Comment {
        Comment {
            id: self.id.to_string(),
            body: self.body,
            author: self.user.map(GtUser::into_model).unwrap_or_else(ghost_user),
            created_at: self.created_at.unwrap_or_else(Utc::now),
            updated_at: self.updated_at,
            reply_to,
            url: self.html_url,
        }
    }
}

impl GiteaRepository {
    async fn check_ranges(&self, comments: &[ReviewLineComment]) -> Result<()> {
        if comments.iter().all(|c| c.range_start().is_none()) {
            return Ok(());
        }
        if has_line_ranges(&self.server_version().await?) {
            return Ok(());
        }
        Err(Error::NotSupported {
            feature: "review comments on a range of lines (only Forgejo 16 or newer)",
            forge: ForgeKind::Gitea,
        })
    }

    async fn server_version(&self) -> Result<String> {
        #[derive(Deserialize)]
        struct Version {
            version: String,
        }
        let server: Version = self.http.get_json("/version", &[]).await?;
        Ok(server.version)
    }

    /// The line comment that was just posted as the `review` at this path. The answer to the POST is
    /// the review, which has another id than the comment.
    async fn posted_line_comment(
        &self,
        review: &str,
        comment: &ReviewLineComment,
    ) -> Result<Comment> {
        let listed: Result<Vec<GtReviewComment>> =
            self.http.get_json(&format!("{review}/comments"), &[]).await;
        let first = comment.range_start().unwrap_or(comment.line);
        let line = if comment.is_old_side() {
            (first, Side::Old)
        } else {
            (first, Side::New)
        };
        let found = listed.map(|listed| {
            // Pending comments of the same author are published with it, and this one is the newest.
            let same = |c: &GtReviewComment| {
                c.path.as_deref() == Some(comment.path.as_str())
                    && c.line() == Some(line)
                    && c.body.trim() == comment.body.trim()
            };
            // The only one is it, also when the server stored its text or path in another form.
            if listed.len() == 1 {
                return listed.into_iter().next();
            }
            listed.into_iter().filter(same).max_by_key(|c| c.id)
        });
        let problem = match found {
            Ok(Some(posted)) => return Ok(posted.into_model(None)),
            Ok(None) => "the review does not list it".to_string(),
            Err(e) => e.to_string(),
        };
        let mut written = Written::of(std::slice::from_ref(comment));
        written.unknown = 1;
        Err(written.fail(Error::Decode {
            context: "the id of the line comment, which was posted".into(),
            message: problem,
        }))
    }

    /// An older server answers 404 for a route it does not have, as for an unknown comment.
    async fn explain_missing_route(
        &self,
        error: Error,
        gitea: (u32, u32),
        feature: &'static str,
    ) -> Error {
        if matches!(error, Error::NotFound(_))
            && let Ok(version) = self.server_version().await
            && !has_thread_route(&version, gitea)
        {
            return Error::NotSupported {
                feature,
                forge: ForgeKind::Gitea,
            };
        }
        error
    }

    async fn raw_pull(&self, number: u64) -> Result<GtPullRequest> {
        let path = self.repo_path(&format!("/pulls/{number}"));
        self.http.get_json(&path, &[]).await
    }

    /// The commit that the diff of a pull request ends at. The server takes `head.sha` from the
    /// branch, but the diff and the files from `refs/pull/{n}/head`, which it moves in the background
    /// after a push (`GetBranchCommit` in `services/convert/pull.go`, `DownloadDiffOrPatch` in
    /// `services/pull/patch.go`).
    ///
    /// `None` also when the ref cannot be read: that takes the right to read the code, which a token
    /// for pull requests may not have.
    async fn pull_ref(&self, number: u64) -> Option<String> {
        #[derive(Deserialize)]
        struct Ref {
            #[serde(rename = "ref")]
            name: String,
            object: Object,
        }
        #[derive(Deserialize)]
        struct Object {
            sha: String,
        }
        /// Every ref that starts with the name, or only the ref when there is no other.
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Refs {
            All(Vec<Ref>),
            One(Ref),
        }
        let path = self.repo_path(&format!("/git/refs/pull/{number}/head"));
        let refs = match self.http.get_json(&path, &[]).await {
            Ok(Refs::All(refs)) => refs,
            Ok(Refs::One(one)) => vec![one],
            Err(_) => return None,
        };
        let name = format!("refs/pull/{number}/head");
        refs.into_iter()
            .find(|r| r.name == name)
            .map(|r| r.object.sha)
    }

    /// The forge saves the comments of a review one by one as pending ones and then publishes them
    /// together with the text and the verdict. After a failure, say what is there.
    ///
    /// A pending comment with the same place and text counts as one of the request, whichever call
    /// made it: sending it again would double it.
    async fn explain_failure(&self, number: u64, req: &SubmitReview, error: Error) -> Error {
        #[derive(Deserialize)]
        struct Review {
            id: u64,
            state: Option<String>,
            body: Option<String>,
        }
        #[derive(Deserialize)]
        struct Pending {
            id: u64,
            path: Option<String>,
            body: Option<String>,
            /// Line in the new file, or 0.
            position: Option<u64>,
            /// Line in the old file, or 0.
            original_position: Option<u64>,
            extra_lines_count: Option<u64>,
        }
        let comments = &req.comments;
        let lost = is_ambiguous(&error);
        // Refused before the first comment.
        if !lost
            && (comments.is_empty() || matches!(error, Error::Auth(_) | Error::RateLimited { .. }))
        {
            return error;
        }
        let mut written = Written::of(comments);
        let all_unknown = |written: &mut Written| {
            written.unknown = comments.len();
            if lost {
                written.unanswered(!req.body.trim().is_empty(), req.event);
            }
        };
        let path = self.repo_path(&format!("/pulls/{number}/reviews"));
        let found = async {
            let reviews: Vec<Review> = self.http.paginate_link(&path, &[], None).await?;
            // A pending one is only listed for its author.
            let is_pending = |r: &&Review| r.state.as_deref() == Some("PENDING");
            let Some(id) = reviews.iter().rfind(is_pending).map(|r| r.id) else {
                return Ok((reviews, None));
            };
            let path = format!("{path}/{id}/comments");
            let found: Vec<Pending> = self.http.get_json(&path, &[]).await?;
            Ok::<_, Error>((reviews, Some((id, found))))
        }
        .await;
        match found {
            Ok((reviews, pending)) => {
                let (id, mut found) = pending.unwrap_or_default();
                for comment in comments {
                    let first = comment.range_start().unwrap_or(comment.line);
                    let (new, old) = if comment.is_old_side() {
                        (0, first)
                    } else {
                        (first, 0)
                    };
                    let same = |p: &Pending| {
                        p.path.as_deref() == Some(comment.path.as_str())
                            && p.body.as_deref() == Some(comment.body.as_str())
                            && p.position.unwrap_or(0) == new
                            && p.original_position.unwrap_or(0) == old
                            && p.extra_lines_count.unwrap_or(0) == comment.line - first
                    };
                    if let Some(i) = found.iter().position(same) {
                        written.drafts.push(found.remove(i).id.to_string());
                    }
                }
                if !written.drafts.is_empty() {
                    written.draft_review = Some(id.to_string());
                } else if lost
                    // This one, or an earlier one that says the same.
                    && reviews.iter().any(|r| {
                        r.state.as_deref() == Some(event_name(req.event))
                            && r.body.as_deref().unwrap_or_default().trim() == req.body.trim()
                    })
                {
                    all_unknown(&mut written);
                }
            }
            Err(_) => all_unknown(&mut written),
        }
        written.fail(error)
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

    fn web_base_url(&self) -> &str {
        &self.repo_ref.web_base_url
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
        let user_path = format!("/users/{}", encode_segment(&self.repo_ref.owner));
        match self.http.get_json::<GtUser>(&user_path, &[]).await {
            Ok(raw) => Ok(raw.into_model()),
            Err(Error::NotFound(_)) => {
                let org_path = format!("/orgs/{}", encode_segment(&self.repo_ref.owner));
                let org: GtOrg = self.http.get_json(&org_path, &[]).await?;
                Ok(org.into_user(&self.repo_ref.owner))
            }
            Err(e) => Err(e),
        }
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
        // The server computes `state` and `total_count` from the requested page only, and may serve
        // fewer entries per page than asked for. `X-Total-Count` has the real number.
        let path = self.repo_path(&format!("/commits/{}/status", encode_segment(git_ref)));
        let mut first: Option<(String, String)> = None;
        let mut checks: Vec<StatusCheck> = Vec::new();
        let mut seen = HashSet::new();
        for page in 1usize.. {
            let query = [("page", page.to_string()), ("limit", "50".to_string())];
            let (raw, headers): (GtCombinedStatus, HeaderMap) =
                self.http.get_json_with_headers(&path, &query).await?;
            first.get_or_insert((raw.sha, raw.state));
            let before = checks.len();
            for s in raw.statuses.unwrap_or_default() {
                // One status per context: a repeated one means the server ignored `page`.
                if seen.insert(s.context.clone()) {
                    let state = match s.status.as_str() {
                        "skipped" => CommitStatusState::Success,
                        other => CommitStatusState::parse_loose(other),
                    };
                    checks.push(StatusCheck {
                        context: s.context,
                        state,
                        description: s.description,
                        target_url: s.target_url,
                        created_at: s.created_at,
                        updated_at: s.updated_at,
                    });
                }
            }
            let total = headers
                .get("x-total-count")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<usize>().ok());
            if checks.len() == before || total.is_some_and(|total| checks.len() >= total) {
                break;
            }
        }
        let (sha, server_state) = first.unwrap_or_default();
        let state = if checks.is_empty() {
            CommitStatusState::parse_loose(&server_state)
        } else {
            [
                CommitStatusState::Error,
                CommitStatusState::Failure,
                CommitStatusState::Pending,
                CommitStatusState::Unknown,
            ]
            .into_iter()
            .find(|state| checks.iter().any(|check| check.state == *state))
            .unwrap_or(CommitStatusState::Success)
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
        let commits = raw.commits.unwrap_or_default();
        // Forgejo names the files since version 18, without the number of lines.
        let counted = |f: &GtCompareFile| f.additions.is_some() || f.deletions.is_some();
        let listed = raw.files.map(|files| {
            let counted = files.is_empty() || files.iter().any(counted);
            let files: Vec<DiffFile> = files.into_iter().map(GtCompareFile::into_model).collect();
            (files, counted)
        });
        let (files, counted) = match listed {
            Some(listed) => listed,
            None if commits.is_empty() => (Vec::new(), true),
            None => {
                // Since Gitea 1.27. Others ignore it and send the same JSON again.
                let query = [("output", "diff".to_string())];
                let diff = self.http.get_bytes(&path, &query).await?;
                let diff = String::from_utf8_lossy(&diff);
                if diff.starts_with('{') {
                    (files_of_commits(&commits), false)
                } else {
                    (files_of_diff(&diff), true)
                }
            }
        };
        let (total_additions, total_deletions) = if counted {
            let additions = files.iter().map(|f| f.additions).sum();
            (additions, files.iter().map(|f| f.deletions).sum())
        } else {
            let stats = || commits.iter().flat_map(|c| &c.stats);
            let additions = stats().map(|s| s.additions).sum();
            (additions, stats().map(|s| s.deletions).sum())
        };
        Ok(CompareResult {
            base: base.to_string(),
            head: head.to_string(),
            ahead_by: raw.total_commits.or(Some(commits.len() as u64)),
            behind_by: None,
            commits: commits.into_iter().map(GtCommit::into_model).collect(),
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
        if opts.limit == Some(0) {
            return Ok(Vec::new());
        }
        let mut query = vec![("limit", "50".to_string())];
        if let Some(ref branch) = opts.branch {
            query.push(("sha", branch.clone()));
        }
        if let Some(ref path) = opts.path {
            query.push(("path", path.clone()));
        }
        // Gitea knows these since 1.25, Forgejo does not.
        if let Some(since) = opts.since {
            query.push(("since", since.to_rfc3339()));
        }
        if let Some(until) = opts.until {
            query.push(("until", until.to_rfc3339()));
        }
        let date = |c: &GtCommit| {
            c.created
                .or_else(|| c.commit.author.as_ref().and_then(|a| a.date))
        };
        let is_older = |c: &GtCommit| opts.since.is_some_and(|s| date(c).is_some_and(|d| d < s));
        let author_needle = opts.author.as_deref().map(str::to_ascii_lowercase);
        let max = opts.limit.unwrap_or(usize::MAX);
        let (mut raw, _) = self
            .http
            .paginate_link_while(
                &self.repo_path("/commits"),
                &query,
                max,
                |page: Vec<GtCommit>| page,
                // The newest come first: behind a page of older ones there is nothing.
                |page| !page.iter().all(is_older),
                |raw_c: &GtCommit| {
                    if is_older(raw_c) {
                        return false;
                    }
                    if let Some(until) = opts.until
                        && date(raw_c).is_some_and(|d| d > until)
                    {
                        return false;
                    }
                    if let Some(ref needle) = author_needle {
                        let matches_user = raw_c.author.as_ref().is_some_and(|u| {
                            u.login.to_ascii_lowercase().contains(needle)
                                || u.full_name
                                    .as_deref()
                                    .is_some_and(|n| n.to_ascii_lowercase().contains(needle))
                                || u.email
                                    .as_deref()
                                    .is_some_and(|e| e.to_ascii_lowercase().contains(needle))
                        });
                        let matches_git = raw_c.commit.author.as_ref().is_some_and(|a| {
                            a.username
                                .as_deref()
                                .is_some_and(|u| u.to_ascii_lowercase().contains(needle))
                                || a.name
                                    .as_deref()
                                    .is_some_and(|n| n.to_ascii_lowercase().contains(needle))
                                || a.email
                                    .as_deref()
                                    .is_some_and(|e| e.to_ascii_lowercase().contains(needle))
                        });
                        if !matches_user && !matches_git {
                            return false;
                        }
                    }
                    true
                },
            )
            .await?;
        raw.truncate(max);
        Ok(raw.into_iter().map(GtCommit::into_model).collect())
    }

    async fn search_commits(
        &self,
        query_str: &str,
        opts: &SearchCommitsOpts,
    ) -> Result<Vec<Commit>> {
        let needle = query_str.to_ascii_lowercase();
        let mut query = vec![("limit", "50".to_string())];
        if let Some(ref branch) = opts.branch {
            query.push(("sha", branch.clone()));
        }
        if let Some(ref path) = opts.path {
            query.push(("path", path.clone()));
        }
        let raw: Vec<GtCommit> = self
            .http
            .paginate_link_filtered(
                &self.repo_path("/commits"),
                &query,
                opts.limit,
                |raw_c: &GtCommit| raw_c.commit.message.to_ascii_lowercase().contains(&needle),
            )
            .await?;
        Ok(raw.into_iter().map(GtCommit::into_model).collect())
    }

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        let api_path = self.repo_path(&format!("/contents/{}", encode_file_path(path)));
        let mut query = Vec::new();
        if let Some(r) = git_ref {
            query.push(("ref", r.to_string()));
        }
        let raw: GtContentFile = self.http.get_json(&api_path, &query).await?;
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
            let mut all_entries = Vec::new();
            let mut page: usize = 1;
            loop {
                let query = vec![
                    ("recursive", "true".to_string()),
                    ("page", page.to_string()),
                    ("per_page", "1000".to_string()),
                ];
                let resp: GtGitTreeResp = self.http.get_json(&api_path, &query).await?;
                let batch = resp.tree.unwrap_or_default();
                let batch_len = batch.len();
                all_entries.extend(batch);
                let more_pages = resp.truncated
                    && batch_len > 0
                    && resp.total_count.is_none_or(|tot| all_entries.len() < tot);
                if !more_pages {
                    break;
                }
                page += 1;
            }
            let prefix_with_slash = format!("{prefix}/");
            return Ok(all_entries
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
                    let name = e
                        .path
                        .rsplit('/')
                        .next()
                        .unwrap_or(e.path.as_str())
                        .to_string();
                    let kind = match (e.kind.as_str(), e.mode.as_deref()) {
                        ("tree", _) => FileKind::Dir,
                        ("commit", _) => FileKind::Submodule,
                        (_, Some("120000")) => FileKind::Symlink,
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
            .paginate_link_filtered(&self.repo_path("/issues"), &query, opts.limit, |issue| {
                has_labels(issue, &opts.labels)
            })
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
            .paginate_link_filtered(&self.repo_path("/issues"), &params, opts.limit, |issue| {
                has_labels(issue, &opts.labels)
            })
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
            #[serde(skip_serializing_if = "Vec::is_empty")]
            labels: Vec<u64>,
        }
        let label_ids = if req.labels.is_empty() {
            Vec::new()
        } else {
            self.resolve_label_ids(&req.labels).await?
        };
        let body = Body {
            title: &req.title,
            body: &req.body,
            assignees: &req.assignees,
            labels: label_ids,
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
        // Before the first change: a label that is not there must not leave half of them.
        let label_ids = match req.labels {
            Some(ref labels) => Some(self.resolve_label_ids(labels).await?),
            None => None,
        };
        let path = self.repo_path(&format!("/issues/{number}"));
        let mut issue = self
            .http
            .patch_json::<_, GtIssue>(&path, &body)
            .await?
            .into_model();
        if let Some(label_ids) = label_ids {
            #[derive(Serialize)]
            struct LabelsBody {
                labels: Vec<u64>,
            }
            let labels_path = self.repo_path(&format!("/issues/{number}/labels"));
            let updated_labels: Vec<GtLabel> = self
                .http
                .put_json(&labels_path, &LabelsBody { labels: label_ids })
                .await?;
            issue.labels = updated_labels
                .into_iter()
                .map(GtLabel::into_model)
                .collect();
        }
        Ok(issue)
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
        Ok(self.get_pr_with_diff_head(number).await?.0)
    }

    async fn get_pr_head_sha(&self, number: u64) -> Result<Option<String>> {
        Ok(self.raw_pull(number).await?.into_model().head_sha)
    }

    async fn get_pr_diff_head_sha(&self, number: u64) -> Result<Option<String>> {
        Ok(self.pull_ref(number).await)
    }

    async fn get_pr_with_diff_head(&self, number: u64) -> Result<(PullRequest, Option<String>)> {
        let mut pull = self.raw_pull(number).await?.into_model();
        // Nothing moves any more once it is closed.
        if pull.state != PullRequestState::Open {
            let head = pull.head_sha.clone();
            return Ok((pull, head));
        }
        let head = self.pull_ref(number).await;
        pull.head_sha = head.clone().or(pull.head_sha);
        Ok((pull, head))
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
        let title = if req.draft {
            draft::mark(&req.title, DRAFT_PREFIXES)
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
        let path = self.repo_path(&format!("/pulls/{number}"));
        let mut title = req.title.clone();
        if let Some(ref mut title) = title {
            let now: GtPullRequest = self.http.get_json(&path, &[]).await?;
            if now.draft.unwrap_or(false) {
                *title = draft::keep(&now.title, title, DRAFT_PREFIXES);
            }
        }
        let body = Body {
            title: title.as_deref(),
            body: req.body.as_deref(),
            state: req.state.map(|s| match s {
                IssueState::Open => "open",
                IssueState::Closed => "closed",
            }),
            base: req.base_branch.as_deref(),
        };
        let raw: GtPullRequest = self.http.patch_json(&path, &body).await?;
        Ok(raw.into_model())
    }

    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        let path = self.repo_path(&format!("/pulls/{number}/files"));
        let query = vec![("limit", "50".to_string())];
        let raw: Vec<GtCompareFile> = self.http.paginate_link(&path, &query, None).await?;
        Ok(raw.into_iter().map(GtCompareFile::into_model).collect())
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
        struct Body<'a> {
            commit_id: &'a str,
            event: &'static str,
            comments: [serde_json::Value; 1],
        }
        #[derive(Deserialize)]
        struct ReviewResp {
            id: u64,
        }
        let comment = req.line_comment();
        self.check_ranges(std::slice::from_ref(&comment)).await?;
        let path = self.repo_path(&format!("/pulls/{}/reviews", req.number));
        let body = Body {
            commit_id: &req.commit_id,
            event: "COMMENT",
            comments: [line_comment(&comment)],
        };
        let review: ReviewResp = self.http.post_json(&path, &body).await?;
        self.posted_line_comment(&format!("{path}/{}", review.id), &comment)
            .await
    }

    /// The forge does not refuse a review of an older commit (it marks an approval as stale), so
    /// the head is read right before the write.
    ///
    /// The forge publishes the author's other pending comments together with the review.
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
            user: Option<GtUser>,
            submitted_at: Option<DateTime<Utc>>,
            html_url: Option<String>,
        }
        self.check_ranges(&req.comments).await?;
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
                    event: event_name(req.event),
                    body: &req.body,
                    commit_id: commit_id.as_deref(),
                    comments: req.comments.iter().map(line_comment).collect(),
                },
            )
            .await;
        let pinned = commit_id
            .as_deref()
            .filter(|_| req.expected_head_sha.is_some());
        let sent = explain_refusal(sent, pinned, None, self.get_pr_head_sha(number)).await;
        let resp = match sent {
            Ok(resp) => resp,
            Err(e) => return Err(self.explain_failure(number, req, e).await),
        };
        Ok(Comment {
            id: resp.id.to_string(),
            body: resp.body.unwrap_or_else(|| req.body.clone()),
            author: resp.user.map(GtUser::into_model).unwrap_or_else(ghost_user),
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
            #[serde(skip_serializing_if = "Option::is_none")]
            head_commit_id: Option<&'a str>,
        }
        let sha = confirm_if_expected(
            req.expected_head_sha.as_deref(),
            number,
            self.get_pr_head_sha(number),
        )
        .await?;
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
            head_commit_id: sha.as_deref(),
        })
        .map_err(|e| Error::Decode {
            context: path.clone(),
            message: e.to_string(),
        })?;
        let merged = self.http.post_empty(&path, Some(&val)).await;
        explain_refusal(
            merged,
            sha.as_deref(),
            Some("head out of date"),
            self.get_pr_head_sha(number),
        )
        .await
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
        let release: GtRelease = match self.http.get_json(&rel_path, &[]).await {
            Ok(r) => r,
            Err(Error::NotFound(_)) => {
                // Draft releases return 404 on `/releases/tags/{tag}`; fall back to `/releases`.
                let all: Vec<GtRelease> = self
                    .http
                    .paginate_link(
                        &self.repo_path("/releases"),
                        &[("limit", "50".to_string())],
                        None,
                    )
                    .await?;
                all.into_iter()
                    .find(|r| r.tag_name == req.tag_name)
                    .ok_or_else(|| Error::NotFound(format!("release tag '{}'", req.tag_name)))?
            }
            Err(e) => return Err(e),
        };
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

    async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun> {
        let path = self.repo_path(&format!("/actions/runs/{}", encode_segment(run_id)));
        let raw: GtWorkflowRun = self.http.get_json(&path, &[]).await?;
        Ok(raw.into_model())
    }

    async fn list_workflow_runs(&self, opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        // Gitea and Forgejo name the filters differently and ignore those they do not know.
        let max = opts.limit.unwrap_or(usize::MAX);
        if max == 0 {
            return Ok(Vec::new());
        }
        let same = |want: &Option<String>, have: Option<&str>| {
            want.as_deref()
                .is_none_or(|want| have.is_some_and(|have| have.eq_ignore_ascii_case(want)))
        };
        let keep = |run: &WorkflowRun| {
            same(&opts.workflow_id, Some(&run.workflow_id))
                && same(&opts.branch, run.branch.as_deref())
                && opts
                    .status
                    .as_deref()
                    .is_none_or(|want| run_matches_status(run, want))
        };
        let (mut runs, _) = self
            .actions_pages("runs", max, GtWorkflowRun::into_model, |_| true, keep)
            .await?;
        runs.truncate(max);
        Ok(runs)
    }

    fn event_sources(&self) -> EventSources {
        EventSources {
            pull_requests: true,
            workflow_runs: true,
            comments: true,
            reviews: true,
            releases: true,
            // The feed leaves out users who keep their activity private.
            pushes: false,
        }
    }

    async fn changed_pull_requests(
        &self,
        since: Option<DateTime<Utc>>,
        max: usize,
    ) -> Result<Changes<PullRequest>> {
        let query = [
            ("state", "all".to_string()),
            ("sort", "recentupdate".to_string()),
            ("limit", "50".to_string()),
        ];
        let (items, truncated) = self
            .http
            .paginate_link_while(
                &self.repo_path("/pulls"),
                &query,
                max,
                |page: Vec<GtPullRequest>| {
                    page.into_iter().map(GtPullRequest::into_model).collect()
                },
                |page: &[PullRequest]| page.last().is_some_and(|pr| pr.updated_at >= since),
                |_| true,
            )
            .await?;
        Ok(Changes {
            items,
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
        let (items, truncated) = self
            .actions_pages(
                "runs",
                max,
                GtWorkflowRun::into_model,
                // Older Gitea versions do not say when a run was created.
                |page: &[WorkflowRun]| {
                    let mut times = page
                        .iter()
                        .rev()
                        .map(|run| run.created_at.or(run.started_at));
                    let last = times.find(Option::is_some).flatten();
                    last.is_none() || last >= since
                },
                |_| true,
            )
            .await?;
        let restarted = self.restarted_runs(&items, since).await?;
        let mut older = restarted.runs;
        if since.is_none() {
            older.extend(self.unfinished_runs().await?);
        }
        Ok(Changes {
            items,
            truncated: truncated || restarted.truncated,
            complete: false,
            older,
            older_until: restarted.until,
        })
    }

    async fn event_log(
        &self,
        log: EventLog,
        since: Option<DateTime<Utc>>,
        start: bool,
    ) -> Result<LogPage> {
        match log {
            EventLog::Comments if start => self.newest_comments().await,
            EventLog::Comments => self.new_comments(since).await,
            EventLog::Releases => {
                // Dated by the tag, which can be there long before the release. So all of the
                // newest ones are compared with those known.
                let query = [("draft", "false".to_string()), ("limit", "30".to_string())];
                let (raw, headers): (Vec<GtRelease>, HeaderMap) = self
                    .http
                    .get_json_with_headers(&self.repo_path("/releases"), &query)
                    .await?;
                let truncated = match total_count(&headers) {
                    Some(total) => total > raw.len(),
                    None => parse_next_link(&headers).is_some(),
                };
                let events: Vec<_> = raw
                    .into_iter()
                    .filter(|release| !release.draft)
                    .filter_map(|release| {
                        let at = release.published_at.or(release.created_at)?;
                        Some(ForgeEvent::release(
                            release.id?.to_string(),
                            at,
                            release.into_model(),
                        ))
                    })
                    .collect();
                Ok(LogPage {
                    newest: events.iter().map(|event| event.timestamp).max(),
                    events,
                    truncated,
                    more: false,
                    by_id: true,
                })
            }
            EventLog::Pushes => Err(Error::NotSupported {
                feature: "push events",
                forge: ForgeKind::Gitea,
            }),
        }
    }

    async fn list_pr_reviews(&self, number: u64) -> Result<Vec<Review>> {
        let (raw, _) = self
            .http
            .paginate_numbered_while(
                &self.repo_path(&format!("/pulls/{number}/reviews")),
                &[("limit", "50".to_string())],
                usize::MAX,
                |_: &[GtReview], _| true,
            )
            .await?;
        Ok(raw.into_iter().filter_map(GtReview::into_model).collect())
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

    async fn dispatch_workflow(&self, _req: &DispatchWorkflow) -> Result<DispatchedRun> {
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

    async fn list_workflow_artifacts(&self, _run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea,
        })
    }

    async fn download_workflow_artifact(&self, _artifact_id: &str) -> Result<Vec<u8>> {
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
        let raw: GtComment = self.http.patch_json(&path, &Body { body }).await?;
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
        self.update_issue_comment(number, comment_id, body).await
    }

    async fn delete_pr_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        self.delete_issue_comment(number, comment_id).await
    }

    async fn list_comment_reactions(
        &self,
        _number: u64,
        comment_id: &str,
        _is_pr: bool,
    ) -> Result<Vec<Reaction>> {
        #[derive(Deserialize)]
        struct GtReaction {
            user: Option<GtUser>,
            content: String,
            created_at: Option<DateTime<Utc>>,
        }
        let path = self.repo_path(&format!(
            "/issues/comments/{}/reactions",
            encode_segment(comment_id)
        ));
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

    async fn add_comment_reaction(
        &self,
        _number: u64,
        comment_id: &str,
        content: &str,
        _is_pr: bool,
    ) -> Result<Reaction> {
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
        let path = self.repo_path(&format!(
            "/issues/comments/{}/reactions",
            encode_segment(comment_id)
        ));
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

    async fn remove_comment_reaction(
        &self,
        _number: u64,
        comment_id: &str,
        reaction: &str,
        _is_pr: bool,
    ) -> Result<()> {
        #[derive(Serialize)]
        struct Body {
            content: String,
        }
        let path = self.repo_path(&format!(
            "/issues/comments/{}/reactions",
            encode_segment(comment_id)
        ));
        let body = Body {
            content: normalize_reaction_content(reaction),
        };
        self.http.delete_with_body(&path, Some(&body)).await
    }

    async fn list_pr_review_threads(&self, number: u64) -> Result<Vec<ReviewThread>> {
        #[derive(Deserialize)]
        struct GtReview {
            id: u64,
        }
        let reviews_path = self.repo_path(&format!("/pulls/{number}/reviews"));
        let reviews: Vec<GtReview> = self
            .http
            .paginate_link(&reviews_path, &[("limit", "50".to_string())], None)
            .await?;
        // As the forge groups them: answers belong to the review of what they answer. Its next review
        // of the same line starts another thread.
        let mut grouped: BTreeMap<(Option<String>, Option<DiffLine>, u64), ReviewThread> =
            BTreeMap::new();
        for rev in reviews {
            let comments_path =
                self.repo_path(&format!("/pulls/{number}/reviews/{}/comments", rev.id));
            let items: Vec<GtReviewComment> = match self.http.get_json(&comments_path, &[]).await {
                Ok(items) => items,
                Err(Error::NotFound(_)) => continue,
                Err(e) => return Err(e),
            };
            for item in items {
                let line = item.line();
                let key = (item.path.clone(), line, rev.id);
                let is_resolved = item.resolver.is_some();
                let id = item.id.to_string();
                let path = item.path.clone();
                let comment = item.into_model(None);
                grouped
                    .entry(key)
                    .and_modify(|t| {
                        // Only the comment that was resolved says so, not its answers.
                        t.is_resolved = t.is_resolved || is_resolved;
                        t.comments.push(comment.clone());
                    })
                    .or_insert_with(|| ReviewThread {
                        id,
                        path,
                        line: line.map(|(number, _)| number),
                        is_resolved,
                        is_outdated: false,
                        comments: vec![comment],
                    });
            }
        }
        Ok(grouped.into_values().collect())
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
        let sent: Result<GtReviewComment> = self
            .http
            .post_json(&path, &serde_json::json!({ "body": body }))
            .await;
        match sent {
            Ok(comment) => Ok(comment.into_model(Some(thread_id.to_string()))),
            Err(e) => {
                let feature = "reply_pr_review_thread (only Gitea 1.27, Forgejo 18 or newer)";
                Err(self.explain_missing_route(e, (1, 27), feature).await)
            }
        }
    }

    async fn resolve_pr_review_thread(
        &self,
        _number: u64,
        thread_id: &str,
        resolved: bool,
    ) -> Result<()> {
        let action = if resolved { "resolve" } else { "unresolve" };
        let path = self.repo_path(&format!(
            "/pulls/comments/{}/{action}",
            encode_segment(thread_id)
        ));
        match self.http.post_empty(&path, None).await {
            Ok(()) => Ok(()),
            Err(e) => {
                let feature = "resolve_pr_review_thread (only Gitea 1.26, Forgejo 18 or newer)";
                Err(self.explain_missing_route(e, (1, 26), feature).await)
            }
        }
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
        struct Operation {
            operation: &'static str,
            path: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            content: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            sha: Option<String>,
        }
        let head = confirm_branch(
            &req.expected_head_sha,
            &self.read_branch(&req.branch).await?,
        )?;
        // Gitea and Forgejo do not compare the head of the branch, only the blob of each file.
        let files = map_concurrent(req.changes.clone(), |change| {
            let http = self.http.clone();
            let api_path =
                self.repo_path(&format!("/contents/{}", encode_file_path(change.path())));
            let query = [("ref", head.clone())];
            async move {
                let existing = match http.get_json(&api_path, &query).await {
                    Ok(GtContents::File(file)) => Some(file.sha),
                    Ok(GtContents::Directory(_)) => {
                        return Err(Error::Validation(format!(
                            "'{}' is a directory, not a file",
                            change.path()
                        )));
                    }
                    Err(Error::NotFound(_)) => None,
                    Err(err) => return Err(err),
                };
                Ok(match change {
                    FileChange::Write { path, content } => Operation {
                        operation: if existing.is_some() {
                            "update"
                        } else {
                            "create"
                        },
                        path,
                        content: Some(BASE64.encode(content)),
                        sha: existing,
                    },
                    FileChange::Delete { path } if existing.is_none() => {
                        return Err(Error::Validation(format!(
                            "cannot delete '{path}': there is no such file"
                        )));
                    }
                    FileChange::Delete { path } => Operation {
                        operation: "delete",
                        path,
                        content: None,
                        sha: existing,
                    },
                })
            }
        })
        .await?;
        let committed: Result<GtFilesResponse> = self
            .http
            .post_json(
                &self.repo_path("/contents"),
                &serde_json::json!({
                    "branch": req.branch, "message": req.message, "files": files
                }),
            )
            .await;
        let current = async { self.read_branch(&req.branch).await.map(|b| Some(b.sha)) };
        explain_refusal(committed, Some(&head), None, current)
            .await
            .map(|resp| resp.commit.into_model())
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

    async fn repositories(&self, limit: Option<usize>) -> Result<Vec<GtRepo>> {
        let user_path = format!("/users/{}/repos", encode_segment(&self.owner_ref.name));
        let query = vec![("limit", "50".to_string())];
        match self.http.paginate_link(&user_path, &query, limit).await {
            Err(Error::NotFound(_)) => {
                let org_path = format!("/orgs/{}/repos", encode_segment(&self.owner_ref.name));
                self.http.paginate_link(&org_path, &query, limit).await
            }
            listed => listed,
        }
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

    fn open_repository(&self, owner: &str, name: &str) -> Result<crate::repository::Repository> {
        let repo_ref = self.owner_ref.repo_ref_with_owner(owner, name);
        let provider = GiteaRepository::from_http(self.http.clone(), repo_ref);
        Ok(crate::repository::Repository::new(std::sync::Arc::new(
            provider,
        )))
    }

    async fn get_user(&self) -> Result<User> {
        let user_path = format!("/users/{}", encode_segment(&self.owner_ref.name));
        match self.http.get_json::<GtUser>(&user_path, &[]).await {
            Ok(raw) => Ok(raw.into_model()),
            Err(Error::NotFound(_)) => {
                let org_path = format!("/orgs/{}", encode_segment(&self.owner_ref.name));
                let org: GtOrg = self.http.get_json(&org_path, &[]).await?;
                Ok(org.into_user(&self.owner_ref.name))
            }
            Err(e) => Err(e),
        }
    }

    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        let repos = self.repositories(opts.limit).await?;
        Ok(repos.into_iter().map(GtRepo::into_model).collect())
    }

    async fn list_repository_summaries(
        &self,
        opts: &crate::model::ListRepoSummariesOpts,
    ) -> Result<Vec<crate::model::RepoSummary>> {
        crate::owner::list_repository_summaries_of(self, opts, |limit| async move {
            let repos = self.repositories(limit).await?;
            let with_count = |repo: GtRepo| {
                let open_prs = repo.open_pr_counter;
                (repo.into_model(), open_prs)
            };
            Ok(repos.into_iter().map(with_count).collect())
        })
        .await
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
        let org_check = format!("/orgs/{}", encode_segment(&self.owner_ref.name));
        let endpoint = match self.http.get_json::<GtOrg>(&org_check, &[]).await {
            Ok(_) => format!("/orgs/{}/repos", encode_segment(&self.owner_ref.name)),
            Err(Error::NotFound(_)) => {
                let me: GtUser = self.http.get_json("/user", &[]).await?;
                if !me.login.eq_ignore_ascii_case(&self.owner_ref.name) {
                    return Err(Error::NotFound(format!(
                        "Gitea organization '{}' not found and authenticated user is '{}'",
                        self.owner_ref.name, me.login
                    )));
                }
                "/user/repos".to_string()
            }
            Err(e) => return Err(e),
        };
        let raw: GtRepo = self.http.post_json(&endpoint, &body).await?;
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

mod compare;
#[cfg(test)]
mod tests;
mod types;
