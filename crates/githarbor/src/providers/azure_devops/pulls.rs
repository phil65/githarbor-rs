//! Pull request helpers: models, diffs, threads, completion and branch policies.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};

use super::AzureDevOpsRepository;
use super::client::{paginate_skip, paginate_token};
use super::patch::{FileDiff, file_diff};
use super::types::*;
use crate::concurrent::map_concurrent;
use crate::error::{Error, Result};
use crate::head::explain_refusal;
use crate::model::{
    Comment, CommitStatusState, CreatePullRequestReviewComment, PullRequest, PullRequestState,
    ReviewLineComment, ReviewThread, StatusCheck, SubmitReview,
};
use crate::review::Written;

/// Lists cut descriptions at this many UTF-16 units; only a single pull request has all of it.
const LIST_DESCRIPTION_LIMIT: usize = 400;

/// Code of "the source branch has been modified since the last merge attempt" (HTTP 409).
const SOURCE_MODIFIED: &str = "TF401192";

/// Artifact-scoped policy evaluations are still a preview resource in 7.1.
const POLICY_EVALUATIONS_VERSION: &str = "7.1-preview.1";

/// A comment id is only unique within its thread, so ids are `{thread}:{comment}`.
pub(super) fn comment_key(thread: u64, comment: u64) -> String {
    format!("{thread}:{comment}")
}

pub(super) fn parse_comment_key(id: &str) -> Result<(u64, u64)> {
    id.split_once(':')
        .and_then(|(t, c)| Some((t.trim().parse().ok()?, c.trim().parse().ok()?)))
        .ok_or_else(|| {
            Error::Validation(format!(
                "invalid Azure DevOps pull request comment id '{id}' (expected 'thread:comment')"
            ))
        })
}

impl AzureDevOpsRepository {
    pub(super) fn pull_path(&self, number: u64, suffix: &str) -> String {
        self.git(&format!("/pullRequests/{number}{suffix}"))
    }

    pub(super) async fn raw_pull(&self, number: u64) -> Result<AzPullRequest> {
        self.http.get_json(&self.pull_path(number, ""), &[]).await
    }

    pub(super) async fn list_raw_pulls(
        &self,
        query: &[(&str, String)],
        limit: Option<usize>,
        predicate: impl FnMut(&AzPullRequest) -> bool,
    ) -> Result<Vec<AzPullRequest>> {
        paginate_skip(
            &self.http,
            &self.git("/pullrequests"),
            query,
            ("$skip", "$top"),
            limit,
            predicate,
        )
        .await
    }

    /// Replace descriptions the list endpoint cut off with the full ones.
    pub(super) async fn full_descriptions(
        &self,
        mut pulls: Vec<AzPullRequest>,
    ) -> Result<Vec<AzPullRequest>> {
        let cut: Vec<u64> = pulls
            .iter()
            .filter(|p| {
                p.description
                    .as_ref()
                    .is_some_and(|d| d.encode_utf16().count() >= LIST_DESCRIPTION_LIMIT)
            })
            .map(|p| p.pull_request_id)
            .collect();
        let full = map_concurrent(cut, |number| {
            let (http, path) = (self.http.clone(), self.pull_path(number, ""));
            async move { http.get_json::<AzPullRequest>(&path, &[]).await }
        })
        .await?;
        let mut full: HashMap<u64, Option<String>> = full
            .into_iter()
            .map(|p| (p.pull_request_id, p.description))
            .collect();
        for pull in &mut pulls {
            if let Some(description) = full.remove(&pull.pull_request_id) {
                pull.description = description;
            }
        }
        Ok(pulls)
    }

    async fn raw_iterations(&self, number: u64) -> Result<Vec<AzIteration>> {
        let list: AzList<AzIteration> = self
            .http
            .get_json(&self.pull_path(number, "/iterations"), &[])
            .await?;
        Ok(list.value)
    }

    /// A single pull request with its labels and the current head commit.
    pub(super) async fn pull(&self, number: u64) -> Result<PullRequest> {
        let mut raw = self.raw_pull(number).await?;
        if raw.labels.is_none() {
            raw.labels = Some(self.pull_labels(&raw).await?);
        }
        let head = self.current_head(&raw).await?;
        let mut pull = self.pull_model(raw);
        pull.head_sha = head;
        Ok(pull)
    }

