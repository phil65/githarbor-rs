//! Live smoke tests against real public repositories on GitHub, GitLab, Codeberg (Forgejo), and the
//! optional forges that allow anonymous reads.
//!
//! Run manually with:
//! `mbx test -p githarbor --test live_forges -- --ignored --nocapture`

use githarbor::{
    ClientOptions, Error, EventKind, ForgeKind, ListCommitsOpts, ListIssuesOpts, ListReleasesOpts,
    PollEventsOpts, SearchCodeOpts, SearchIssuesOpts, open, open_auto,
};

#[tokio::test]
#[ignore = "hits live GitHub API"]
async fn live_github_public_repo() {
    let repo = open(
        "https://github.com/phil65/githarbor",
        ClientOptions::default(),
    )
    .unwrap();

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.owner, "phil65");
    assert_eq!(info.name, "githarbor");
    assert!(!info.default_branch.is_empty());

    // Second call should hit the ETag cache (304 Not Modified on GitHub)
    let info_cached = repo.get_info().await.unwrap();
    assert_eq!(info_cached.full_name, info.full_name);

    let langs = repo.get_languages().await.unwrap();
    assert!(!langs.languages.is_empty());

    let commits = repo
        .list_commits(&ListCommitsOpts {
            limit: Some(3),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!commits.is_empty());

    let readme = repo.get_file("README.md", None).await.unwrap();
    assert!(readme.text().unwrap().contains("GitHarbor"));

    let status = repo.get_commit_status(&info.default_branch).await.unwrap();
    assert!(!status.sha.is_empty());

    // Issue search works on public GitHub repos (verify against githarbor-rs which has issue #1)
    let rs_repo = open(
        "https://github.com/phil65/githarbor-rs",
        ClientOptions::default(),
    )
    .unwrap();
    let found_issues = rs_repo
        .search_issues(
            "Gitly",
            &SearchIssuesOpts {
                limit: Some(5),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!found_issues.is_empty());

    // GitHub's /search/code requires authentication; validate shape when authenticated,
    // or accept Error::Auth when running anonymously.
    match rs_repo
        .search_code(
            "resolve_token",
            &SearchCodeOpts {
                extension: Some("rs".into()),
                limit: Some(5),
                ..Default::default()
            },
        )
        .await
    {
        Ok(hits) => {
            assert!(!hits.is_empty());
            assert!(hits.iter().any(|h| h.path.ends_with(".rs")));
        }
        Err(Error::Auth(_)) => {
            eprintln!("note: skipping GitHub /search/code assertion (unauthenticated)");
        }
        Err(other) => panic!("unexpected GitHub search_code error: {other}"),
    }
}

#[tokio::test]
#[ignore = "hits live GitLab API"]
async fn live_gitlab_public_repo() {
    // Disable local CLI credential discovery so an expired local `glab` token does not
    // cause public GitLab endpoints to return 401.
    let repo = open(
        "https://gitlab.com/gitlab-org/gitlab-test",
        ClientOptions::default().with_cli_credentials(false),
    )
    .unwrap();

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.name, "gitlab-test");

    let branches = repo.list_branches().await.unwrap();
    assert!(!branches.is_empty());

    let commits = repo
        .list_commits(&ListCommitsOpts {
            limit: Some(3),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!commits.is_empty());

    // Search issues on a public GitLab repo (returns Ok Vec even if empty)
    let issues = repo
        .search_issues(
            "test",
            &SearchIssuesOpts {
                limit: Some(3),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let _ = issues;

    // GitLab blob search may require authentication on gitlab.com
    match repo
        .search_code(
            "README",
            &SearchCodeOpts {
                limit: Some(3),
                ..Default::default()
            },
        )
        .await
    {
        Ok(hits) => {
            let _ = hits;
        }
        Err(Error::Auth(_)) => {
            eprintln!("note: skipping GitLab blob search assertion (unauthenticated)");
        }
        Err(other) => panic!("unexpected GitLab search_code error: {other}"),
    }
}

#[tokio::test]
#[ignore = "hits live Codeberg (Forgejo) API"]
async fn live_codeberg_forgejo_public_repo() {
    let repo = open(
        "https://codeberg.org/forgejo/forgejo",
        ClientOptions::default(),
    )
    .unwrap();

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.owner, "forgejo");
    assert_eq!(info.name, "forgejo");

    let langs = repo.get_languages().await.unwrap();
    assert!(!langs.languages.is_empty());

    let issues = repo
        .list_issues(&ListIssuesOpts {
            limit: Some(3),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!issues.is_empty());

    let releases = repo
        .list_releases(&ListReleasesOpts {
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!releases.is_empty());

    let searched = repo
        .search_issues(
            "forgejo",
            &SearchIssuesOpts {
                limit: Some(3),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!searched.is_empty());

    assert!(!repo.capabilities().code_search);
    assert!(matches!(
        repo.search_code("forgejo", &SearchCodeOpts::default())
            .await,
        Err(Error::NotSupported {
            feature: "code_search",
            forge: ForgeKind::Gitea
        })
    ));
}

#[tokio::test]
#[ignore = "hits live self-hosted Forgejo (Blender) via known host / auto-detect"]
async fn live_blender_forgejo_auto() {
    let repo = open_auto(
        "https://projects.blender.org/blender/blender",
        ClientOptions::default(),
    )
    .await
    .unwrap();
    let info = repo.get_info().await.unwrap();
    assert_eq!(info.name, "blender");
}

/// Anonymous read-only smoke test against a public GitCafe repository. The explicit `base_url`
/// marks the host as non-default, so `GITCAFE_TOKEN` / `CAFE_TOKEN` are never sent.
#[cfg(feature = "gitcafe")]
#[tokio::test]
#[ignore = "hits live GitCafe API (anonymous)"]
async fn live_gitcafe_public_repo() {
    use githarbor::{
        ListPullRequestsOpts, ListWorkflowRunsOpts, PullRequestStateFilter, open_owner,
    };

    let opts = ClientOptions::default()
        .with_forge(ForgeKind::GitCafe)
        .with_base_url("https://git.cafe/api")
        .with_cli_credentials(false);
    let repo = open("https://git.cafe/michael/spark-rs", opts.clone()).unwrap();
    assert_eq!(repo.forge(), ForgeKind::GitCafe);

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.full_name, "michael/spark-rs");
    assert!(!info.default_branch.is_empty());
    assert_eq!(repo.get_owner_user().await.unwrap().username, "michael");

    let branches = repo.list_branches().await.unwrap();
    assert!(branches.iter().any(|b| b.default));
    let default = repo.get_branch(&info.default_branch).await.unwrap();
    assert_eq!(default.sha.len(), 40);
    repo.list_tags().await.unwrap();

    let commits = repo
        .list_commits(&ListCommitsOpts {
            limit: Some(3),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(commits.len(), 3);
    let commit = repo.get_commit(&commits[0].sha).await.unwrap();
    assert_eq!(commit.sha, commits[0].sha);

    let tree = repo
        .list_tree("", Some(&info.default_branch), false)
        .await
        .unwrap();
    let file = tree
        .iter()
        .find(|e| e.kind == githarbor::FileKind::File)
        .unwrap();
    let content = repo.get_file(&file.path, None).await.unwrap();
    assert!(content.sha.is_some());

    let hits = repo
        .search_code(
            "fn main",
            &SearchCodeOpts {
                limit: Some(2),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!hits.is_empty());

    let issues = repo
        .list_issues(&ListIssuesOpts {
            state: githarbor::IssueStateFilter::All,
            limit: Some(3),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!issues.is_empty());
    let issue = repo.get_issue(issues[0].number).await.unwrap();
    repo.list_issue_comments(issue.number).await.unwrap();
    repo.list_issue_reactions(issue.number).await.unwrap();
    repo.search_issues("tray", &SearchIssuesOpts::default())
        .await
        .unwrap();

    let prs = repo
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::All,
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!prs.is_empty());
    let pr = repo.get_pull_request(prs[0].number).await.unwrap();
    // GitCafe answers `/pulls/{n}/changes` of merged pull requests with 404 `source-not-found`
    // (observed 2026-12-09); only open pull requests are required to list their files.
    match repo.list_pr_files(pr.number).await {
        Ok(files) => {
            assert!(!files.is_empty());
            let diff = repo.get_pr_diff(pr.number).await.unwrap();
            assert!(diff.starts_with("diff --git "));
        }
        Err(Error::NotFound(_)) if pr.state == githarbor::PullRequestState::Merged => {}
        Err(e) => panic!("list_pr_files failed: {e}"),
    }
    repo.list_pr_comments(pr.number).await.unwrap();
    repo.list_pr_review_threads(pr.number).await.unwrap();
    repo.list_pr_reactions(pr.number).await.unwrap();

    let status = repo.get_commit_status(&info.default_branch).await.unwrap();
    assert_eq!(status.sha, default.sha);

    let runs = repo
        .list_workflow_runs(&ListWorkflowRunsOpts {
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    if let Some(run) = runs.first() {
        repo.get_workflow_run(&run.id).await.unwrap();
        let jobs = repo.list_workflow_jobs(&run.id).await.unwrap();
        // Skipped jobs have no log (404); only jobs that ran must return one.
        if let Some(job) = jobs
            .iter()
            .find(|j| j.conclusion.as_deref() != Some("skipped"))
        {
            repo.get_job_logs(&job.id).await.unwrap();
        }
    }

    repo.list_labels().await.unwrap();
    repo.list_milestones(githarbor::IssueStateFilter::All)
        .await
        .unwrap();
    repo.list_releases(&ListReleasesOpts::default())
        .await
        .unwrap();

    let owner = open_owner("https://git.cafe/michael", opts).unwrap();
    assert_eq!(owner.get_user().await.unwrap().username, "michael");
    let repos = owner
        .list_repositories(&githarbor::ListOwnerReposOpts { limit: Some(5) })
        .await
        .unwrap();
    assert!(repos.iter().any(|r| r.name == "spark-rs"));
}

/// Cursor Origin has no anonymous access, so only its public error answers can be checked. The
/// explicit `base_url` marks the host as non-default, so `CURSOR_AUTH_TOKEN` is never sent.
#[cfg(feature = "cursor_origin")]
#[tokio::test]
#[ignore = "hits live Cursor Origin API (anonymous, error responses only)"]
async fn live_cursor_origin_anonymous_errors() {
    let opts = ClientOptions::default()
        .with_base_url("https://api.cursor.com/v1/origin")
        .with_cli_credentials(false);
    let repo = open("https://cursor.com/codebase/acme/rocket", opts).unwrap();
    assert_eq!(repo.forge(), ForgeKind::CursorOrigin);

    // Published without login: the API root and the HTTP layer are the right ones.
    let keys = repo.request_json("GET", "/keys", None).await.unwrap();
    assert!(keys["keys"].is_array());

    // Existing routes ask for a token, unknown ones are a 404.
    assert!(matches!(repo.get_info().await, Err(Error::Auth(_))));
    assert!(matches!(
        repo.get_branch("feature/login").await,
        Err(Error::Auth(_))
    ));
    assert!(matches!(
        repo.get_commit_status("feature/login").await,
        Err(Error::Auth(_))
    ));
    assert!(matches!(repo.list_tags().await, Err(Error::Auth(_))));
    assert!(matches!(
        repo.get_file("README.md", None).await,
        Err(Error::Auth(_))
    ));
    assert!(matches!(
        repo.compare_branches("main", "dev").await,
        Err(Error::Auth(_))
    ));
    assert!(matches!(
        repo.get_pull_request(1).await,
        Err(Error::Auth(_))
    ));
    assert!(matches!(repo.list_pr_files(1).await, Err(Error::Auth(_))));
    assert!(matches!(
        repo.list_pr_comments(1).await,
        Err(Error::Auth(_))
    ));
    assert!(matches!(repo.list_labels().await, Err(Error::Auth(_))));
    assert!(matches!(repo.get_rate_limit().await, Err(Error::Auth(_))));
    assert!(matches!(
        repo.request_json("GET", "/repos/acme/rocket/issues", None)
            .await,
        Err(Error::NotFound(_))
    ));
}

/// Anonymous read-only smoke test against public Azure DevOps projects. The explicit `base_url`
/// marks the host as non-default, so `AZURE_DEVOPS_EXT_PAT` is never sent.
#[cfg(feature = "azure_devops")]
#[tokio::test]
#[ignore = "hits live Azure DevOps API (anonymous)"]
async fn live_azure_devops_public_project() {
    use githarbor::{
        CommitStatusState, FileKind, ListPullRequestsOpts, ListWorkflowRunsOpts, PullRequestState,
        PullRequestStateFilter, open_owner,
    };

    let opts = ClientOptions::default()
        .with_base_url("https://dev.azure.com")
        .with_cli_credentials(false);
    let repo = open(
        "https://dev.azure.com/powershell/PowerShell/_git/PowerShell",
        opts.clone(),
    )
    .unwrap();
    assert_eq!(repo.forge(), ForgeKind::AzureDevOps);
    assert_eq!(repo.owner(), "powershell/PowerShell");

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.full_name, "powershell/PowerShell/PowerShell");
    assert_eq!(info.default_branch, "master");
    assert!(!info.private);
    let owner = repo.get_owner_user().await.unwrap();
    assert_eq!(owner.username, "powershell/PowerShell");
    let languages = repo.get_languages().await.unwrap();
    assert!(languages.languages["C#"] > 1_000_000.0, "{languages:?}");

    let branches = repo.list_branches().await.unwrap();
    assert!(branches.iter().any(|b| b.default && b.name == "master"));
    let branch = repo.get_branch("master").await.unwrap();
    assert_eq!(branch.sha.len(), 40);
    assert!(branch.last_commit_message.is_some());
    assert!(repo.get_branch("maste").await.is_err());
    repo.list_tags().await.unwrap();

    // The list cuts this message after its first line.
    let commits = repo
        .list_commits(&ListCommitsOpts {
            branch: Some("251bf0da6f198a4caf71678a5264ea2427d17cf9".into()),
            limit: Some(3),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(commits.len(), 3);
    assert_eq!(commits[0].sha, "251bf0da6f198a4caf71678a5264ea2427d17cf9");
    assert!(commits[0].message.contains('\n'), "{:?}", commits[0]);
    let commit = repo
        .get_commit("4683e7562c7b807034f45b46297b9299b730bb20")
        .await
        .unwrap();
    assert_eq!(commit.parents.len(), 1);
    assert_eq!(commit.files_changed.len(), 4, "{:?}", commit.files_changed);

    let tree = repo.list_tree("", None, false).await.unwrap();
    assert!(
        tree.iter()
            .any(|e| e.path == "src" && e.kind == FileKind::Dir)
    );
    let nested = repo
        .list_tree("test/tools", Some("master"), true)
        .await
        .unwrap();
    assert!(nested.iter().any(|e| e.path.ends_with(".csproj")));
    let file = repo.get_file("README.md", Some("master")).await.unwrap();
    assert!(file.text().unwrap().contains("PowerShell"));
    assert!(matches!(
        repo.get_file("nope.txt", None).await,
        Err(Error::NotFound(_))
    ));

    // A range with folders, renames and deletions, spread over several pages of changes.
    let compare = repo
        .compare_branches(
            "251bf0da6f198a4caf71678a5264ea2427d17cf9",
            "85fcb720da968b028da8a065072a4ff4858129ad",
        )
        .await
        .unwrap();
    assert_eq!(compare.ahead_by, Some(1));
    assert_eq!(compare.commits.len(), 1);
    assert!(compare.total_additions > 0);

    let pulls = repo
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::Closed,
            limit: Some(3),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(pulls.len(), 3);
    let pull = repo.get_pull_request(54).await.unwrap();
    assert_eq!(pull.state, PullRequestState::Merged);
    assert_eq!(pull.from_fork, Some(false));
    assert!(pull.body.len() > 400);
    assert_eq!(pull.labels[0].name, "gardener");
    assert_eq!(
        pull.head_sha.as_deref(),
        Some("4683e7562c7b807034f45b46297b9299b730bb20")
    );
    let files = repo.list_pr_files(54).await.unwrap();
    assert_eq!(files.len(), 4);
    let diff = repo.get_pr_diff(54).await.unwrap();
    assert_eq!(diff.matches("diff --git ").count(), 4);
    assert_eq!(diff.matches("\n+++ b/").count(), 4);
    // Only system events, no comments by people.
    assert!(repo.list_pr_comments(54).await.unwrap().is_empty());
    repo.list_pr_review_threads(54).await.unwrap();

    // Single work items are readable anonymously, queries are not.
    let boards = open(
        "https://dev.azure.com/mssonic/build/_git/build",
        opts.clone(),
    )
    .unwrap();
    let issue = boards.get_issue(1).await.unwrap();
    assert_eq!(issue.milestone.as_deref(), Some("Sprint 1"));
    assert!(!issue.body.is_empty() && issue.author.is_some());
    let comments = boards.list_issue_comments(51).await.unwrap();
    assert!(comments.len() >= 150, "{}", comments.len());
    assert!(matches!(
        boards.get_issue(999_999_999).await,
        Err(Error::NotFound(_))
    ));
    let milestones = boards
        .list_milestones(githarbor::IssueStateFilter::All)
        .await
        .unwrap();
    assert!(milestones.iter().any(|m| m.title == "Sprint 1"));
    assert!(matches!(
        boards.list_issues(&ListIssuesOpts::default()).await,
        Err(Error::Auth(_))
    ));
    assert!(matches!(
        repo.search_code("Pester", &SearchCodeOpts::default()).await,
        Err(Error::Auth(_))
    ));
    let private = open(
        "https://dev.azure.com/powershell/nope/_git/nope",
        opts.clone(),
    )
    .unwrap();
    assert!(matches!(private.get_info().await, Err(Error::Auth(_))));

    // Pipelines of a repository in the same project.
    let sync = open(
        "https://dev.azure.com/powershell/PowerShell/_git/PSGallery-Cache-Repo",
        opts.clone(),
    )
    .unwrap();
    let workflows = sync.list_workflows().await.unwrap();
    assert!(workflows.iter().any(|w| w.path.ends_with(".yml")));
    let runs = sync
        .list_workflow_runs(&ListWorkflowRunsOpts {
            branch: Some("azure-pipelines".into()),
            status: Some("completed".into()),
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].branch.as_deref(), Some("azure-pipelines"));
    let jobs = sync.list_workflow_jobs(&runs[0].id).await.unwrap();
    assert!(!jobs.is_empty() && !jobs[0].steps.is_empty());
    assert!(!sync.get_job_logs(&jobs[0].id).await.unwrap().is_empty());
    sync.list_workflow_artifacts(&runs[0].id).await.unwrap();
    // Thousands of statuses, two contexts; the pull request's own checks are not readable
    // anonymously, which must not look green.
    let status = sync.get_commit_status("azure-pipelines").await.unwrap();
    assert!(
        status
            .checks
            .iter()
            .any(|c| c.context.contains("PSGallery-Sync"))
    );
    assert_ne!(status.state, CommitStatusState::Success);

    let owner = open_owner("https://dev.azure.com/powershell/PowerShell", opts).unwrap();
    assert_eq!(
        owner.get_user().await.unwrap().username,
        "powershell/PowerShell"
    );
    let repos = owner.list_repositories(&Default::default()).await.unwrap();
    assert!(repos.iter().any(|r| r.name == "PSGallery-Cache-Repo"));
}

/// Anonymous read-only smoke test against public TanStack Source repositories. The explicit
/// `base_url` marks the host as non-default, so `SRC_TOKEN` is never sent.
#[cfg(feature = "tanstack_source")]
#[tokio::test]
#[ignore = "hits live TanStack Source API (anonymous)"]
async fn live_tanstack_source_public_repos() {
    use githarbor::{
        GetLatestReleaseOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListWorkflowRunsOpts,
        PullRequestStateFilter, open_owner,
    };

    let opts = ClientOptions::default()
        .with_base_url("https://source.tanstack.com/api/v1")
        .with_cli_credentials(false);
    let repo = open("https://source.tanstack.com/@TanStack/ai", opts.clone()).unwrap();
    assert_eq!(repo.forge(), ForgeKind::TanStackSource);

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.full_name, "TanStack/ai");
    assert!(!info.private && !info.default_branch.is_empty());
    assert_eq!(repo.get_owner_user().await.unwrap().username, "TanStack");

    let branches = repo.list_branches().await.unwrap();
    let default = branches.iter().find(|b| b.default).unwrap();
    assert_eq!(default.sha.len(), 40);
    let tip = repo.get_branch(&default.name).await.unwrap();
    assert!(tip.last_commit_date.is_some());
    let tags = repo.list_tags().await.unwrap();
    let tag = repo.get_tag(&tags[0].name).await.unwrap();
    // The list peels annotated tags to their commit, as the API does.
    assert_eq!(tag.sha, tags[0].sha);

    // More than the 100 commits that one answer holds.
    let commits = repo
        .list_commits(&ListCommitsOpts {
            limit: Some(150),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(commits.len(), 150);
    let commit = repo.get_commit(&commits[0].sha).await.unwrap();
    assert!(commit.stats.is_some());

    let tree = repo.list_tree("", None, false).await.unwrap();
    assert!(tree.iter().any(|e| e.kind == githarbor::FileKind::Dir));
    let readme = repo.get_file("README.md", None).await.unwrap();
    assert!(!readme.text().unwrap().is_empty());

    let issues = repo
        .list_issues(&ListIssuesOpts {
            state: githarbor::IssueStateFilter::All,
            limit: Some(120),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(issues.len(), 120);
    let issue = repo.get_issue(issues[0].number).await.unwrap();
    assert_eq!(issue.title, issues[0].title);
    repo.list_issue_comments(issue.number).await.unwrap();
    repo.list_issue_reactions(issue.number).await.unwrap();
    repo.search_issues("agent", &SearchIssuesOpts::default())
        .await
        .unwrap();
    repo.list_labels().await.unwrap();

    let prs = repo
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::All,
            limit: Some(5),
            ..Default::default()
        })
        .await
        .unwrap();
    let pr = repo.get_pull_request(prs[0].number).await.unwrap();
    assert_eq!(pr.head_sha, prs[0].head_sha);
    assert!(pr.updated_at.is_some());
    assert!(!repo.list_pr_files(pr.number).await.unwrap().is_empty());
    repo.list_pr_comments(pr.number).await.unwrap();
    repo.list_pr_review_threads(pr.number).await.unwrap();
    let head = pr.head_sha.unwrap();
    let status = repo.get_commit_status(&head).await.unwrap();
    assert_eq!(status.sha, head);

    assert!(!repo.list_workflows().await.unwrap().is_empty());
    let runs = repo
        .list_workflow_runs(&ListWorkflowRunsOpts {
            status: Some("failure".into()),
            limit: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    let run = repo.get_workflow_run(&runs[0].id).await.unwrap();
    assert_eq!(run.conclusion.as_deref(), Some("failure"));
    let jobs = repo.list_workflow_jobs(&run.id).await.unwrap();
    if let Some(job) = jobs.iter().find(|j| !j.steps.is_empty()) {
        assert!(!repo.get_job_logs(&job.id).await.unwrap().is_empty());
    }
    repo.list_workflow_artifacts(&run.id).await.unwrap();

    let showcase = open(
        "https://source.tanstack.com/TanStack/showcase",
        opts.clone(),
    )
    .unwrap();
    let release = showcase
        .get_latest_release(&GetLatestReleaseOpts::default())
        .await
        .unwrap();
    assert!(!release.assets.is_empty());
    let releases = showcase
        .list_releases(&ListReleasesOpts::default())
        .await
        .unwrap();
    assert!(releases.iter().any(|r| r.assets == release.assets));

    let owner = open_owner("https://source.tanstack.com/@TanStack", opts).unwrap();
    let repos = owner
        .list_repositories(&ListOwnerReposOpts::default())
        .await
        .unwrap();
    assert!(repos.iter().any(|r| r.name == "ai"));
}

/// Anonymous read-only smoke test against public Bitbucket Cloud repositories. The explicit
/// `base_url` marks the host as non-default, so `BITBUCKET_*` variables are never sent.
/// Takes about 35 requests of the 60 per hour that Bitbucket allows per anonymous address.
#[cfg(feature = "bitbucket")]
#[tokio::test]
#[ignore = "hits live Bitbucket API (anonymous, 60 requests / hour)"]
async fn live_bitbucket_public_repo() {
    use githarbor::{
        FileKind, IssueStateFilter, ListOwnerReposOpts, ListPullRequestsOpts, ListWorkflowRunsOpts,
        PullRequestState, PullRequestStateFilter, open_owner,
    };

    let opts = ClientOptions::default()
        .with_base_url("https://api.bitbucket.org/2.0")
        .with_cli_credentials(false);
    let repo = open("https://bitbucket.org/snakeyaml/snakeyaml", opts.clone()).unwrap();
    assert_eq!(repo.forge(), ForgeKind::Bitbucket);

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.full_name, "snakeyaml/snakeyaml");
    assert_eq!(info.default_branch, "master");
    assert_eq!(
        info.clone_url.as_deref(),
        Some("https://bitbucket.org/snakeyaml/snakeyaml.git")
    );
    assert_eq!(repo.get_owner_user().await.unwrap().username, "snakeyaml");

    let branch = repo.get_branch("master").await.unwrap();
    assert!(branch.default);
    assert_eq!(branch.sha.len(), 40);
    assert!(repo.list_tags().await.unwrap().len() > 40);

    let commits = repo
        .list_commits(&ListCommitsOpts {
            limit: Some(3),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(commits.len(), 3);
    assert_eq!(commits[0].sha, branch.sha, "default branch only");
    let commit = repo.get_commit(&commits[0].sha).await.unwrap();
    assert!(commit.stats.unwrap().total > 0);
    let history = repo
        .list_commits(&ListCommitsOpts {
            path: Some("pom.xml".into()),
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(history.len(), 2);

    let tree = repo
        .list_tree("src/main/java/org/yaml/snakeyaml/tokens", None, true)
        .await
        .unwrap();
    assert!(tree.iter().any(|e| e.kind == FileKind::File));
    let pom = repo.get_file("pom.xml", None).await.unwrap();
    assert!(pom.text().unwrap().contains("<artifactId>snakeyaml"));
    assert!(matches!(
        repo.get_file("src/main", None).await,
        Err(Error::Validation(_))
    ));

    let cmp = repo
        .compare_branches("snakeyaml-2.3", "snakeyaml-2.4")
        .await
        .unwrap();
    assert!(!cmp.commits.is_empty() && !cmp.files.is_empty());
    assert!(cmp.files.iter().any(|f| f.patch.is_some()));

    // Declined pull request from a fork: the hash of the fork resolves in the target repository.
    let pr = repo.get_pull_request(78).await.unwrap();
    assert_eq!(pr.state, PullRequestState::Closed);
    assert_eq!(pr.from_fork, Some(true));
    assert_eq!(pr.head_repo.as_deref(), Some("iku000888/snakeyaml"));
    assert_eq!(
        pr.head_sha.as_deref(),
        Some("aa1433944beea72af29fff1580fbf2b010a2308c")
    );
    assert!(pr.closed_at.is_some());
    let files = repo.list_pr_files(78).await.unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0].patch.as_deref().unwrap().starts_with("@@ "));
    assert_eq!(repo.list_pr_comments(78).await.unwrap().len(), 27);

    let merged = repo
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::Closed,
            head_branch: Some("issue-1110".into()),
            limit: Some(5),
        })
        .await
        .unwrap();
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].state, PullRequestState::Merged);
    assert!(merged[0].merged_at.is_some());
    // Full, not the 12 characters of a plain listing.
    assert_eq!(
        merged[0].head_sha.as_deref(),
        Some("1974f6b3d8336cb91123467673485e553eca1fc9")
    );

    let runs = repo
        .list_workflow_runs(&ListWorkflowRunsOpts {
            branch: Some("master".into()),
            status: Some("failure".into()),
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!runs.is_empty());
    assert!(
        runs.iter()
            .all(|r| r.conclusion.as_deref() == Some("failure"))
    );
    let jobs = repo.list_workflow_jobs(&runs[0].id).await.unwrap();
    assert!(!jobs.is_empty());
    // Logs cannot be read anonymously (404 "not a valid uuid", observed 2026-12-13).
    assert!(matches!(
        repo.get_job_logs(&jobs[0].id).await,
        Err(Error::NotFound(_))
    ));

    assert!(matches!(
        repo.list_issues(&ListIssuesOpts::default()).await,
        Err(Error::NotSupported { .. })
    ));
    assert!(matches!(
        repo.list_milestones(IssueStateFilter::All).await,
        Err(Error::NotSupported { .. })
    ));

    let owner = open_owner("https://bitbucket.org/snakeyaml", opts.clone()).unwrap();
    let repos = owner
        .list_repositories(&ListOwnerReposOpts::default())
        .await
        .unwrap();
    assert!(repos.iter().any(|r| r.name == "snakeyaml-engine"));

    // Ref names with a slash are not routed as path segments and have to be resolved first.
    let aui = open("https://bitbucket.org/atlassian/aui", opts).unwrap();
    let slashed = "docs-deploy-test/test-branch";
    let status = aui.get_commit_status(slashed).await.unwrap();
    assert_eq!(status.sha.len(), 40);
    let file = aui.get_file("package.json", Some(slashed)).await.unwrap();
    assert!(!file.bytes.is_empty());
}

/// From a cursor in the past, so that there are events whatever happens right now.
#[tokio::test]
#[ignore = "hits live GitHub, GitLab and Codeberg APIs"]
async fn live_events() {
    let since = chrono::Utc::now() - chrono::Duration::days(2);
    for (url, runs) in [
        ("https://github.com/cli/cli", true),
        ("https://gitlab.com/gitlab-org/cli", true),
        ("https://codeberg.org/forgejo/forgejo", false),
    ] {
        // Without a token GitHub allows few requests. The others need none for this.
        let opts = ClientOptions {
            cli_credentials: url.contains("github.com"),
            ..Default::default()
        };
        let repo = open(url, opts).unwrap();
        let name = url.to_lowercase();
        let start = repo.poll_events(&PollEventsOpts::default()).await;
        let mut kinds = repo.event_kinds();
        match start {
            Ok(start) => assert!(start.events.is_empty()),
            // Codeberg often times out on the runs of a big repository.
            Err(e) if !runs => {
                eprintln!("{url}: {e}");
                kinds.retain(|kind| *kind != EventKind::WorkflowRunCompleted);
            }
            Err(e) => panic!("{url}: {e}"),
        }
        // The lists that a poll without kinds does not have.
        let start = PollEventsOpts {
            kinds: kinds
                .iter()
                .copied()
                .filter(|kind| *kind != EventKind::WorkflowRunCompleted)
                .collect(),
            ..Default::default()
        };
        let start = repo.poll_events(&start).await.unwrap();
        assert!(start.events.is_empty());
        let mut cursor = format!(
            r#"{{"v":1,"repo":"{name}","pulls":{{"newest":"{0}"}},"runs":{{"newest":"{0}"}},"comments":{{"newest":"{0}"}},"reviews":{{"newest":"{0}"}},"pushes":{{"newest":"{0}"}},"releases":{{"newest":"{1}"}}}}"#,
            since.to_rfc3339(),
            // Seldom, so from further back.
            (since - chrono::Duration::days(30)).to_rfc3339(),
        );
        let mut ids = std::collections::HashSet::new();
        let mut found = std::collections::BTreeMap::new();
        for _ in 0..60 {
            let opts = PollEventsOpts {
                kinds: kinds.clone(),
                cursor: Some(cursor),
                limit: Some(150),
            };
            let page = repo.poll_events(&opts).await.unwrap();
            for event in &page.events {
                assert!(ids.insert(event.id.clone()), "{url}: {} twice", event.id);
                assert!(
                    event.kind == EventKind::ReleasePublished
                        || event.timestamp >= since - chrono::Duration::minutes(1)
                );
                *found.entry(event.kind).or_insert(0) += 1;
            }
            cursor = page.cursor;
            if !page.has_more {
                break;
            }
        }
        eprintln!(
            "{url}: {} events, cursor {} bytes: {found:?}",
            ids.len(),
            cursor.len()
        );
        for kind in kinds {
            // Some of them do not happen every other day.
            if !found.contains_key(&kind) {
                eprintln!("{url}: no {kind}");
            }
        }
        assert!(!ids.is_empty(), "{url}");
        assert!(
            !runs || ids.iter().any(|id| id.starts_with("run:")),
            "{url}"
        );
        assert!(ids.iter().any(|id| id.starts_with("pr:")), "{url}");
    }
}
