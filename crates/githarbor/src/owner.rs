use std::sync::Arc;

use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::error::{Error, Result};
use crate::model::{
    CommitBrief, CommitStatusState, CreateRepoRequest, ForgeKind, GetLatestReleaseOpts, IssueBrief,
    IssueStateFilter, ListCommitsOpts, ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts,
    ListRepoSummariesOpts, ListWorkflowRunsOpts, PullRequestBrief, PullRequestStateFilter,
    ReleaseBrief, RepoInfo, RepoSummary, User, WorkflowRun,
};
use crate::paths::check_repository;
use crate::repository::Repository;
use crate::traits::ForgeOwner;

/// Unified handle to a repository owner (user, organization, or group).
#[derive(Clone)]
pub struct Owner {
    inner: Arc<dyn ForgeOwner>,
}

impl std::fmt::Debug for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Owner")
            .field("forge", &self.forge())
            .field("name", &self.name())
            .finish()
    }
}

impl Owner {
    pub fn new(inner: Arc<dyn ForgeOwner>) -> Self {
        Self { inner }
    }

    pub fn forge(&self) -> ForgeKind {
        self.inner.forge()
    }

    pub fn name(&self) -> &str {
        self.inner.name()
    }

    /// Open a repository belonging to this owner, reusing the owner's HTTP pool and ETag cache.
    pub fn open_repository(&self, name: &str) -> Result<Repository> {
        check_repository(name)?;
        self.inner.open_repository(self.inner.name(), name)
    }

    pub async fn get_user(&self) -> Result<User> {
        self.inner.get_user().await
    }

    pub async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        self.inner.list_repositories(opts).await
    }

    /// Fetch batched dashboard summaries across this owner's repositories.
    ///
    /// Uses GraphQL batching on GitHub and GitLab, and bounded-concurrency dirty-gated REST
    /// enrichment (leveraging the shared ETag cache) on Gitea/Forgejo, Gitly, and GitCafe.
    pub async fn list_repository_summaries(
        &self,
        opts: &ListRepoSummariesOpts,
    ) -> Result<Vec<RepoSummary>> {
        self.inner.list_repository_summaries(opts).await
    }

    pub async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo> {
        self.inner.create_repository(req).await
    }

    pub async fn delete_repository(&self, name: &str) -> Result<()> {
        check_repository(name)?;
        self.inner.delete_repository(name).await
    }
}

/// Derive repository-level CI state from workflow / pipeline runs first (respecting allowed-to-fail
/// jobs whose workflow still completes with `success`), falling back to a raw commit status state.
pub(crate) fn aggregate_workflow_ci_state(
    workflows: &[WorkflowRun],
    fallback: CommitStatusState,
) -> CommitStatusState {
    if workflows.is_empty() {
        return fallback;
    }

    let mut has_failure = false;
    let mut has_pending = false;
    let mut all_success = true;

    for wf in workflows {
        let status = wf.status.to_ascii_lowercase();
        let conclusion = wf
            .conclusion
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();

        if matches!(
            conclusion.as_str(),
            "failure" | "failed" | "timed_out" | "startup_failure" | "error"
        ) || matches!(status.as_str(), "failed" | "failure" | "error")
        {
            has_failure = true;
            all_success = false;
        } else if matches!(
            status.as_str(),
            "in_progress"
                | "queued"
                | "waiting"
                | "pending"
                | "running"
                | "created"
                | "preparing"
                | "waiting_for_resource"
        ) {
            has_pending = true;
            all_success = false;
        } else if !matches!(
            conclusion.as_str(),
            "success" | "passed" | "skipped" | "neutral"
        ) && !matches!(status.as_str(), "success" | "passed" | "skipped")
        {
            all_success = false;
        }
    }

    if has_failure {
        CommitStatusState::Failure
    } else if has_pending {
        CommitStatusState::Pending
    } else if all_success {
        CommitStatusState::Success
    } else {
        fallback
    }
}

