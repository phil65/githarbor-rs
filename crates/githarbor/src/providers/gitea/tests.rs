use super::*;
use crate::{DiffSide, open_url};
use chrono::TimeZone;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn gitea_codeberg_info_languages_compare_and_workflows_not_supported() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo"))
        .and(header("Authorization", "token gt_tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": "forgejo",
            "full_name": "forgejo/forgejo",
            "owner": {"login": "forgejo"},
            "default_branch": "forgejo",
            "stars_count": 99,
            "forks_count": 10,
            "open_issues_count": 4,
            "html_url": "https://codeberg.org/forgejo/forgejo"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/languages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"Go": 50000})))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/compare/main...feat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total_commits": 1,
            "commits": [{
                "sha": "deadbeef",
                "commit": {"message": "feat: add thing"}
            }],
            "files": [{
                "filename": "src/main.rs",
                "status": "modified",
                "additions": 3,
                "deletions": 1
            }]
        })))
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("gt_tok");
    let repo = open_url("https://codeberg.org/forgejo/forgejo", opts).unwrap();

    assert!(!repo.capabilities().workflows);
    assert!(matches!(
        repo.list_workflows().await,
        Err(Error::NotSupported {
            feature: "workflows",
            forge: ForgeKind::Gitea
        })
    ));

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.stars, 99);
    assert_eq!(info.edit_base_uri, "_edit/forgejo/");

    let langs = repo.get_languages().await.unwrap();
    assert_eq!(langs.unit, LanguageUnit::Bytes);
    assert_eq!(langs.languages.get("Go"), Some(&50000.0));

    let cmp = repo.compare_branches("main", "feat").await.unwrap();
    assert_eq!(cmp.total_additions, 3);
    assert_eq!(cmp.commits.len(), 1);
}

#[tokio::test]
async fn gitea_upload_release_asset_and_search() {
    use wiremock::matchers::query_param;

    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/releases/tags/v1.0.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 77,
            "tag_name": "v1.0.0",
            "name": "v1.0.0",
            "draft": false,
            "prerelease": false
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/forgejo/forgejo/releases/77/assets"))
        .and(query_param("name", "forgejo.bin"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "forgejo.bin",
            "browser_download_url": "https://codeberg.org/forgejo/forgejo/releases/download/v1.0.0/forgejo.bin",
            "size": 5,
            "download_count": 0
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/issues"))
        .and(query_param("type", "issues"))
        .and(query_param("q", "sync"))
        .and(query_param("state", "all"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "number": 21,
                "title": "Mirror sync fails",
                "body": "details",
                "state": "closed"
            }
        ])))
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("gt_tok");
    let repo = open_url("https://codeberg.org/forgejo/forgejo", opts).unwrap();

    assert!(!repo.capabilities().code_search);
    assert!(matches!(
        repo.search_code("main", &SearchCodeOpts::default()).await,
        Err(Error::NotSupported {
            feature: "code_search",
            forge: ForgeKind::Gitea
        })
    ));

    let asset = repo
        .upload_release_asset(&UploadReleaseAsset {
            tag_name: "v1.0.0".into(),
            name: "forgejo.bin".into(),
            label: None,
            content_type: None,
            bytes: b"hello".to_vec(),
        })
        .await
        .unwrap();
    assert_eq!(asset.name, "forgejo.bin");
    assert_eq!(asset.size, 5);

    let issues = repo
        .search_issues("sync", &SearchIssuesOpts::default())
        .await
        .unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].number, 21);
}

#[tokio::test]
async fn gitea_labels_and_milestones_crud() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/repos/phil65/repo/labels"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 7,
            "name": "triage",
            "color": "0075ca"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/phil65/repo/labels"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "id": 7,
                "name": "triage",
                "color": "0075ca"
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/api/v1/repos/phil65/repo/labels/7"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/api/v1/repos/phil65/repo/milestones"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 4,
            "title": "0.3",
            "state": "open"
        })))
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://codeberg.org/phil65/repo",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v1", server.uri()))
            .with_token("gtok"),
    )
    .unwrap();

    let lbl = repo
        .create_label(&CreateLabel {
            name: "triage".into(),
            color: "0075ca".into(),
            description: None,
        })
        .await
        .unwrap();
    assert_eq!(lbl.name, "triage");
    repo.delete_label("triage").await.unwrap();

    let ms = repo
        .create_milestone(&CreateMilestone {
            title: "0.3".into(),
            description: None,
            due_on: None,
        })
        .await
        .unwrap();
    assert_eq!(ms.number, 4);
}

#[tokio::test]
async fn gitea_issue_and_pr_reactions() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/phil65/repo/issues/3/reactions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "user": { "login": "phil65" },
                "content": "+1",
                "created_at": "2026-01-01T00:00:00Z"
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/api/v1/repos/phil65/repo/issues/3/reactions"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "user": { "login": "phil65" },
            "content": "heart",
            "created_at": "2026-01-02T00:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/api/v1/repos/phil65/repo/issues/3/reactions"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://codeberg.org/phil65/repo",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v1", server.uri()))
            .with_token("gtok"),
    )
    .unwrap();

    let list = repo.list_issue_reactions(3).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].content, "+1");
    assert!(list[0].id.is_none());

    let added = repo.add_pr_reaction(3, "heart").await.unwrap();
    assert_eq!(added.content, "heart");

    repo.remove_pr_reaction(3, "heart").await.unwrap();
}