    /// The head commit, also while `lastMergeSourceCommit` is still the previous one.
    pub(super) async fn current_head(&self, raw: &AzPullRequest) -> Result<Option<String>> {
        if !raw.head_is_stale() {
            return Ok(raw.head_sha().map(str::to_string));
        }
        self.pushed_head(raw).await
    }

    /// The tip of the source branch, also before Azure DevOps has noticed a push to it: the pull
    /// request itself then still looks settled. The branch of a fork is another repository's, so its
    /// last known push has to do.
    pub(super) async fn source_tip(&self, raw: &AzPullRequest) -> Result<Option<String>> {
        if raw.state() != PullRequestState::Open {
            return Ok(raw.head_sha().map(str::to_string));
        }
        if raw.fork_source.is_none() {
            let name = &raw.source_ref_name;
            let filter = name.trim_start_matches("refs/").to_string();
            // Every ref that starts like it.
            let refs = paginate_token(
                &self.http,
                &self.git("/refs"),
                &[("filter", filter)],
                Some(1),
                |r: &AzRef| r.name == *name,
            )
            .await?;
            if let Some(found) = refs.into_iter().next() {
                return Ok(Some(found.object_id));
            }
        }
        self.pushed_head(raw).await
    }

    /// The head of the last push that Azure DevOps has recorded for the pull request.
    async fn pushed_head(&self, raw: &AzPullRequest) -> Result<Option<String>> {
        let known = || raw.head_sha().map(str::to_string);
        match self.raw_iterations(raw.pull_request_id).await {
            Ok(iterations) => Ok(iterations
                .into_iter()
                .max_by_key(|i| i.id)
                .and_then(|i| i.source_ref_commit)
                .map(|c| c.commit_id)
                .or_else(known)),
            // Iterations need a sign-in even in public projects.
            Err(Error::Auth(_)) => Ok(known()),
            Err(e) => Err(e),
        }
    }

