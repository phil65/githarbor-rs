//! Live smoke tests against real public repositories on GitHub, GitLab, and Codeberg (Forgejo).
//!
//! Run manually with:
//! `mbx test -p githarbor --test live_forges -- --ignored --nocapture`

use githarbor::{
    ClientOptions, Error, ForgeKind, ListCommitsOpts, ListIssuesOpts, ListReleasesOpts,
    SearchCodeOpts, SearchIssuesOpts, open, open_auto,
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