#[tokio::test]
async fn gitea_write_paths_diff_pr_and_owner_crud() {
    use crate::{CreatePullRequestFromDiff, open_owner};
    use wiremock::matchers::body_partial_json;

    let server = MockServer::start().await;

    // Issue create, update, comments
    Mock::given(method("POST"))
        .and(path("/repos/forgejo/forgejo/issues"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "number": 30,
            "title": "GT issue",
            "body": "Body",
            "state": "open"
        })))
        .mount(&server)
        .await;

    Mock::given(method("PATCH"))
        .and(path("/repos/forgejo/forgejo/issues/30"))
        .and(body_partial_json(serde_json::json!({"state": "closed"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 30,
            "title": "GT issue",
            "body": "Done",
            "state": "closed"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/forgejo/forgejo/issues/30/comments"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 301,
            "body": "Ack",
            "user": {"login": "dev"},
            "created_at": "2026-12-06T12:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/issues/30/comments"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "id": 301,
                "body": "Ack",
                "user": {"login": "dev"},
                "created_at": "2026-12-06T12:00:00Z"
            }])),
        )
        .mount(&server)
        .await;

    // Diff-to-PR hooks (branch + file get/upsert/delete + PR create)
    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/branches/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": "main",
            "commit": {"id": "base777", "message": "init"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/forgejo/forgejo/branches"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "feat/gt",
            "commit": {"id": "base777", "message": "init"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/contents/a.txt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "path": "a.txt",
            "sha": "gtsha1",
            "size": 10,
            "content": "b2xkMQpvbGQyCg=="
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/contents/gone.txt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "path": "gone.txt",
            "sha": "gtsha2",
            "size": 4,
            "content": "YnllCg=="
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/repos/forgejo/forgejo/contents/a.txt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/forgejo/forgejo/contents/new.txt"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/repos/forgejo/forgejo/contents/gone.txt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/forgejo/forgejo/pulls"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "number": 40,
            "title": "GT PR",
            "body": "Diff PR",
            "state": "open",
            "head": {"ref": "feat/gt"},
            "base": {"ref": "main"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/pulls/40"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 40,
            "title": "GT Diff PR",
            "state": "open",
            "head": {"ref": "feat/gt"},
            "base": {"ref": "main"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("PATCH"))
        .and(path("/repos/forgejo/forgejo/pulls/40"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 40,
            "title": "GT PR updated",
            "body": "Diff PR",
            "state": "open",
            "head": {"ref": "feat/gt"},
            "base": {"ref": "main"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/pulls/40/files"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "filename": "a.txt",
                "status": "modified",
                "additions": 1,
                "deletions": 1
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/forgejo/forgejo/pulls/40.diff"))
        .respond_with(ResponseTemplate::new(200).set_body_string("--- a/a.txt\n+++ b/a.txt\n"))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/forgejo/forgejo/pulls/40/reviews"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 401,
            "body": "Approved!",
            "user": {"login": "reviewer"},
            "submitted_at": "2026-12-06T12:05:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/forgejo/forgejo/pulls/40/merge"))
        .and(body_partial_json(
            serde_json::json!({"Do": "rebase", "delete_branch_after_merge": true}),
        ))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/forgejo/forgejo/releases"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "tag_name": "v2.0.0",
            "name": "v2.0.0",
            "body": "Notes",
            "draft": false,
            "prerelease": false
        })))
        .mount(&server)
        .await;

    // Owner CRUD (org fallback on list_repositories)
    Mock::given(method("GET"))
        .and(path("/users/forgejo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "login": "forgejo",
            "full_name": "Forgejo"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/users/forgejo/repos"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/orgs/forgejo/repos"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "name": "forgejo",
                "full_name": "forgejo/forgejo",
                "owner": {"login": "forgejo"},
                "default_branch": "main",
                "html_url": "https://codeberg.org/forgejo/forgejo"
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "login": "forgejo"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/user/repos"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "newrepo",
            "full_name": "forgejo/newrepo",
            "owner": {"login": "forgejo"},
            "default_branch": "main",
            "private": true,
            "html_url": "https://codeberg.org/forgejo/newrepo"
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/repos/forgejo/newrepo"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("gt_tok");
    let repo = open_url("https://codeberg.org/forgejo/forgejo", opts.clone()).unwrap();

    assert_eq!(
        repo.create_issue(&CreateIssue::new("GT issue", "Body"))
            .await
            .unwrap()
            .number,
        30
    );
    assert_eq!(
        repo.update_issue(
            30,
            &UpdateIssue {
                state: Some(IssueState::Closed),
                ..Default::default()
            }
        )
        .await
        .unwrap()
        .state,
        IssueState::Closed
    );
    assert_eq!(repo.add_issue_comment(30, "Ack").await.unwrap().body, "Ack");
    assert_eq!(repo.list_issue_comments(30).await.unwrap().len(), 1);

    let pr = repo
        .create_pull_request_from_diff(&CreatePullRequestFromDiff {
            title: "GT PR".into(),
            body: "Diff PR".into(),
            base_branch: "main".into(),
            head_branch: Some("feat/gt".into()),
            draft: false,
            diff: concat!(
                "--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n old1\n-old2\n+new2\n",
                "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+hello\n",
                "--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n"
            )
            .into(),
        })
        .await
        .unwrap();
    assert_eq!(pr.number, 40);

    assert_eq!(
        repo.update_pull_request(
            40,
            &UpdatePullRequest {
                title: Some("GT PR updated".into()),
                ..Default::default()
            }
        )
        .await
        .unwrap()
        .title,
        "GT PR updated"
    );
    assert_eq!(repo.list_pr_files(40).await.unwrap().len(), 1);
    assert!(repo.get_pr_diff(40).await.unwrap().contains("a.txt"));
    assert_eq!(
        repo.submit_pr_review(40, &SubmitReview::new(ReviewEvent::Approve, "Approved!"))
            .await
            .unwrap()
            .body,
        "Approved!"
    );
    repo.merge_pull_request(
        40,
        &MergePullRequest {
            method: MergeMethod::Rebase,
            delete_branch: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        repo.create_release(&CreateRelease {
            tag_name: "v2.0.0".into(),
            name: None,
            body: "Notes".into(),
            target_commitish: None,
            draft: false,
            prerelease: false,
        })
        .await
        .unwrap()
        .tag_name,
        "v2.0.0"
    );

    let owner = open_owner("https://codeberg.org/forgejo", opts).unwrap();
    assert_eq!(owner.get_user().await.unwrap().username, "forgejo");
    assert_eq!(
        owner
            .list_repositories(&ListOwnerReposOpts::default())
            .await
            .unwrap()
            .len(),
        1
    );
    let created_repo = owner
        .create_repository(&CreateRepoRequest {
            name: "newrepo".into(),
            description: "New".into(),
            private: true,
        })
        .await
        .unwrap();
    assert!(created_repo.private);
    owner.delete_repository("newrepo").await.unwrap();
}

#[tokio::test]
async fn gitea_comment_lifecycle_and_review_threads() {
    let server = MockServer::start().await;

    Mock::given(method("PATCH"))
        .and(path("/api/v1/repos/phil65/repo/issues/comments/55"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 55,
            "body": "updated",
            "user": { "login": "phil65" },
            "created_at": "2026-01-01T00:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/api/v1/repos/phil65/repo/issues/comments/55"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(
            "/api/v1/repos/phil65/repo/issues/comments/55/reactions",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "user": { "login": "phil65" },
            "content": "rocket"
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path(
            "/api/v1/repos/phil65/repo/issues/comments/55/reactions",
        ))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/phil65/repo/pulls/2/reviews"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"id": 10}
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(
            "/api/v1/repos/phil65/repo/pulls/2/reviews/10/comments",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 99,
                "body": "nice catch",
                "path": "src/lib.rs",
                "position": 12,
                "user": { "login": "phil65" },
                "created_at": "2026-01-01T00:00:00Z"
            }
        ])))
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://codeberg.org/phil65/repo",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v1", server.uri()))
            .with_token("gtok"),
    )
    .unwrap();

    let edited = repo.update_issue_comment(2, "55", "updated").await.unwrap();
    assert_eq!(edited.body, "updated");
    repo.delete_issue_comment(2, "55").await.unwrap();

    let rx = repo
        .add_comment_reaction(2, "55", "rocket", false)
        .await
        .unwrap();
    assert_eq!(rx.content, "rocket");
    repo.remove_comment_reaction(2, "55", "rocket", false)
        .await
        .unwrap();

    let threads = repo.list_pr_review_threads(2).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].path.as_deref(), Some("src/lib.rs"));
}