/// Default bounded-concurrency, dirty-gated REST implementation of
/// [`ForgeOwner::list_repository_summaries`] for REST-only forges (Gitea/Forgejo, Gitly, GitCafe)
/// and as a fallback when a GraphQL endpoint is unavailable.
pub(crate) async fn default_list_repository_summaries<O: ForgeOwner + ?Sized>(
    owner: &O,
    opts: &ListRepoSummariesOpts,
) -> Result<Vec<RepoSummary>> {
    list_repository_summaries_of(owner, opts, |limit| async move {
        let repos = owner
            .list_repositories(&ListOwnerReposOpts { limit })
            .await?;
        Ok(repos.into_iter().map(|info| (info, None)).collect())
    })
    .await
}

/// The same for a `list` that tells, where the forge does, how many pull requests are open.
pub(crate) async fn list_repository_summaries_of<O, F>(
    owner: &O,
    opts: &ListRepoSummariesOpts,
    list: impl Fn(Option<usize>) -> F,
) -> Result<Vec<RepoSummary>>
where
    O: ForgeOwner + ?Sized,
    F: Future<Output = Result<Vec<(RepoInfo, Option<u64>)>>>,
{
    let forge = owner.forge();
    // Forks and archived repositories do not count for the limit, so more may have to be read.
    let mut read = opts.limit;
    let filtered = loop {
        let mut repos = list(read).await?;
        let complete = read.is_none_or(|read| repos.len() < read);
        repos.retain(|(r, _)| {
            (!opts.exclude_forks || !r.fork) && (opts.include_archived || !r.archived)
        });
        let wanted = opts.limit.unwrap_or(usize::MAX);
        if complete || repos.len() >= wanted {
            repos.truncate(wanted);
            break repos;
        }
        read = read.map(|read| read.saturating_mul(4).max(100));
    };

    let concurrency = opts.concurrency.max(1);
    let semaphore = Arc::new(Semaphore::new(concurrency));
    let mut join_set: JoinSet<(usize, RepoSummary)> = JoinSet::new();
    let mut results: Vec<Option<RepoSummary>> = vec![None; filtered.len()];

    for (idx, (info, open_prs)) in filtered.into_iter().enumerate() {
        let activity_ts = info.pushed_at.or(info.updated_at);
        let key_lower = info.full_name.to_ascii_lowercase();
        let is_unchanged = match (opts.known_updated_at.get(&key_lower), activity_ts) {
            (Some(known), Some(current)) => current <= *known,
            _ => false,
        };

        if is_unchanged {
            let languages = info.language.iter().cloned().collect();
            results[idx] = Some(RepoSummary {
                forge,
                info,
                languages,
                head_commit: None,
                ci_state: CommitStatusState::Unknown,
                workflows: Vec::new(),
                latest_release: None,
                unreleased_commits: None,
                unreleased_capped: false,
                open_pr_count: 0,
                open_prs: Vec::new(),
                open_issue_count: 0,
                open_issues: Vec::new(),
                unchanged: true,
                warnings: Vec::new(),
            });
            continue;
        }

        let repo_handle = match owner.open_repository(&info.owner, &info.name) {
            Ok(r) => r,
            Err(err) => {
                let languages = info.language.iter().cloned().collect();
                let open_issue_count = info.open_issues_count;
                results[idx] = Some(RepoSummary {
                    forge,
                    info,
                    languages,
                    head_commit: None,
                    ci_state: CommitStatusState::Unknown,
                    workflows: Vec::new(),
                    latest_release: None,
                    unreleased_commits: None,
                    unreleased_capped: false,
                    open_pr_count: open_prs.unwrap_or(0),
                    open_prs: Vec::new(),
                    open_issue_count,
                    open_issues: Vec::new(),
                    unchanged: false,
                    warnings: vec![format!("repository could not be opened: {err}")],
                });
                continue;
            }
        };

        let sem = Arc::clone(&semaphore);
        let max_prs = opts.max_prs_per_repo;
        let max_issues = opts.max_issues_per_repo;
        let max_wfs = opts.max_workflows_per_repo;

        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let summary =
                enrich_repo_summary(info, open_prs, repo_handle, max_prs, max_issues, max_wfs)
                    .await;
            (idx, summary)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        if let Ok((idx, summary)) = joined {
            results[idx] = Some(summary);
        }
    }

    let mut out: Vec<RepoSummary> = results.into_iter().flatten().collect();
    out.sort_by(|a, b| {
        let ta = a.info.pushed_at.or(a.info.updated_at);
        let tb = b.info.pushed_at.or(b.info.updated_at);
        tb.cmp(&ta)
    });
    Ok(out)
}