    /// Why a completion pinned to `pinned` was refused.
    pub(super) async fn explain_completion<T>(
        &self,
        result: Result<T>,
        pinned: Option<&str>,
        number: u64,
    ) -> Result<T> {
        let (Err(Error::Validation(text)), Some(expected)) = (&result, pinned) else {
            return result;
        };
        let head = match self.raw_pull(number).await {
            Ok(raw) => self.source_tip(&raw).await.ok().flatten(),
            Err(_) => None,
        };
        let same = head
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(expected));
        if same && text.contains(SOURCE_MODIFIED) {
            return Err(Error::Validation(format!(
                "Azure DevOps has not processed the last push to pull request #{number} yet; try \
                 again in a moment ({text})"
            )));
        }
        explain_refusal(result, pinned, Some(SOURCE_MODIFIED), async { Ok(head) }).await
    }

    /// A single pull request comes without labels, and the labels endpoint needs a sign-in even in
    /// public projects; the list endpoint includes them for everybody.
    async fn pull_labels(&self, raw: &AzPullRequest) -> Result<Vec<AzPrLabel>> {
        let number = raw.pull_request_id;
        match self
            .http
            .get_json::<AzList<AzPrLabel>>(&self.pull_path(number, "/labels"), &[])
            .await
        {
            Ok(list) => return Ok(list.value),
            Err(Error::Auth(_)) => {}
            Err(e) => return Err(e),
        }
        let query = [
            ("searchCriteria.status", "all".to_string()),
            ("searchCriteria.sourceRefName", raw.source_ref_name.clone()),
            ("searchCriteria.targetRefName", raw.target_ref_name.clone()),
        ];
        let found = self
            .list_raw_pulls(&query, Some(1), |p| p.pull_request_id == number)
            .await?;
        Ok(found
            .into_iter()
            .next()
            .and_then(|p| p.labels)
            .unwrap_or_default())
    }

    pub(super) fn pull_model(&self, raw: AzPullRequest) -> PullRequest {
        let state = raw.state();
        let mergeable = raw.mergeable();
        let merged = state == PullRequestState::Merged;
        let closed = state != PullRequestState::Open;
        let from_fork = raw.fork_source.is_some();
        let head_repo = match raw.fork_source {
            Some(ref fork) => fork.repository.as_ref().and_then(|r| {
                let project = r.project.as_ref().filter(|p| !p.name.is_empty())?;
                (!r.name.is_empty()).then(|| format!("{}/{}/{}", self.org, project.name, r.name))
            }),
            None => Some(self.full_name()),
        };
        PullRequest {
            number: raw.pull_request_id,
            title: raw.title,
            body: raw.description.unwrap_or_default(),
            state,
            draft: raw.is_draft,
            source_branch: short_ref(&raw.source_ref_name).to_string(),
            target_branch: short_ref(&raw.target_ref_name).to_string(),
            head_sha: raw.last_merge_source_commit.map(|c| c.commit_id),
            head_repo,
            from_fork: Some(from_fork),
            author: raw.created_by.map(AzIdentity::into_user),
            // Azure DevOps pull requests have reviewers, but no assignees.
            assignees: Vec::new(),
            labels: raw
                .labels
                .unwrap_or_default()
                .into_iter()
                .filter_map(AzPrLabel::into_label)
                .collect(),
            merged_by: raw.closed_by.filter(|_| merged).map(AzIdentity::into_user),
            mergeable,
            commits_count: None,
            review_comments_count: None,
            additions: None,
            deletions: None,
            changed_files: None,
            created_at: raw.creation_date,
            updated_at: None,
            merged_at: raw.closed_date.filter(|_| merged),
            closed_at: raw.closed_date.filter(|_| closed),
            url: Some(self.pull_url(raw.pull_request_id)),
            visibility: None,
        }
    }

    fn pull_url(&self, number: u64) -> String {
        format!("{}/pullrequest/{number}", self.repo_url())
    }

    // --- Diffs ---------------------------------------------------------------------------

    /// All changed files between two commits' merge base and `head`, plus ahead / behind counts.
    pub(super) async fn changed_files(
        &self,
        base: &str,
        head: &str,
    ) -> Result<(Vec<ChangedFile>, Option<u64>, Option<u64>)> {
        let path = self.git("/diffs/commits");
        let mut files = Vec::new();
        let mut skip = 0;
        loop {
            let query = [
                ("baseVersionType", "commit".to_string()),
                ("baseVersion", base.to_string()),
                ("targetVersionType", "commit".to_string()),
                ("targetVersion", head.to_string()),
                ("diffCommonCommit", "true".to_string()),
                ("$skip", skip.to_string()),
                ("$top", "1000".to_string()),
            ];
            let page: AzCommitDiffs = self.http.get_json(&path, &query).await?;
            files.extend(page.changes.iter().filter_map(AzChange::file));
            skip += page.changes.len();
            if page.all_changes_included || page.changes.is_empty() {
                return Ok((files, page.ahead_count, page.behind_count));
            }
        }
    }

    /// Diff every file from its two blobs. The last result is kept: asking for the files and the
    /// unified diff of a pull request (often at the same time) reads the blobs once.
    pub(super) async fn diff_files(
        &self,
        base: &str,
        head: &str,
        files: Vec<ChangedFile>,
    ) -> Result<Arc<Vec<FileDiff>>> {
        let key = (base.to_string(), head.to_string());
        let mut last = self.last_diff.lock().await;
        if let Some((cached, diffs)) = last.as_ref()
            && *cached == key
        {
            return Ok(diffs.clone());
        }
        let blob = |id: &Option<String>| id.as_ref().map(|id| self.git(&format!("/blobs/{id}")));
        let diffs = map_concurrent(files, |file| {
            let http = self.http.clone();
            // Nothing to read when the content did not change, or when it is another repository's.
            let same = file.old_blob == file.new_blob || file.submodule;
            let paths = if same {
                (None, None)
            } else {
                (blob(&file.old_blob), blob(&file.new_blob))
            };
            async move {
                let read = async |path: Option<String>| match path {
                    Some(p) => {
                        http.get_bytes(&p, &[("$format", "octetStream".to_string())])
                            .await
                    }
                    None => Ok(Vec::new()),
                };
                let (old, new) = tokio::try_join!(read(paths.0), read(paths.1))?;
                tokio::task::spawn_blocking(move || file_diff(&file, &old, &new))
                    .await
                    .map_err(|e| Error::Io(std::io::Error::other(e)))
            }
        })
        .await?;
        let diffs = Arc::new(diffs);
        *last = Some((key, diffs.clone()));
        Ok(diffs)
    }

    /// Diff of the head that `get_pull_request` reports, by its commit: `lastMergeSourceCommit` is
    /// still the previous head right after a push. Every comparison starts at the common commit, so
    /// the target does not have to be of the same trial merge.
    pub(super) async fn pull_diff(&self, number: u64) -> Result<Arc<Vec<FileDiff>>> {
        let raw = self.raw_pull(number).await?;
        let head = self.current_head(&raw).await?;
        let (Some(head), Some(base)) = (head, raw.last_merge_target_commit.as_ref()) else {
            return Err(Error::Validation(format!(
                "Azure DevOps has not computed the changes of pull request #{number} yet"
            )));
        };
        let (base, head) = (&base.commit_id, &head);
        let (files, _, _) = self.changed_files(base, head).await?;
        self.diff_files(base, head, files).await
    }

    // --- Comments and threads ------------------------------------------------------------

    /// Threads with at least one comment written by somebody.
    pub(super) async fn threads(&self, number: u64) -> Result<Vec<AzThread>> {
        let list: AzList<AzThread> = self
            .http
            .get_json(&self.pull_path(number, "/threads"), &[])
            .await?;
        Ok(list
            .value
            .into_iter()
            .filter_map(|mut t| {
                t.comments.retain(AzComment::is_visible);
                (!t.is_deleted && !t.comments.is_empty()).then_some(t)
            })
            .collect())
    }

    pub(super) fn comment_model(&self, number: u64, thread: u64, raw: AzComment) -> Comment {
        let created_at = raw.published_date.unwrap_or_default();
        Comment {
            id: comment_key(thread, raw.id),
            body: raw.content.unwrap_or_default(),
            author: raw.author.unwrap_or_default().into_user(),
            created_at,
            updated_at: raw.last_content_updated_date.filter(|d| *d != created_at),
            reply_to: raw
                .parent_comment_id
                .filter(|p| *p > 0)
                .map(|p| comment_key(thread, p)),
            url: Some(format!("{}?discussionId={thread}", self.pull_url(number))),
        }
    }

    pub(super) fn thread_model(&self, number: u64, raw: AzThread) -> ReviewThread {
        ReviewThread {
            id: raw.id.to_string(),
            path: raw.file_path().map(|p| trim_slash(p).to_string()),
            line: raw.thread_context.as_ref().and_then(AzThreadContext::line),
            is_resolved: raw.is_resolved(),
            // Azure DevOps moves a thread along with later pushes and does not mark it outdated.
            is_outdated: false,
            comments: raw
                .comments
                .into_iter()
                .map(|c| self.comment_model(number, raw.id, c))
                .collect(),
        }
    }

    /// Open a thread (status `active`, like the web UI) and return its first comment.
    pub(super) async fn create_thread(
        &self,
        number: u64,
        body: &str,
        context: Option<(Value, Value)>,
    ) -> Result<Comment> {
        let mut payload = json!({
            "comments": [{ "parentCommentId": 0, "content": body, "commentType": "text" }],
            "status": "active",
        });
        if let Some((thread, pull)) = context {
            payload["threadContext"] = thread;
            payload["pullRequestThreadContext"] = pull;
        }
        let raw: AzThread = self
            .http
            .post_json(&self.pull_path(number, "/threads"), &payload)
            .await?;
        let first = raw
            .comments
            .into_iter()
            .next()
            .ok_or_else(|| Error::Decode {
                context: "pull request thread".into(),
                message: "the created thread has no comment".into(),
            })?;
        Ok(self.comment_model(number, raw.id, first))
    }

    pub(super) async fn create_review_comment(
        &self,
        req: &CreatePullRequestReviewComment,
    ) -> Result<Comment> {
        let comment = req.line_comment();
        let contexts = self
            .thread_contexts(req.number, &req.commit_id, std::slice::from_ref(&comment))
            .await?;
        self.create_thread(req.number, &req.body, contexts.into_iter().next())
            .await
    }

    /// Where each comment goes in the diff of the iteration (push) whose head is `commit`, or of
    /// the latest one. Fails if one of them has no place, before anything is written.
    async fn thread_contexts(
        &self,
        number: u64,
        commit: &str,
        comments: &[ReviewLineComment],
    ) -> Result<Vec<(Value, Value)>> {
        let iterations = self.raw_iterations(number).await?;
        let latest = iterations.iter().max_by_key(|i| i.id);
        let iteration = if commit.is_empty() {
            latest
        } else {
            iterations.iter().rev().find(|i| {
                i.source_ref_commit
                    .as_ref()
                    .is_some_and(|c| c.commit_id.eq_ignore_ascii_case(commit))
            })
        };
        let iteration = iteration.map(|i| i.id).ok_or_else(|| {
            Error::Validation(format!(
                "commit '{commit}' is not the head of an iteration (push) of pull request #{number}"
            ))
        })?;

        let file_path = |c: &ReviewLineComment| format!("/{}", trim_slash(&c.path));
        let mut wanted: HashSet<String> = comments.iter().map(file_path).collect();
        let mut tracking_ids = HashMap::new();
        let changes_path = self.pull_path(number, &format!("/iterations/{iteration}/changes"));
        let mut skip = 0;
        while !wanted.is_empty() {
            let query = [("$top", "2000".to_string()), ("$skip", skip.to_string())];
            let page: AzIterationChanges = self.http.get_json(&changes_path, &query).await?;
            for change in page.change_entries {
                if let Some(path) = change.item.path.and_then(|p| wanted.take(&p)) {
                    tracking_ids.insert(path, change.change_tracking_id);
                }
            }
            match page.next_skip {
                Some(next) if next > skip => skip = next,
                _ => break,
            }
        }
        comments
            .iter()
            .map(|comment| {
                let path = file_path(comment);
                let Some(tracking_id) = tracking_ids.get(&path) else {
                    return Err(Error::Validation(format!(
                        "pull request #{number} does not change '{}'",
                        comment.path
                    )));
                };
                let (start, end) = if comment.is_old_side() {
                    ("leftFileStart", "leftFileEnd")
                } else {
                    ("rightFileStart", "rightFileEnd")
                };
                let first = comment.range_start().unwrap_or(comment.line);
                let thread = json!({
                    "filePath": path,
                    start: { "line": first, "offset": 1 },
                    end: { "line": comment.line, "offset": 1 },
                });
                // Equal iterations mean: compared with the common commit of source and target
                // ("Pull Request Threads - Create", `CommentIterationContext`), like the change
                // list read above.
                let pull = json!({
                    "changeTrackingId": tracking_id,
                    "iterationContext": {
                        "firstComparingIteration": iteration,
                        "secondComparingIteration": iteration,
                    },
                });
                Ok((thread, pull))
            })
            .collect()
    }

    /// Post the line comments of a review and then its text, but not the vote. Returns the comment
    /// to report (the text, else the first line comment) and what is written.
    pub(super) async fn post_review(
        &self,
        number: u64,
        req: &SubmitReview,
        head: Option<&str>,
    ) -> Result<(Comment, Written)> {
        let contexts = self
            .thread_contexts(number, head.unwrap_or_default(), &req.comments)
            .await?;
        let mut written = Written::of(&req.comments);
        let mut main = None;
        for (comment, context) in req.comments.iter().zip(contexts) {
            match self
                .create_thread(number, &comment.body, Some(context))
                .await
            {
                Ok(posted) => {
                    written.posted.push(posted.id.clone());
                    main.get_or_insert(posted);
                }
                Err(e) => return Err(written.comment_failed(e)),
            }
        }
        if !req.body.trim().is_empty() {
            match self.create_thread(number, &req.body, None).await {
                Ok(posted) => main = Some(posted),
                Err(e) => return Err(written.summary_failed(e)),
            }
            written.summary = Some(true);
        }
        let main = main.ok_or_else(|| Error::Validation("an empty review".into()))?;
        Ok((main, written))
    }

    /// Identity of the token's user, needed to vote.
    pub(super) async fn viewer(&self) -> Result<AzConnectedUser> {
        let path = self.org_api("connectionData", "7.1-preview.1");
        let data: AzConnectionData = self.http.get_json(&path, &[]).await?;
        data.authenticated_user
            // The fixed id Azure DevOps reports for anonymous callers.
            .filter(|u| !u.id.starts_with("aaaaaaaa-aaaa-aaaa-aaaa-"))
            .ok_or_else(|| Error::Auth("a token is required to review a pull request".into()))
    }

    // --- Completion ----------------------------------------------------------------------

    /// Completing is asynchronous: the pull request stays `active` (or is `completed` with a
    /// `notSet` or `queued` merge) until the merge commit has been pushed to the target branch.
    ///
    /// `pinned` is the head that was expected: a push in the meantime cancels the completion.
    pub(super) async fn wait_completed(
        &self,
        mut raw: AzPullRequest,
        pinned: Option<&str>,
    ) -> Result<()> {
        let number = raw.pull_request_id;
        let deadline = tokio::time::Instant::now() + self.poll.timeout;
        let mut delay = self.poll.initial;
        loop {
            if raw.is_merged() {
                return Ok(());
            }
            if let (Some(expected), Some(head)) = (pinned, raw.head_sha())
                && raw.state() == PullRequestState::Open
                && !raw.head_is_stale()
                && !head.eq_ignore_ascii_case(expected)
            {
                return Err(Error::HeadMoved {
                    expected: expected.to_string(),
                    actual: Some(head.to_string()),
                });
            }
            if raw.merge_failed() {
                let failed = Err(Error::Validation(format!(
                    "merge of pull request #{number} failed: {}",
                    raw.merge_failure_message
                        .or(raw.merge_status)
                        .unwrap_or_default()
                )));
                return self.explain_completion(failed, pinned, number).await;
            }
            if raw.state() == PullRequestState::Closed {
                return Err(Error::Validation(format!(
                    "pull request #{number} was abandoned"
                )));
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(Error::Validation(format!(
                    "pull request #{number} was not completed within {}s; a branch policy may \
                     block it, or it may still complete on the server",
                    self.poll.timeout.as_secs()
                )));
            }
            tokio::time::sleep(delay.min(deadline - now)).await;
            delay = (delay * 2).min(self.poll.max);
            raw = self.raw_pull(number).await?;
        }
    }

    // --- Checks --------------------------------------------------------------------------

    /// Open pull requests whose source branch is at `sha`, plus a check for each one where that
    /// could not be found out. With `branch`, only pull requests from a branch of that name.
    ///
    /// `lastMergeSourceCommit` is the head the last trial merge saw. It is the previous head for a
    /// while after a push, so the branches themselves are asked as well, or the iterations for a
    /// fork.
    pub(super) async fn open_pulls_at(
        &self,
        sha: &str,
        branch: Option<&str>,
    ) -> Result<(Vec<AzPullRequest>, Vec<StatusCheck>)> {
        let mut query = vec![("searchCriteria.status", "active".to_string())];
        if let Some(branch) = branch {
            query.push((
                "searchCriteria.sourceRefName",
                format!("refs/heads/{branch}"),
            ));
        }
        let open = self.list_raw_pulls(&query, None, |_| true).await?;
        let tips: Vec<String> = match branch {
            Some(branch) => vec![format!("refs/heads/{branch}")],
            None if open
                .iter()
                .any(|p| p.fork_source.is_none() && p.head_sha() != Some(sha)) =>
            {
                let query = [
                    ("filter", "heads/".to_string()),
                    ("$top", "1000".to_string()),
                ];
                paginate_token(&self.http, &self.git("/refs"), &query, None, |r: &AzRef| {
                    r.object_id.eq_ignore_ascii_case(sha)
                })
                .await?
                .into_iter()
                .map(|r| r.name)
                .collect()
            }
            None => Vec::new(),
        };
        let (mut found, mut unclear) = (Vec::new(), Vec::new());
        for pull in open {
            let here = if pull.head_sha() == Some(sha) {
                true
            } else if pull.fork_source.is_none() {
                tips.contains(&pull.source_ref_name)
            } else if pull.head_is_stale() {
                match self.raw_iterations(pull.pull_request_id).await {
                    Ok(iterations) => iterations
                        .iter()
                        .max_by_key(|i| i.id)
                        .and_then(|i| i.source_ref_commit.as_ref())
                        .is_some_and(|c| c.commit_id.eq_ignore_ascii_case(sha)),
                    Err(Error::Auth(_)) => {
                        unclear.push(self.pull_check(
                            pull.pull_request_id,
                            "head",
                            CommitStatusState::Unknown,
                            "its new head commit is not readable with the current credentials",
                        ));
                        false
                    }
                    Err(e) => return Err(e),
                }
            } else {
                false
            };
            if here {
                found.push(pull);
            }
        }
        Ok((found, unclear))
    }

    /// A check about a pull request itself, for what cannot be read or does not exist yet.
    fn pull_check(
        &self,
        number: u64,
        what: &str,
        state: CommitStatusState,
        description: &str,
    ) -> StatusCheck {
        StatusCheck {
            context: format!("pull request #{number} {what}"),
            state,
            description: Some(description.to_string()),
            target_url: Some(self.pull_url(number)),
            created_at: None,
            updated_at: None,
        }
    }

    /// Checks Azure DevOps keeps on the pull request instead of its head commit: build-validation
    /// and status policies, and the statuses posted for it. Only those about `sha` count: right
    /// after a push, the pull request still has the results of the previous head.
    pub(super) async fn pull_checks(
        &self,
        pull: &AzPullRequest,
        sha: &str,
    ) -> Result<Vec<StatusCheck>> {
        let number = pull.pull_request_id;
        let policies_apply = pull.head_sha() == Some(sha);
        let policies = async {
            if policies_apply {
                self.policy_checks(pull).await
            } else {
                Ok(Vec::new())
            }
        };
        let (policies, statuses) = tokio::join!(policies, self.pull_status_checks(number, sha));
        let (statuses, has_iteration) = match statuses {
            Ok((found, has_iteration)) => (Ok(found), has_iteration),
            Err(e) => (Err(e), true),
        };
        let mut checks = Vec::new();
        if pull.head_is_stale() || !policies_apply || !has_iteration {
            checks.push(self.pull_check(
                number,
                "merge",
                CommitStatusState::Pending,
                "Azure DevOps has not processed this commit yet",
            ));
        }
        for (what, result) in [("policies", policies), ("statuses", statuses)] {
            match result {
                Ok(found) => checks.extend(found),
                // Not readable without a sign-in, even in a public project. Say so: leaving them
                // out could show a pull request with a failed build as green.
                Err(Error::Auth(_)) => checks.push(self.pull_check(
                    number,
                    what,
                    CommitStatusState::Unknown,
                    "not readable with the current credentials",
                )),
                Err(e) => return Err(e),
            }
        }
        Ok(checks)
    }

    async fn policy_checks(&self, pull: &AzPullRequest) -> Result<Vec<StatusCheck>> {
        let project_id = self.ids().await?.project.clone();
        let artifact = format!(
            "vstfs:///CodeReview/CodeReviewId/{project_id}/{}",
            pull.pull_request_id
        );
        let evaluations: Vec<AzPolicyEvaluation> = paginate_skip(
            &self.http,
            &self.api_version("policy/evaluations", POLICY_EVALUATIONS_VERSION),
            &[("artifactId", artifact)],
            ("$skip", "$top"),
            None,
            |_| true,
        )
        .await?;
        let project_url = self.project_url();
        Ok(evaluations
            .into_iter()
            .filter_map(|e| e.into_check(&project_url, pull.is_draft))
            .collect())
    }

    /// The statuses of a pull request that are about `sha` or about no iteration (push) at all, and
    /// `false` if others were left out because there is no iteration for `sha` yet.
    async fn pull_status_checks(&self, number: u64, sha: &str) -> Result<(Vec<StatusCheck>, bool)> {
        let list: AzList<AzStatus> = self
            .http
            .get_json(&self.pull_path(number, "/statuses"), &[])
            .await?;
        let by_iteration = list.value.iter().any(|s| s.iteration_id.is_some());
        let iteration = if by_iteration {
            self.raw_iterations(number)
                .await?
                .iter()
                .filter(|i| {
                    let commit = i.source_ref_commit.as_ref();
                    commit.is_some_and(|c| c.commit_id.eq_ignore_ascii_case(sha))
                })
                .map(|i| i.id)
                .max()
        } else {
            None
        };
        // Every post adds a status; the newest one of a context counts.
        let mut latest: Vec<AzStatus> = Vec::new();
        for status in list.value {
            if status.iteration_id.is_some() && status.iteration_id != iteration {
                continue;
            }
            let context = status.context_name();
            match latest.iter_mut().find(|s| s.context_name() == context) {
                Some(known) if known.id < status.id => *known = status,
                Some(_) => {}
                None => latest.push(status),
            }
        }
        let project_url = self.project_url();
        let checks = latest
            .into_iter()
            .filter_map(|s| s.into_check(&project_url))
            .collect();
        Ok((checks, !by_iteration || iteration.is_some()))
    }
}