fn thread_repo(server: &MockServer) -> crate::Repository {
    crate::open(
        "https://codeberg.org/phil65/repo",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v1", server.uri()))
            .with_token("gtok"),
    )
    .unwrap()
}

#[tokio::test]
async fn review_threads_are_answered_and_resolved() {
    let server = MockServer::start().await;
    let api = "/api/v1/repos/phil65/repo/pulls";
    Mock::given(method("POST"))
        .and(path(format!("{api}/2/comments/99/replies")))
        .and(body_json(serde_json::json!({ "body": "done" })))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 100, "body": "done", "path": "src/lib.rs", "position": 12,
            "pull_request_review_id": 10, "resolver": null,
            "user": { "login": "phil65" }, "created_at": "2026-01-01T00:00:00Z"
        })))
        .expect(1)
        .mount(&server)
        .await;
    // Gitea answers 204, Forgejo 200 with the comment.
    for (action, answer) in [
        ("resolve", ResponseTemplate::new(204)),
        (
            "unresolve",
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": 99 })),
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(format!("{api}/comments/99/{action}")))
            .respond_with(answer)
            .expect(1)
            .mount(&server)
            .await;
    }
    let repo = thread_repo(&server);
    let reply = repo.reply_pr_review_thread(2, "99", "done").await.unwrap();
    assert_eq!((reply.id.as_str(), reply.body.as_str()), ("100", "done"));
    assert_eq!(reply.reply_to.as_deref(), Some("99"));
    repo.resolve_pr_review_thread(2, "99", true).await.unwrap();
    repo.resolve_pr_review_thread(2, "99", false).await.unwrap();
}

#[tokio::test]
async fn servers_without_the_thread_routes_are_told_from_unknown_threads() {
    // version, whether it can resolve, whether it can reply
    for (version, resolves, replies) in [
        ("1.25.3", false, false),
        ("1.26.4", true, false),
        ("1.27.0", true, true),
        ("28.5.0", true, true),
        ("29.0.0+dev-661-gf2968818eb", true, true),
        ("17.0.0-178-4e13368+gitea-1.22.0", false, false),
        ("18.0.0+gitea-1.22.0", true, true),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/version"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "version": version })),
            )
            .mount(&server)
            .await;
        let repo = thread_repo(&server);
        // Everything else is a 404.
        let resolved = repo.resolve_pr_review_thread(2, "99", true).await;
        let replied = repo.reply_pr_review_thread(2, "99", "x").await.map(|_| ());
        for (result, has_route) in [(resolved, resolves), (replied, replies)] {
            match result.unwrap_err() {
                Error::NotFound(_) => assert!(has_route, "{version}"),
                Error::NotSupported { .. } => assert!(!has_route, "{version}"),
                other => panic!("{version}: {other}"),
            }
        }
    }
}

