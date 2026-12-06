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
