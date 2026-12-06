//! Live smoke tests against real public repositories on GitHub, GitLab, and Codeberg (Forgejo).
//!
//! Run manually with:
//! `mbx test -p githarbor --test live_forges -- --ignored --nocapture`

use githarbor::{
    ClientOptions, ListCommitsOpts, ListIssuesOpts, ListReleasesOpts, open, open_auto,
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
}

#[tokio::test]
#[ignore = "hits live GitLab API"]
async fn live_gitlab_public_repo() {
    let repo = open(
        "https://gitlab.com/gitlab-org/gitlab-test",
        ClientOptions::default(),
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