#[tokio::test]
async fn gitea_owner_list_repository_summaries_dirty_gate() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v1/users/phil65/repos"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "name": "clean-repo",
                "full_name": "phil65/clean-repo",
                "owner": { "login": "phil65" },
                "default_branch": "main",
                "private": false,
                "archived": false,
                "fork": false,
                "stars_count": 1,
                "forks_count": 0,
                "open_issues_count": 0,
                "html_url": "https://codeberg.org/phil65/clean-repo",
                "updated_at": "2026-12-01T00:00:00Z"
            },
            {
                "name": "dirty-repo",
                "full_name": "phil65/dirty-repo",
                "owner": { "login": "phil65" },
                "default_branch": "main",
                "private": false,
                "archived": false,
                "fork": false,
                "stars_count": 2,
                "forks_count": 0,
                "open_issues_count": 1,
                "html_url": "https://codeberg.org/phil65/dirty-repo",
                "updated_at": "2026-12-12T12:00:00Z"
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/phil65/dirty-repo/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "number": 4,
                "title": "PR on Codeberg",
                "body": "",
                "state": "open",
                "draft": false,
                "head": { "ref": "feat" },
                "base": { "ref": "main" },
                "user": { "login": "phil65" },
                "html_url": "https://codeberg.org/phil65/dirty-repo/pulls/4",
                "updated_at": "2026-12-12T11:00:00Z"
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/phil65/dirty-repo/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/phil65/dirty-repo/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "tag_name": "v0.2.0",
            "name": "v0.2.0",
            "body": "",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-10T00:00:00Z",
            "html_url": "https://codeberg.org/phil65/dirty-repo/releases/tag/v0.2.0"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/phil65/dirty-repo/commits/main/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sha": "abc123",
            "state": "success",
            "statuses": []
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/phil65/dirty-repo/commits"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "sha": "abc123",
                "commit": { "message": "latest commit" },
                "html_url": "https://codeberg.org/phil65/dirty-repo/commit/abc123"
            }
        ])))
        .mount(&server)
        .await;

    let owner = crate::open_owner(
        "https://codeberg.org/phil65",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v1", server.uri()))
            .with_token("gt_tok"),
    )
    .unwrap();

    let mut opts = crate::ListRepoSummariesOpts::default();
    opts.known_updated_at.insert(
        "phil65/clean-repo".to_string(),
        chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
    );

    let summaries = owner.list_repository_summaries(&opts).await.unwrap();
    assert_eq!(summaries.len(), 2);

    let dirty = summaries
        .iter()
        .find(|s| s.info.name == "dirty-repo")
        .unwrap();
    assert!(!dirty.unchanged);
    assert_eq!(dirty.ci_state, CommitStatusState::Success);
    assert_eq!(dirty.open_pr_count, 1);
    assert_eq!(dirty.latest_release.as_ref().unwrap().tag_name, "v0.2.0");

    let clean = summaries
        .iter()
        .find(|s| s.info.name == "clean-repo")
        .unwrap();
    assert!(clean.unchanged);
}

/// An owner with 60 forks, an archived repository, and then `app` (14 open pull requests) and `lib`.
async fn owner_with_many_forks(server: &MockServer, counts: bool) -> crate::Owner {
    let repo = |name: &str, fork: bool, archived: bool, open_prs: u64| {
        let mut repo = serde_json::json!({
            "name": name, "full_name": format!("acme/{name}"), "owner": { "login": "acme" },
            "fork": fork, "archived": archived, "default_branch": "main",
            "updated_at": "2026-12-01T00:00:00Z", "html_url": "x"
        });
        if counts {
            repo["open_pr_counter"] = open_prs.into();
        }
        repo
    };
    let mut repos: Vec<_> = (0..60)
        .map(|i| repo(&format!("fork{i}"), true, false, 0))
        .collect();
    repos.push(repo("old", false, true, 0));
    repos.push(repo("app", false, false, 14));
    repos.push(repo("lib", false, false, 3));
    let listed = "/users/acme/repos";
    let next = format!("<{}{listed}?limit=50&page=2>; rel=\"next\"", server.uri());
    Mock::given(method("GET"))
        .and(path(listed))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&repos[50..]))
        .with_priority(1)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(listed))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", next.as_str())
                .set_body_json(&repos[..50]),
        )
        .mount(server)
        .await;
    for (name, count) in [("app", 14), ("lib", 3)] {
        let prs: Vec<_> = (1..=count)
            .map(|n| {
                serde_json::json!({
                    "number": n, "title": "T", "state": "open",
                    "head": { "ref": "a" }, "base": { "ref": "main" }
                })
            })
            .collect();
        Mock::given(method("GET"))
            .and(path(format!("/repos/acme/{name}/pulls")))
            .respond_with(ResponseTemplate::new(200).set_body_json(prs))
            .mount(server)
            .await;
    }
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    crate::open_owner("https://codeberg.org/acme", opts).unwrap()
}

#[tokio::test]
async fn summaries_left_out_do_not_count_for_the_limit() {
    let server = MockServer::start().await;
    let owner = owner_with_many_forks(&server, true).await;
    for (limit, include_archived, expected) in [
        (None, false, vec!["app", "lib"]),
        (Some(1), false, vec!["app"]),
        (Some(2), false, vec!["app", "lib"]),
        (Some(5), false, vec!["app", "lib"]),
        (Some(2), true, vec!["app", "old"]),
        (Some(0), false, vec![]),
    ] {
        let opts = crate::ListRepoSummariesOpts {
            limit,
            include_archived,
            ..Default::default()
        };
        let found = owner.list_repository_summaries(&opts).await.unwrap();
        let mut names: Vec<&str> = found.iter().map(|s| s.info.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, expected, "{opts:?}");
    }
}

#[tokio::test]
async fn summaries_count_all_open_pull_requests() {
    for (counts, max_prs_per_repo, expected, warned) in [
        (true, 10, (14, 3), false),
        (true, 0, (14, 3), false),
        (false, 10, (10, 3), true),
        (false, 20, (14, 3), false),
    ] {
        let server = MockServer::start().await;
        let owner = owner_with_many_forks(&server, counts).await;
        let opts = crate::ListRepoSummariesOpts {
            include_archived: false,
            max_prs_per_repo,
            ..Default::default()
        };
        let found = owner.list_repository_summaries(&opts).await.unwrap();
        let of = |name: &str| found.iter().find(|s| s.info.name == name).unwrap();
        assert_eq!((of("app").open_pr_count, of("lib").open_pr_count), expected);
        let told = |name: &str| {
            of(name)
                .warnings
                .iter()
                .any(|w| w.contains("open_pr_count"))
        };
        assert_eq!((told("app"), told("lib")), (warned, false));
    }
}

#[tokio::test]
async fn get_branch_tells_the_default_branch() {
    let server = MockServer::start().await;
    let info = serde_json::json!({
        "id": 1, "name": "r", "full_name": "o/r", "owner": { "login": "o" },
        "default_branch": "main", "html_url": "https://forge/o/r"
    });
    let mut answers = vec![("/repos/o/r".to_string(), info)];
    for name in ["main", "dev"] {
        let commit = serde_json::json!({ "sha": "c1", "id": "c1", "commit": { "message": "m" } });
        answers.push((
            format!("/repos/o/r/branches/{name}"),
            serde_json::json!({ "name": name, "commit": commit }),
        ));
    }
    for (at, answer) in answers {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer))
            .mount(&server)
            .await;
    }
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://codeberg.org/o/r", opts).unwrap();
    assert!(repo.get_branch("main").await.unwrap().default);
    assert!(!repo.get_branch("dev").await.unwrap().default);
    let missing = repo.get_branch("nope").await;
    assert!(matches!(missing, Err(Error::NotFound(_))), "{missing:?}");
}