/// The value, or its default with a warning. An absent thing (no release, an empty repository) or a
/// feature the forge lacks is not worth one.
fn or_warn<T: Default>(warnings: &mut Vec<String>, what: &str, result: Result<T>) -> T {
    match result {
        Ok(value) => value,
        Err(Error::NotFound(_) | Error::NotSupported { .. }) => T::default(),
        // Gitea answers 409 for the commits of a repository without any.
        Err(Error::Validation(message)) if message.to_ascii_lowercase().contains("is empty") => {
            T::default()
        }
        Err(err) => {
            warnings.push(format!("{what} unavailable: {err}"));
            T::default()
        }
    }
}

async fn enrich_repo_summary(
    info: RepoInfo,
    open_pr_count: Option<u64>,
    repo: Repository,
    max_prs: usize,
    max_issues: usize,
    max_workflows: usize,
) -> RepoSummary {
    let caps = repo.capabilities();
    let default_branch = info.default_branch.clone();

    let prs_fut = async {
        if max_prs == 0 {
            return Ok(Vec::new());
        }
        repo.list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::Open,
            limit: Some(max_prs),
            ..Default::default()
        })
        .await
    };

    let issues_fut = async {
        if max_issues == 0 {
            return Ok(Vec::new());
        }
        repo.list_issues(&ListIssuesOpts {
            state: IssueStateFilter::Open,
            labels: Vec::new(),
            limit: Some(max_issues),
        })
        .await
    };

    let release_fut = async {
        if !caps.releases {
            return Ok(None);
        }
        repo.get_latest_release(&GetLatestReleaseOpts {
            include_prereleases: false,
            include_drafts: false,
        })
        .await
        .map(Some)
    };

    let workflows_fut = async {
        if !caps.workflows || max_workflows == 0 || default_branch.is_empty() {
            return Ok(Vec::new());
        }
        repo.list_workflow_runs(&ListWorkflowRunsOpts {
            workflow_id: None,
            branch: Some(default_branch.clone()),
            status: None,
            limit: Some(max_workflows),
        })
        .await
    };

    let status_fut = async {
        if default_branch.is_empty() {
            return Ok(None);
        }
        repo.get_commit_status(&default_branch).await.map(Some)
    };

    let head_commit_fut = async {
        if default_branch.is_empty() {
            return Ok(None);
        }
        repo.list_commits(&ListCommitsOpts {
            branch: Some(default_branch.clone()),
            limit: Some(1),
            ..Default::default()
        })
        .await
        .map(|mut v| v.pop())
    };

    let (prs, issues, latest_rel, raw_workflows, commit_status, head_commit_raw) = tokio::join!(
        prs_fut,
        issues_fut,
        release_fut,
        workflows_fut,
        status_fut,
        head_commit_fut
    );

    let mut warnings = Vec::new();
    // A mirror answers "not supported" for pull requests that exist elsewhere, so that is told too.
    let prs = match prs {
        Err(err @ Error::NotSupported { .. }) => {
            warnings.push(format!("pull requests unavailable: {err}"));
            Vec::new()
        }
        prs => or_warn(&mut warnings, "pull requests", prs),
    };
    let issues = or_warn(&mut warnings, "issues", issues);
    let latest_rel = or_warn(&mut warnings, "latest release", latest_rel);
    let raw_workflows = or_warn(&mut warnings, "workflow runs", raw_workflows);
    let commit_status = or_warn(&mut warnings, "commit status", commit_status);
    let head_commit_raw = or_warn(&mut warnings, "head commit", head_commit_raw);

    // Deduplicate workflows by name, keeping the latest run per workflow
    let mut wf_by_name = std::collections::BTreeMap::<String, WorkflowRun>::new();
    for wf in raw_workflows {
        let replace = match wf_by_name.get(&wf.name) {
            None => true,
            Some(existing) => wf.updated_at > existing.updated_at,
        };
        if replace {
            wf_by_name.insert(wf.name.clone(), wf);
        }
    }
    let workflows: Vec<WorkflowRun> = wf_by_name.into_values().collect();

    let fallback_ci = commit_status
        .as_ref()
        .map(|s| s.state)
        .unwrap_or(CommitStatusState::Unknown);
    let ci_state = aggregate_workflow_ci_state(&workflows, fallback_ci);

    let head_commit = head_commit_raw.map(|c| CommitBrief {
        sha: c.sha,
        headline: c.message.lines().next().unwrap_or_default().to_string(),
        author: c.author.and_then(|u| u.name.or(Some(u.username))),
        committed_at: c.created_at,
        url: c.url,
    });

    // If we have a release tag and default branch, compare to get unreleased commit count
    let unreleased_commits = if let Some(ref rel) = latest_rel {
        if !default_branch.is_empty() {
            let compared = repo
                .compare_branches(&rel.tag_name, &default_branch)
                .await
                .map(Some);
            or_warn(&mut warnings, "unreleased commits", compared)
                .and_then(|cmp| cmp.ahead_by.or(Some(cmp.commits.len() as u64)))
        } else {
            None
        }
    } else {
        None
    };

    let latest_release = latest_rel.map(|r| ReleaseBrief {
        tag_name: r.tag_name,
        name: (!r.name.is_empty()).then_some(r.name),
        prerelease: r.prerelease,
        commit_sha: r.target_commitish,
        published_at: r.published_at.or(r.created_at),
        url: r.url,
    });

    let open_prs: Vec<PullRequestBrief> = prs
        .into_iter()
        .map(|p| PullRequestBrief {
            number: p.number,
            title: p.title,
            draft: p.draft,
            author: p.author.map(|u| u.username),
            review_decision: None,
            ci_state: CommitStatusState::Unknown,
            updated_at: p.updated_at.or(p.created_at),
            url: p.url,
            visibility: p.visibility,
        })
        .collect();

    let open_issues: Vec<IssueBrief> = issues
        .into_iter()
        .map(|i| IssueBrief {
            number: i.number,
            title: i.title,
            author: i.author.map(|u| u.username),
            labels: i.labels,
            updated_at: i.updated_at.or(i.created_at),
            url: i.url,
            visibility: i.visibility,
        })
        .collect();

    let listed = open_prs.len() as u64;
    if open_pr_count.is_none() && max_prs > 0 && open_prs.len() >= max_prs {
        warnings.push(format!(
            "open_pr_count is a lower bound: only the first {max_prs} pull requests were read"
        ));
    }
    let open_pr_count = open_pr_count.unwrap_or(0).max(listed);
    let open_issue_count = info.open_issues_count.max(open_issues.len() as u64);
    let languages = info.language.iter().cloned().collect();

    RepoSummary {
        forge: repo.forge(),
        info,
        languages,
        head_commit,
        ci_state,
        workflows,
        latest_release,
        unreleased_commits,
        unreleased_capped: false,
        open_pr_count,
        open_prs,
        open_issue_count,
        open_issues,
        unchanged: false,
        warnings,
    }
}