#[tokio::test]
async fn gitea_commit_status_counts_every_page() {
    let server = MockServer::start().await;
    let statuses = |range: std::ops::Range<usize>, status: &str| -> Vec<serde_json::Value> {
        range
            .map(|i| serde_json::json!({"context": format!("ci/{i}"), "status": status}))
            .collect()
    };
    // Each answer's `state` and `total_count` cover its own page only, and this server serves 30
    // entries at most.
    for (page, state, entries) in [
        ("1", "success", statuses(0..30, "success")),
        ("2", "failure", statuses(30..33, "failure")),
    ] {
        Mock::given(method("GET"))
            .and(path("/repos/forgejo/forgejo/commits/abc/status"))
            .and(query_param("page", page))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-total-count", "33")
                    .set_body_json(serde_json::json!({
                        "sha": "abc", "state": state, "statuses": entries,
                        "total_count": entries.len()
                    })),
            )
            .expect(1)
            .mount(&server)
            .await;
    }
    let repo = open_url(
        "https://codeberg.org/forgejo/forgejo",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t"),
    )
    .unwrap();
    let status = repo.get_commit_status("abc").await.unwrap();
    assert_eq!(status.checks.len(), 33);
    assert_eq!(status.state, CommitStatusState::Failure);
}

#[tokio::test]
async fn gitea_summaries_say_what_could_not_be_read() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/orgs/acme/repos"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "name": "app",
                "full_name": "acme/app",
                "owner": {"login": "acme"},
                "default_branch": "main",
                "html_url": "https://codeberg.org/acme/app"
            }])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "3600")
                .set_body_json(serde_json::json!({"message": "too many requests"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/commits"))
        .respond_with(ResponseTemplate::new(409).set_body_json(serde_json::json!({
            "message": "Git Repository is empty."
        })))
        .mount(&server)
        .await;
    // No release and no statuses: the mock server answers 404, which is no reason for a warning.

    let owner = crate::open_owner(
        "https://codeberg.org/acme",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t"),
    )
    .unwrap();
    let summaries = owner
        .list_repository_summaries(&Default::default())
        .await
        .unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].open_pr_count, 0);
    let warnings = &summaries[0].warnings;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("pull requests unavailable: rate limit exceeded"),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn gitea_create_repository_rejects_missing_org_or_other_user() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/orgs/acme-crop"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/orgs/Alice"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/orgs/myorg"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "username": "myorg",
            "full_name": "My Org"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "login": "alice"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/user/repos"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "tool",
            "full_name": "alice/tool",
            "owner": {"login": "alice"},
            "default_branch": "main",
            "private": false,
            "html_url": "https://codeberg.org/alice/tool"
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/orgs/myorg/repos"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "tool",
            "full_name": "myorg/tool",
            "owner": {"login": "myorg"},
            "default_branch": "main",
            "private": false,
            "html_url": "https://codeberg.org/myorg/tool"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("gt_tok");
    let req = CreateRepoRequest {
        name: "tool".into(),
        description: String::new(),
        private: false,
    };

    // Missing org must be rejected without calling POST /user/repos.
    let typo = crate::open_owner("https://codeberg.org/acme-crop", opts.clone()).unwrap();
    let err = typo.create_repository(&req).await.unwrap_err();
    assert!(
        matches!(err, Error::NotFound(_) | Error::Validation(_)),
        "{err:?}"
    );

    // Authenticated user (case-insensitive) succeeds via POST /user/repos.
    let myself = crate::open_owner("https://codeberg.org/Alice", opts.clone()).unwrap();
    let created = myself.create_repository(&req).await.unwrap();
    assert_eq!(created.full_name, "alice/tool");

    // Existing org succeeds via POST /orgs/myorg/repos.
    let org = crate::open_owner("https://codeberg.org/myorg", opts).unwrap();
    let created = org.create_repository(&req).await.unwrap();
    assert_eq!(created.full_name, "myorg/tool");
}

/// The answer to the POST is the review 41. What it holds is read afterwards.
async fn posted_review(
    comment: CreatePullRequestReviewComment,
    listed: ResponseTemplate,
) -> crate::Result<crate::Comment> {
    let server = MockServer::start().await;
    let reviews = "/api/v1/repos/phil65/repo/pulls/2/reviews";
    Mock::given(method("POST"))
        .and(path(reviews))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 41, "state": "COMMENT", "body": "", "user": { "login": "phil65" },
            "submitted_at": "2026-01-01T00:00:00Z", "html_url": "https://codeberg.org/r#41"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{reviews}/41/comments")))
        .respond_with(listed)
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(format!("{}/api/v1", server.uri()))
        .with_token("gtok")
        .with_max_retries(0);
    let repo = crate::open("https://codeberg.org/phil65/repo", opts).unwrap();
    repo.add_pr_review_comment(&comment).await
}

fn line_comment(line: u64, side: DiffSide) -> CreatePullRequestReviewComment {
    CreatePullRequestReviewComment {
        number: 2,
        commit_id: "c0ffee".into(),
        path: "a.rs".into(),
        body: "why?".into(),
        line,
        side,
        ..Default::default()
    }
}

#[tokio::test]
async fn a_line_comment_has_its_own_id_not_the_one_of_the_review() {
    let entry = |id: u64, path: &str, body: &str, new: u64, old: u64| {
        serde_json::json!({
            "id": id, "path": path, "body": body, "position": new, "original_position": old,
            "pull_request_review_id": 41, "user": { "login": "phil65" }, "resolver": null,
            "created_at": "2026-01-01T00:00:00Z", "html_url": format!("https://x/#{id}")
        })
    };
    // Pending comments of the author are published with it, the same text on the same line too.
    let listed = serde_json::json!([
        entry(907, "a.rs", "why?", 3, 0),
        entry(905, "a.rs", "why?", 3, 0),
        entry(908, "a.rs", "why?", 0, 3),
        entry(909, "a.rs", "other", 3, 0),
        entry(910, "b.rs", "why?", 3, 0),
        entry(911, "a.rs", "why?", 4, 0),
    ]);
    for (side, id) in [(DiffSide::New, "907"), (DiffSide::Old, "908")] {
        let listed = ResponseTemplate::new(200).set_body_json(&listed);
        let comment = posted_review(line_comment(3, side), listed).await.unwrap();
        assert_eq!((comment.id.as_str(), comment.body.as_str()), (id, "why?"));
        assert_eq!(comment.url, Some(format!("https://x/#{id}")));
        assert_eq!(comment.author.username, "phil65");
    }
}

#[tokio::test]
async fn the_only_line_comment_of_the_review_is_the_posted_one() {
    let stored = serde_json::json!({
        "id": 907, "path": "a.rs", "body": "why?\n\nadded by a filter", "position": 3,
        "original_position": 0, "user": { "login": "phil65" }, "resolver": null,
        "created_at": "2026-01-01T00:00:00Z"
    });
    let listed = ResponseTemplate::new(200).set_body_json(serde_json::json!([stored]));
    let sent = posted_review(line_comment(3, DiffSide::New), listed).await;
    assert_eq!(sent.unwrap().id, "907");
}

#[tokio::test]
async fn a_line_comment_with_an_unknown_id_is_reported_as_posted() {
    for listed in [
        ResponseTemplate::new(200).set_body_json(serde_json::json!([])),
        ResponseTemplate::new(500),
    ] {
        let sent = posted_review(line_comment(3, DiffSide::New), listed).await;
        let error = sent.unwrap_err();
        assert!(
            matches!(&error, Error::PartialReview { posted, unknown: 1, total: 1, .. }
                if posted.is_empty()),
            "{error:?}"
        );
        assert!(error.to_string().contains("which was posted"), "{error}");
    }
}

#[tokio::test]
async fn a_resolved_thread_does_not_hide_another_one_with_its_line_number() {
    let server = MockServer::start().await;
    let reviews = "/api/v1/repos/phil65/repo/pulls/2/reviews";
    // The answer carries the id of the review that it answers, and no resolver.
    let entry = |id: u64, new: u64, old: u64, resolved: bool| {
        serde_json::json!({
            "id": id, "path": "a.rs", "body": "x", "position": new, "original_position": old,
            "resolver": resolved.then(|| serde_json::json!({ "login": "me" })),
            "created_at": "2026-01-01T00:00:00Z"
        })
    };
    let listed = [
        (
            10,
            serde_json::json!([
                entry(100, 5, 0, true),
                entry(101, 5, 0, false),
                entry(102, 0, 5, false),
            ]),
        ),
        (11, serde_json::json!([entry(110, 5, 0, false)])),
    ];
    Mock::given(method("GET"))
        .and(path(reviews))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!([{ "id": 10 }, { "id": 11 }])),
        )
        .mount(&server)
        .await;
    for (review, comments) in listed {
        Mock::given(method("GET"))
            .and(path(format!("{reviews}/{review}/comments")))
            .respond_with(ResponseTemplate::new(200).set_body_json(comments))
            .mount(&server)
            .await;
    }
    let threads = thread_repo(&server)
        .list_pr_review_threads(2)
        .await
        .unwrap();
    let mut found: Vec<(&str, Option<u64>, usize, bool)> = threads
        .iter()
        .map(|t| (t.id.as_str(), t.line, t.comments.len(), t.is_resolved))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            ("100", Some(5), 2, true),
            ("102", Some(5), 1, false),
            ("110", Some(5), 1, false),
        ]
    );
}

#[tokio::test]
async fn issues_without_the_label_are_no_matches() {
    let server = MockServer::start().await;
    let issue = |number: u64, labels: &[&str]| {
        let labels: Vec<_> = labels
            .iter()
            .map(|name| serde_json::json!({ "id": 1, "name": name }))
            .collect();
        serde_json::json!({ "number": number, "title": "T", "state": "open", "labels": labels })
    };
    // The server knows none of the labels, so it lists all issues.
    let issues = "/api/v1/repos/phil65/repo/issues";
    let next = format!("<{}{issues}?page=2>; rel=\"next\"", server.uri());
    Mock::given(method("GET"))
        .and(path(issues))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            issue(3, &["Org/Bug", "ui"]),
            issue(4, &["org/bug"])
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(issues))
        .and(query_param("type", "issues"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", next.as_str())
                .set_body_json(serde_json::json!([issue(1, &[]), issue(2, &["ui"])])),
        )
        .mount(&server)
        .await;
    let repo = thread_repo(&server);
    for (labels, limit, expected) in [
        (vec![], None, vec![1, 2, 3, 4]),
        (vec!["typo"], None, vec![]),
        (vec!["org/bug"], None, vec![3, 4]),
        (vec!["org/bug"], Some(1), vec![3]),
        (vec!["org/bug", "ui"], None, vec![3]),
        (vec!["org/bug, ui"], None, vec![3]),
        (vec![""], None, vec![1, 2, 3, 4]),
    ] {
        let labels: Vec<String> = labels.into_iter().map(String::from).collect();
        let opts = ListIssuesOpts {
            labels: labels.clone(),
            limit,
            ..Default::default()
        };
        let search = SearchIssuesOpts {
            labels: labels.clone(),
            limit,
            ..Default::default()
        };
        let listed = repo.list_issues(&opts).await.unwrap();
        let found = repo.search_issues("T", &search).await.unwrap();
        for issues in [listed, found] {
            let numbers: Vec<u64> = issues.iter().map(|i| i.number).collect();
            assert_eq!(numbers, expected, "{labels:?}");
        }
    }
}

#[tokio::test]
async fn gitea_a_draft_stays_one_when_its_title_changes() {
    let server = MockServer::start().await;
    let pull = |title: &str| {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 1, "title": title, "state": "open", "draft": title.starts_with("wip:"),
            "head": { "ref": "a", "sha": "s" }, "base": { "ref": "main", "sha": "t" }
        }))
    };
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls/1"))
        .respond_with(pull("wip: Add cache"))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .respond_with(pull("x"))
        .mount(&server)
        .await;
    let repo = open_url(
        "https://gitea.com/acme/app",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t"),
    )
    .unwrap();
    for (new, sent) in [
        ("Add a cache", "wip: Add a cache"),
        ("[WIP] Add a cache", "[WIP] Add a cache"),
        // Only the prefix is gone: it is ready.
        ("Add cache", "Add cache"),
    ] {
        let req = UpdatePullRequest {
            title: Some(new.into()),
            ..Default::default()
        };
        repo.update_pull_request(1, &req).await.unwrap();
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = requests.last().unwrap().body_json().unwrap();
        assert_eq!(body, serde_json::json!({ "title": sent }));
    }
}

#[tokio::test]
async fn gitea_a_comparison_has_its_files() {
    let commit = |sha: &str, files: serde_json::Value, additions: u64| {
        serde_json::json!({
            "sha": sha, "commit": { "message": sha }, "files": files,
            "stats": { "additions": additions, "deletions": 1, "total": additions + 1 }
        })
    };
    let file = |name: &str, status: &str| serde_json::json!({ "filename": name, "status": status });
    // The newest first
    let commits = serde_json::json!([
        commit(
            "c2",
            serde_json::json!([
                file("tmp", "removed"),
                file("new", "modified"),
                file("back", "added")
            ]),
            2
        ),
        commit(
            "c1",
            serde_json::json!([
                file("tmp", "added"),
                file("new", "added"),
                file("back", "removed")
            ]),
            10
        ),
    ]);
    let diff = "diff --git a/src/a.go b/src/a.go\nindex 1..2 100644\n--- a/src/a.go\n+++ b/src/a.go\n\
                @@ -1,2 +1,3 @@\n a\n--- b\n+++ c\n+diff --git a/x b/x\n\
                diff --git \"a/\\303\\274.txt\" \"b/\\303\\274.txt\"\nnew file mode 100644\nindex 0..1\n\
                --- /dev/null\n+++ \"b/\\303\\274.txt\"\n@@ -0,0 +1 @@\n+x\n\\ No newline at end of file\n\
                diff --git a/old b/old\ndeleted file mode 100644\n--- a/old\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n\
                diff --git a/from b/to\nsimilarity index 100%\nrename from from\nrename to to\n\
                diff --git a/i.png b/i.png\nindex 1..2 100644\nBinary files a/i.png and b/i.png differ\n";
    let compare = async |forge_files: Option<serde_json::Value>, knows_diff: bool| {
        let server = MockServer::start().await;
        let mut json = serde_json::json!({ "total_commits": 2, "commits": commits });
        if let Some(files) = forge_files {
            json["files"] = files;
        }
        if knows_diff {
            Mock::given(query_param("output", "diff"))
                .respond_with(ResponseTemplate::new(200).set_body_string(diff))
                .with_priority(1)
                .mount(&server)
                .await;
        }
        Mock::given(path("/repos/o/r/compare/main...x"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json))
            .mount(&server)
            .await;
        let opts = ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t");
        let repo = open_url("https://gitea.com/o/r", opts).unwrap();
        let found = repo.compare_branches("main", "x").await.unwrap();
        assert_eq!(found.commits.len(), 2);
        let files: Vec<(String, String, u64, u64, bool)> = found
            .files
            .into_iter()
            .map(|f| {
                (
                    f.path,
                    f.status,
                    f.additions,
                    f.deletions,
                    f.patch.is_some(),
                )
            })
            .collect();
        (files, found.total_additions, found.total_deletions)
    };
    let as_text = |files: Vec<(String, String, u64, u64, bool)>| -> Vec<String> {
        let line =
            |(path, status, more, less, patch)| format!("{path} {status} +{more} -{less} {patch}");
        files.into_iter().map(line).collect()
    };

    let (files, additions, deletions) = compare(None, true).await;
    assert_eq!(
        as_text(files),
        [
            "src/a.go modified +2 -1 true",
            "\u{fc}.txt added +1 -0 true",
            "old deleted +0 -1 true",
            "to renamed +0 -0 false",
            "i.png modified +0 -0 false",
        ]
    );
    assert_eq!((additions, deletions), (3, 2));

    // Gitea before 1.27, Forgejo before 18
    let (files, additions, deletions) = compare(None, false).await;
    assert_eq!(
        as_text(files),
        ["back modified +0 -0 false", "new added +0 -0 false"]
    );
    assert_eq!((additions, deletions), (12, 2));

    // Forgejo 18
    let named = serde_json::json!([file("new", "added")]);
    let (files, additions, _) = compare(Some(named), false).await;
    assert_eq!(as_text(files), ["new added +0 -0 false"]);
    assert_eq!(additions, 12);
}

#[tokio::test]
async fn gitea_labels_of_an_issue_are_known_before_it_changes() {
    let server = MockServer::start().await;
    let ok = |body: serde_json::Value| ResponseTemplate::new(200).set_body_json(body);
    let label = |id: u64, name: &str| serde_json::json!({ "id": id, "name": name, "color": "f" });
    let issue = serde_json::json!({ "number": 5, "title": "t", "state": "closed" });
    for (verb, route, answer) in [
        (
            "GET",
            "/repos/o/r/labels",
            serde_json::json!([label(1, "bug")]),
        ),
        (
            "GET",
            "/orgs/o/labels",
            serde_json::json!([label(7, "org/priority")]),
        ),
        ("GET", "/repos/me/r/labels", serde_json::json!([])),
        ("PATCH", "/repos/o/r/issues/5", issue.clone()),
        ("POST", "/repos/o/r/issues", issue),
        (
            "PUT",
            "/repos/o/r/issues/5/labels",
            serde_json::json!([label(1, "bug"), label(7, "org/priority")]),
        ),
    ] {
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(ok(answer))
            .mount(&server)
            .await;
    }
    let repo = |url: &str| {
        let opts = ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t");
        open_url(url, opts).unwrap()
    };
    let update = |labels: &[&str]| UpdateIssue {
        state: Some(IssueState::Closed),
        labels: Some(labels.iter().map(|l| l.to_string()).collect()),
        ..Default::default()
    };
    let org = repo("https://gitea.com/o/r");
    let missing = org.update_issue(5, &update(&["bug", "typo"])).await;
    assert!(
        matches!(&missing, Err(Error::Validation(m)) if m.contains("'typo'")),
        "{missing:?}"
    );
    // The owner is a user, who has no labels.
    let missing = repo("https://gitea.com/me/r")
        .update_issue(5, &update(&["bug"]))
        .await;
    assert!(matches!(missing, Err(Error::Validation(_))), "{missing:?}");
    let writes = async || -> Vec<(String, serde_json::Value)> {
        let requests = server.received_requests().await.unwrap();
        let writes = requests.iter().filter(|r| r.method.as_str() != "GET");
        writes
            .map(|r| (r.method.to_string(), r.body_json().unwrap()))
            .collect()
    };
    assert!(writes().await.is_empty());

    let changed = org
        .update_issue(5, &update(&["Org/Priority", "bug"]))
        .await
        .unwrap();
    assert_eq!(changed.labels.len(), 2);
    let new = CreateIssue {
        title: "t".into(),
        body: String::new(),
        labels: vec!["org/priority".into()],
        assignees: Vec::new(),
    };
    org.create_issue(&new).await.unwrap();
    let writes = writes().await;
    assert_eq!(writes[1].0, "PUT");
    assert_eq!(writes[1].1, serde_json::json!({ "labels": [7, 1] }));
    assert_eq!(writes[2].1["labels"], serde_json::json!([7]));
}

/// Also on a server that does not know `since`, whose commits are read until they are too old.
#[tokio::test]
async fn gitea_commits_since_a_date_do_not_read_the_whole_history() {
    let server = MockServer::start().await;
    let date = |day: u32| Utc.with_ymd_and_hms(2026, 5, day, 0, 0, 0).unwrap();
    for page in 1..=10u32 {
        let commits: Vec<_> = (0..2)
            .map(|n| {
                serde_json::json!({
                    "sha": format!("p{page}n{n}"), "commit": { "message": "m" },
                    "created": date(30 - 2 * page - n)
                })
            })
            .collect();
        let url = format!("{}/repos/o/r/commits?page={}", server.uri(), page + 1);
        let mock = Mock::given(method("GET")).and(path("/repos/o/r/commits"));
        let answer = ResponseTemplate::new(200)
            .set_body_json(commits)
            .insert_header("link", format!("<{url}>; rel=\"next\""));
        let mock = match page {
            1 => mock.respond_with(answer).with_priority(6),
            _ => mock
                .and(query_param("page", page.to_string()))
                .respond_with(answer),
        };
        mock.mount(&server).await;
    }
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://codeberg.org/o/r", opts).unwrap();
    let list = async |limit: Option<usize>| -> Vec<String> {
        let opts = ListCommitsOpts {
            since: Some(date(25)),
            until: Some(date(27)),
            limit,
            ..Default::default()
        };
        let commits = repo.list_commits(&opts).await.unwrap();
        commits.into_iter().map(|c| c.sha).collect()
    };
    assert_eq!(list(None).await, ["p1n1", "p2n0", "p2n1"]);
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 3);
    let query: BTreeMap<_, _> = requests[0].url.query_pairs().into_owned().collect();
    assert_eq!(query["since"], "2026-05-25T00:00:00+00:00");
    assert_eq!(query["until"], "2026-05-27T00:00:00+00:00");
    assert_eq!(list(Some(2)).await, ["p1n1", "p2n0"]);
    assert!(list(Some(0)).await.is_empty());
}

#[tokio::test]
async fn gitea_list_workflow_runs_translates_unified_statuses() {
    let server = MockServer::start().await;
    let forgejo_run = |id: u64, status: &str| {
        serde_json::json!({
            "id": id,
            "workflow_id": "ci.yml",
            "status": status,
            "head_branch": "main",
            "head_sha": "abc123"
        })
    };
    let gitea_run = |id: u64, status: &str, conclusion: Option<&str>| {
        serde_json::json!({
            "id": id,
            "workflow_id": "ci.yml",
            "status": status,
            "conclusion": conclusion,
            "head_branch": "main",
            "head_sha": "abc123"
        })
    };
    Mock::given(method("GET"))
        .and(path("/repos/o/r/actions/runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "workflow_runs": [
                forgejo_run(1, "success"),
                forgejo_run(2, "failure"),
                forgejo_run(3, "running"),
                forgejo_run(4, "waiting"),
                forgejo_run(5, "canceled"),
                gitea_run(6, "completed", Some("success")),
                gitea_run(7, "completed", Some("cancelled")),
                gitea_run(8, "in_progress", None),
                gitea_run(9, "queued", None)
            ]
        })))
        .mount(&server)
        .await;

    let repo = open_url(
        "https://codeberg.org/o/r",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t"),
    )
    .unwrap();

    for (status, expected) in [
        ("completed", vec!["1", "2", "5", "6", "7"]),
        ("success", vec!["1", "6"]),
        ("failure", vec!["2"]),
        ("failed", vec!["2"]),
        ("in_progress", vec!["3", "8"]),
        ("running", vec!["3", "8"]),
        ("queued", vec!["4", "9"]),
        ("waiting", vec!["4", "9"]),
        ("cancelled", vec!["5", "7"]),
        ("canceled", vec!["5", "7"]),
    ] {
        let runs = repo
            .list_workflow_runs(&ListWorkflowRunsOpts {
                status: Some(status.into()),
                ..Default::default()
            })
            .await
            .unwrap();
        let ids: Vec<&str> = runs.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, expected, "status filter '{status}'");
    }
}
