use super::*;
use crate::open_url;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn github_repo_info_issues_prs_file_and_releases() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor"))
        .and(header("x-github-api-version", "2022-11-28"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": "githarbor",
            "full_name": "phil65/githarbor",
            "owner": {"login": "phil65"},
            "description": "Unified client",
            "default_branch": "main",
            "private": false,
            "archived": false,
            "fork": false,
            "stargazers_count": 42,
            "forks_count": 5,
            "open_issues_count": 3,
            "language": "Rust",
            "topics": ["git", "rust"],
            "license": {"spdx_id": "MIT"},
            "html_url": "https://github.com/phil65/githarbor"
        })))
        .mount(&server)
        .await;

    // Issues endpoint returns 1 real issue + 1 PR (which must be filtered out)
    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/issues"))
        .and(query_param("state", "open"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "number": 1,
                "title": "Real issue",
                "body": "Details",
                "state": "open",
                "user": {"login": "alice"},
                "labels": [{"name": "bug", "color": "ff0000"}]
            },
            {
                "number": 2,
                "title": "Actually a PR",
                "state": "open",
                "pull_request": {"url": "https://api.github.com/repos/phil65/githarbor/pulls/2"}
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/contents/README.md"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "path": "README.md",
            "sha": "abc123",
            "size": 5,
            "content": "aGVsbG8=\n"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "tag_name": "v1.0.0",
            "name": "v1.0.0",
            "body": "Initial release",
            "draft": false,
            "prerelease": false,
            "assets": [{
                "name": "bin.tar.gz",
                "browser_download_url": "https://example.com/bin.tar.gz",
                "size": 1024,
                "download_count": 7
            }]
        })))
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("ghp_test");
    let repo = open_url("https://github.com/phil65/githarbor", opts).unwrap();

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.stars, 42);
    assert_eq!(info.license.as_deref(), Some("MIT"));
    assert_eq!(info.edit_base_uri, "edit/main/");

    let issues = repo.list_issues(&ListIssuesOpts::default()).await.unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].number, 1);
    assert_eq!(issues[0].title, "Real issue");

    let file = repo.get_file("README.md", None).await.unwrap();
    assert_eq!(file.text().unwrap(), "hello");

    let rel = repo
        .get_latest_release(&GetLatestReleaseOpts::default())
        .await
        .unwrap();
    assert_eq!(rel.tag_name, "v1.0.0");
    assert_eq!(rel.assets.len(), 1);
}

#[tokio::test]
async fn github_upload_release_asset_and_search() {
    let server = MockServer::start().await;
    let upload_url = format!(
        "{}/uploads/repos/phil65/githarbor/releases/42/assets{{?name,label}}",
        server.uri()
    );

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/releases/tags/v0.2.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 42,
            "upload_url": upload_url,
            "tag_name": "v0.2.0",
            "name": "v0.2.0",
            "draft": false,
            "prerelease": false
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/uploads/repos/phil65/githarbor/releases/42/assets"))
        .and(query_param("name", "githarbor.tar.gz"))
        .and(query_param("label", "Linux binary"))
        .and(header("content-type", "application/gzip"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "githarbor.tar.gz",
            "browser_download_url": "https://github.com/phil65/githarbor/releases/download/v0.2.0/githarbor.tar.gz",
            "size": 11,
            "download_count": 0,
            "content_type": "application/gzip"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .and(query_param(
            "q",
            "timeout repo:phil65/githarbor is:issue is:open label:bug",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total_count": 1,
            "items": [{
                "number": 15,
                "title": "Fix request timeout",
                "body": "Details",
                "state": "open",
                "user": {"login": "alice"},
                "labels": [{"name": "bug", "color": "d73a4a"}]
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/search/code"))
        .and(header("accept", "application/vnd.github.text-match+json"))
        .and(query_param(
            "q",
            "resolve_token repo:phil65/githarbor path:src extension:rs",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total_count": 1,
            "items": [{
                "name": "http.rs",
                "path": "crates/githarbor/src/http.rs",
                "sha": "abc123",
                "html_url": "https://github.com/phil65/githarbor/blob/main/crates/githarbor/src/http.rs",
                "text_matches": [{"fragment": "pub fn resolve_token(...)"}]
            }]
        })))
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("ghp_test");
    let repo = open_url("https://github.com/phil65/githarbor", opts).unwrap();
    assert!(repo.capabilities().code_search);

    let asset = repo
        .upload_release_asset(&UploadReleaseAsset {
            tag_name: "v0.2.0".into(),
            name: "githarbor.tar.gz".into(),
            label: Some("Linux binary".into()),
            content_type: Some("application/gzip".into()),
            bytes: b"binary-data".to_vec(),
        })
        .await
        .unwrap();
    assert_eq!(asset.name, "githarbor.tar.gz");
    assert_eq!(asset.size, 11);

    let issues = repo
        .search_issues(
            "timeout",
            &SearchIssuesOpts {
                state: Some(IssueStateFilter::Open),
                labels: vec!["bug".into()],
                limit: Some(10),
            },
        )
        .await
        .unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].number, 15);

    let hits = repo
        .search_code(
            "resolve_token",
            &SearchCodeOpts {
                git_ref: None,
                path: Some("src".into()),
                extension: Some("rs".into()),
                limit: Some(10),
            },
        )
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "crates/githarbor/src/http.rs");
    assert_eq!(
        hits[0].snippet.as_deref(),
        Some("pub fn resolve_token(...)")
    );
}

#[tokio::test]
async fn github_ci_debugging_loop_and_labels_milestones() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/runs"))
        .and(query_param("branch", "main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "workflow_runs": [{
                "id": 4200,
                "workflow_id": 99,
                "name": "CI",
                "status": "completed",
                "conclusion": "failure",
                "head_branch": "main",
                "head_sha": "abc123",
                "run_number": 12
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/runs/4200/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jobs": [{
                "id": 777,
                "run_id": 4200,
                "name": "test (ubuntu)",
                "status": "completed",
                "conclusion": "failure",
                "runner_name": "GitHub Actions 4",
                "steps": [{"name": "Run pytest", "status": "completed", "conclusion": "failure", "number": 3}]
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/jobs/777/logs"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string("FAILED tests/test_foo.py::test_bar\n"),
        )
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(
            "/repos/phil65/githarbor/actions/workflows/ci.yml/dispatches",
        ))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(
            "/repos/phil65/githarbor/actions/runs/4200/rerun-failed-jobs",
        ))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/actions/runs/4200/cancel"))
        .respond_with(ResponseTemplate::new(202))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/labels"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "v0.3",
            "color": "0e8a16",
            "description": "Release 0.3"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/labels"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "name": "v0.3",
                "color": "0e8a16",
                "description": "Release 0.3"
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/repos/phil65/githarbor/labels/v0.3"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/milestones"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "number": 3,
            "title": "v0.3.0",
            "description": "CI loop",
            "state": "open",
            "open_issues": 2,
            "closed_issues": 5
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/milestones"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "number": 3,
                "title": "v0.3.0",
                "description": "CI loop",
                "state": "open"
            }])),
        )
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://github.com/phil65/githarbor",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("tok"),
    )
    .unwrap();

    let runs = repo
        .list_workflow_runs(&ListWorkflowRunsOpts {
            branch: Some("main".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].id, "4200");

    let jobs = repo.list_workflow_jobs("4200").await.unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].steps[0].name, "Run pytest");

    let logs = repo.get_job_logs("777").await.unwrap();
    assert!(logs.contains("FAILED tests/test_foo.py"));

    let dispatched = repo
        .dispatch_workflow(&DispatchWorkflow {
            workflow_id: "ci.yml".into(),
            git_ref: "main".into(),
            inputs: BTreeMap::from([("env".into(), "staging".into())]),
        })
        .await
        .unwrap();
    assert_eq!(dispatched, DispatchedRun::default());
    repo.rerun_workflow_run("4200", true).await.unwrap();
    repo.cancel_workflow_run("4200").await.unwrap();

    let created_lbl = repo
        .create_label(&CreateLabel {
            name: "v0.3".into(),
            color: "#0e8a16".into(),
            description: Some("Release 0.3".into()),
        })
        .await
        .unwrap();
    assert_eq!(created_lbl.name, "v0.3");
    assert_eq!(repo.list_labels().await.unwrap().len(), 1);
    repo.delete_label("v0.3").await.unwrap();

    let ms = repo
        .create_milestone(&CreateMilestone {
            title: "v0.3.0".into(),
            description: Some("CI loop".into()),
            due_on: None,
        })
        .await
        .unwrap();
    assert_eq!(ms.number, 3);
    assert_eq!(
        repo.list_milestones(IssueStateFilter::Open)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn github_issue_and_pr_reactions() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "login": "phil65" })),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/issues/12/reactions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 77,
                "content": "+1",
                "user": { "login": "phil65" },
                "created_at": "2026-01-01T00:00:00Z"
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/issues/12/reactions"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 88,
            "content": "rocket",
            "user": { "login": "phil65" },
            "created_at": "2026-01-02T00:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/repos/phil65/githarbor/issues/12/reactions/77"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/repos/phil65/githarbor/issues/12/reactions/88"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://github.com/phil65/githarbor",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("tok"),
    )
    .unwrap();

    let list = repo.list_issue_reactions(12).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id.as_deref(), Some("77"));
    assert_eq!(list[0].content, "+1");

    let added = repo.add_pr_reaction(12, "rocket").await.unwrap();
    assert_eq!(added.id.as_deref(), Some("88"));
    assert_eq!(added.content, "rocket");

    // Remove by content (resolves id 77 via list) and by explicit id (88).
    repo.remove_issue_reaction(12, "thumbsup").await.unwrap();
    repo.remove_pr_reaction(12, "88").await.unwrap();
}

#[tokio::test]
async fn github_write_paths_pr_reviews_and_owner_crud() {
    use crate::open_owner;
    use wiremock::matchers::body_partial_json;

    let server = MockServer::start().await;

    // Issue create, update, comments
    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/issues"))
        .and(body_partial_json(serde_json::json!({"title": "New bug"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "number": 10,
            "title": "New bug",
            "body": "Steps",
            "state": "open"
        })))
        .mount(&server)
        .await;

    Mock::given(method("PATCH"))
        .and(path("/repos/phil65/githarbor/issues/10"))
        .and(body_partial_json(serde_json::json!({"state": "closed"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 10,
            "title": "New bug",
            "body": "Fixed",
            "state": "closed"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/issues/10/comments"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 101,
            "body": "Confirmed",
            "user": {"login": "phil65"},
            "created_at": "2026-12-06T12:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/issues/10/comments"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "id": 101,
                "body": "Confirmed",
                "user": {"login": "phil65"},
                "created_at": "2026-12-06T12:00:00Z"
            }])),
        )
        .mount(&server)
        .await;

    // PR create, update, files, diff, review comment, review, merge
    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/pulls"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "number": 20,
            "title": "Feat PR",
            "body": "Body",
            "state": "open",
            "head": {"ref": "feat/x"},
            "base": {"ref": "main"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("PATCH"))
        .and(path("/repos/phil65/githarbor/pulls/20"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 20,
            "title": "Feat PR updated",
            "body": "Body",
            "state": "open",
            "head": {"ref": "feat/x"},
            "base": {"ref": "main"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/pulls/20/files"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "filename": "src/lib.rs",
                "status": "modified",
                "additions": 4,
                "deletions": 1,
                "patch": "@@ -1 +1 @@\n-a\n+b"
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/pulls/20"))
        .and(header("accept", "application/vnd.github.v3.diff"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string("--- a/src/lib.rs\n+++ b/src/lib.rs\n"),
        )
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/pulls/20/comments"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 202,
            "body": "Nit",
            "user": {"login": "reviewer"},
            "created_at": "2026-12-06T12:01:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/pulls/20/reviews"))
        .and(body_partial_json(serde_json::json!({"event": "APPROVE"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 303,
            "body": "LGTM",
            "user": {"login": "reviewer"},
            "submitted_at": "2026-12-06T12:02:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/repos/phil65/githarbor/pulls/20/merge"))
        .and(body_partial_json(
            serde_json::json!({"merge_method": "squash"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"merged": true})))
        .mount(&server)
        .await;

    // Branch + Release create
    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/git/refs"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "object": {"sha": "deadbeef"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/releases"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "tag_name": "v0.3.0",
            "name": "v0.3.0",
            "body": "Release notes",
            "draft": false,
            "prerelease": false
        })))
        .mount(&server)
        .await;

    // Owner CRUD (Organization)
    Mock::given(method("GET"))
        .and(path("/users/myorg"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "login": "myorg",
            "name": "My Org",
            "type": "Organization"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/users/myorg/repos"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "name": "alpha",
                "full_name": "myorg/alpha",
                "owner": {"login": "myorg"},
                "default_branch": "main",
                "html_url": "https://github.com/myorg/alpha"
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/orgs/myorg/repos"))
        .and(body_partial_json(
            serde_json::json!({"name": "beta", "private": true}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "beta",
            "full_name": "myorg/beta",
            "owner": {"login": "myorg"},
            "default_branch": "main",
            "private": true,
            "html_url": "https://github.com/myorg/beta"
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/repos/myorg/beta"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("ghp_test");
    let repo = open_url("https://github.com/phil65/githarbor", opts.clone()).unwrap();

    let created = repo
        .create_issue(&CreateIssue::new("New bug", "Steps"))
        .await
        .unwrap();
    assert_eq!(created.number, 10);

    let updated = repo
        .update_issue(
            10,
            &UpdateIssue {
                state: Some(IssueState::Closed),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.state, IssueState::Closed);

    let comment = repo.add_issue_comment(10, "Confirmed").await.unwrap();
    assert_eq!(comment.body, "Confirmed");
    assert_eq!(repo.list_issue_comments(10).await.unwrap().len(), 1);

    let pr = repo
        .create_pull_request(&CreatePullRequest {
            title: "Feat PR".into(),
            body: "Body".into(),
            head_branch: "feat/x".into(),
            base_branch: "main".into(),
            draft: false,
        })
        .await
        .unwrap();
    assert_eq!(pr.number, 20);

    let pr_upd = repo
        .update_pull_request(
            20,
            &UpdatePullRequest {
                title: Some("Feat PR updated".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(pr_upd.title, "Feat PR updated");
    assert_eq!(repo.list_pr_files(20).await.unwrap().len(), 1);
    assert!(repo.get_pr_diff(20).await.unwrap().contains("src/lib.rs"));

    let rc = repo
        .add_pr_review_comment(&CreatePullRequestReviewComment {
            number: 20,
            body: "Nit".into(),
            commit_id: "deadbeef".into(),
            path: "src/lib.rs".into(),
            line: 5,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(rc.body, "Nit");

    let rev = repo
        .submit_pr_review(20, &SubmitReview::new(ReviewEvent::Approve, "LGTM"))
        .await
        .unwrap();
    assert_eq!(rev.body, "LGTM");

    repo.merge_pull_request(
        20,
        &MergePullRequest {
            method: MergeMethod::Squash,
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let br = repo
        .create_branch("feat/new", &"d".repeat(40))
        .await
        .unwrap();
    assert_eq!(br.name, "feat/new");
    assert_eq!(br.sha, "deadbeef");

    let rel = repo
        .create_release(&CreateRelease {
            tag_name: "v0.3.0".into(),
            name: Some("v0.3.0".into()),
            body: "Release notes".into(),
            target_commitish: None,
            draft: false,
            prerelease: false,
        })
        .await
        .unwrap();
    assert_eq!(rel.tag_name, "v0.3.0");

    let owner = open_owner("https://github.com/myorg", opts).unwrap();
    assert_eq!(owner.get_user().await.unwrap().username, "myorg");
    assert_eq!(
        owner
            .list_repositories(&ListOwnerReposOpts::default())
            .await
            .unwrap()
            .len(),
        1
    );
    let beta = owner
        .create_repository(&CreateRepoRequest {
            name: "beta".into(),
            description: "Private repo".into(),
            private: true,
        })
        .await
        .unwrap();
    assert!(beta.private);
    owner.delete_repository("beta").await.unwrap();
}

#[tokio::test]
async fn github_comment_lifecycle_and_review_threads() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "login": "phil65" })),
        )
        .mount(&server)
        .await;

    Mock::given(method("PATCH"))
        .and(path("/repos/phil65/githarbor/issues/comments/500"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 500,
            "body": "updated text",
            "user": { "login": "phil65" },
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-02T00:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/repos/phil65/githarbor/issues/comments/500"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(
            "/repos/phil65/githarbor/issues/comments/500/reactions",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"id": 91, "content": "eyes", "user": {"login": "phil65"}}
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(
            "/repos/phil65/githarbor/issues/comments/500/reactions",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 92, "content": "+1", "user": {"login": "phil65"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path(
            "/repos/phil65/githarbor/issues/comments/500/reactions/91",
        ))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(wiremock::matchers::body_string_contains("reviewThreads"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "repository": {
                    "pullRequest": {
                        "reviewThreads": {
                            "nodes": [{
                                "id": "PRRT_abc",
                                "isResolved": false,
                                "isOutdated": false,
                                "path": "src/lib.rs",
                                "line": 42,
                                "comments": {
                                    "nodes": [{
                                        "databaseId": 700,
                                        "id": "PRRC_700",
                                        "body": "nit: rename this",
                                        "createdAt": "2026-01-01T00:00:00Z",
                                        "author": { "login": "reviewer" }
                                    }]
                                }
                            }]
                        }
                    }
                }
            }
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(wiremock::matchers::body_string_contains(
            "addPullRequestReviewThreadReply",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "addPullRequestReviewThreadReply": {
                    "comment": {
                        "databaseId": 701,
                        "id": "PRRC_701",
                        "body": "Done!",
                        "createdAt": "2026-01-02T00:00:00Z",
                        "author": { "login": "phil65" }
                    }
                }
            }
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(wiremock::matchers::body_string_contains(
            "resolveReviewThread",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "resolveReviewThread": { "thread": { "isResolved": true } } }
        })))
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://github.com/phil65/githarbor",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("tok"),
    )
    .unwrap();

    let edited = repo
        .update_issue_comment(1, "500", "updated text")
        .await
        .unwrap();
    assert_eq!(edited.body, "updated text");
    repo.delete_issue_comment(1, "500").await.unwrap();

    let crx = repo.list_comment_reactions(1, "500", false).await.unwrap();
    assert_eq!(crx[0].content, "eyes");
    let added = repo
        .add_comment_reaction(1, "500", "+1", false)
        .await
        .unwrap();
    assert_eq!(added.id.as_deref(), Some("92"));
    repo.remove_comment_reaction(1, "500", "eyes", false)
        .await
        .unwrap();

    let threads = repo.list_pr_review_threads(7).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].id, "PRRT_abc");
    assert_eq!(threads[0].path.as_deref(), Some("src/lib.rs"));
    assert!(!threads[0].is_resolved);

    let reply = repo
        .reply_pr_review_thread(7, "PRRT_abc", "Done!")
        .await
        .unwrap();
    assert_eq!(reply.id, "701");
    assert_eq!(reply.body, "Done!");

    repo.resolve_pr_review_thread(7, "PRRT_abc", true)
        .await
        .unwrap();
}

#[tokio::test]
async fn github_check_runs_merge_and_workflow_artifacts() {
    let server = MockServer::start().await;

    // Legacy status reports pending with 0 statuses (standard GitHub Actions behavior).
    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/commits/main/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sha": "deadbeef",
            "state": "pending",
            "statuses": []
        })))
        .mount(&server)
        .await;

    // Check Runs API reports the actual GitHub Actions jobs.
    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/commits/main/check-runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total_count": 2,
            "check_runs": [
                {
                    "name": "Rust (fmt, clippy, test)",
                    "status": "completed",
                    "conclusion": "success",
                    "html_url": "https://github.com/phil65/githarbor/runs/1",
                    "output": { "title": "All tests passed" }
                },
                {
                    "name": "Python",
                    "status": "completed",
                    "conclusion": "success",
                    "html_url": "https://github.com/phil65/githarbor/runs/2"
                }
            ]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/runs/501/artifacts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total_count": 1,
            "artifacts": [{
                "id": 777,
                "name": "githarbor-linux-x86_64",
                "size_in_bytes": 12,
                "expired": false,
                "archive_download_url": "https://api.github.com/repos/phil65/githarbor/actions/artifacts/777/zip"
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/artifacts/777/zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PK\x03\x04artifact"))
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://github.com/phil65/githarbor",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("tok"),
    )
    .unwrap();

    let status = repo.get_commit_status("main").await.unwrap();
    assert_eq!(status.state, CommitStatusState::Success);
    assert_eq!(status.checks.len(), 2);
    assert_eq!(status.checks[0].context, "Rust (fmt, clippy, test)");
    assert_eq!(
        status.checks[0].description.as_deref(),
        Some("All tests passed")
    );

    let artifacts = repo.list_workflow_artifacts("501").await.unwrap();
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0].id, "777");
    assert_eq!(artifacts[0].name, "githarbor-linux-x86_64");

    let bytes = repo.download_workflow_artifact("777").await.unwrap();
    assert_eq!(bytes, b"PK\x03\x04artifact");

    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("out/artifact.zip");
    let written = repo
        .download_workflow_artifact_to("777", &dest)
        .await
        .unwrap();
    assert_eq!(written, 12);
    assert_eq!(std::fs::read(&dest).unwrap(), b"PK\x03\x04artifact");
}

#[tokio::test]
async fn github_get_file_large_file_with_encoding_none_and_nullable_comment_user() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/contents/big.bin"))
        .and(header("accept", "application/vnd.github.raw+json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"LARGE_CONTENT".to_vec()))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/contents/big.bin"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "path": "big.bin",
            "sha": "abc123",
            "size": 13,
            "encoding": "none",
            "content": "",
            "download_url": "https://raw.githubusercontent.com/phil65/githarbor/main/big.bin"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/issues/1/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 100,
                "body": "from deleted user",
                "user": null,
                "created_at": "2026-01-01T00:00:00Z"
            }
        ])))
        .mount(&server)
        .await;

    let repo = open_url(
        "https://github.com/phil65/githarbor",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("ghp_test"),
    )
    .unwrap();

    let file = repo.get_file("big.bin", None).await.unwrap();
    assert_eq!(file.bytes, b"LARGE_CONTENT");
    assert_eq!(file.size, 13);

    let comments = repo.list_issue_comments(1).await.unwrap();
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].author.username, "ghost");
}

#[tokio::test]
async fn recursive_download_rejects_path_traversal_entries() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/git/trees/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "tree": [
                {"path": "../../escape.txt", "sha": "111", "type": "blob", "mode": "100644"}
            ]
        })))
        .mount(&server)
        .await;

    let repo = open_url(
        "https://github.com/phil65/githarbor",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("ghp_test"),
    )
    .unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let err = repo
        .download(
            "",
            tmp.path(),
            &crate::DownloadOpts {
                git_ref: Some("main".into()),
                recursive: true,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Validation(_)));
}

#[tokio::test]
async fn github_owner_list_repository_summaries_graphql() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "login": "phil65"
        })))
        .mount(&server)
        .await;

    let gql_body: serde_json::Value = serde_json::from_str(
        r#"{
            "data": {
                "viewer": {
                    "repositories": {
                        "pageInfo": { "hasNextPage": false, "endCursor": null },
                        "nodes": [
                            {
                                "name": "agentpool",
                                "nameWithOwner": "phil65/agentpool",
                                "owner": { "login": "phil65" },
                                "description": "Agent framework",
                                "url": "https://github.com/phil65/agentpool",
                                "isPrivate": false,
                                "isArchived": false,
                                "isFork": false,
                                "stargazerCount": 42,
                                "forkCount": 3,
                                "createdAt": "2025-01-01T00:00:00Z",
                                "updatedAt": "2026-12-12T20:00:00Z",
                                "pushedAt": "2026-12-12T22:00:00Z",
                                "licenseInfo": { "spdxId": "MIT" },
                                "primaryLanguage": { "name": "Python" },
                                "languages": { "nodes": [{ "name": "Python" }, { "name": "Rust" }] },
                                "repositoryTopics": { "nodes": [{ "topic": { "name": "ai" } }] },
                                "latestRelease": {
                                    "tagName": "v2.29.9",
                                    "name": "v2.29.9",
                                    "publishedAt": "2026-12-10T10:00:00Z",
                                    "url": "https://github.com/phil65/agentpool/releases/tag/v2.29.9",
                                    "isPrerelease": false,
                                    "tagCommit": { "oid": "sha_rel" }
                                },
                                "openIssues": {
                                    "totalCount": 1,
                                    "nodes": [{
                                        "number": 10,
                                        "title": "Add provider",
                                        "url": "https://github.com/phil65/agentpool/issues/10",
                                        "updatedAt": "2026-12-11T12:00:00Z",
                                        "author": { "login": "alice" },
                                        "labels": { "nodes": [{ "name": "enhancement", "color": "0e8a16", "description": "" }] }
                                    }]
                                },
                                "pullRequests": {
                                    "totalCount": 1,
                                    "nodes": [{
                                        "number": 55,
                                        "title": "feat: multi-forge",
                                        "url": "https://github.com/phil65/agentpool/pull/55",
                                        "isDraft": false,
                                        "updatedAt": "2026-12-12T18:00:00Z",
                                        "author": { "login": "phil65" },
                                        "reviewDecision": "APPROVED",
                                        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "SUCCESS" } } }] }
                                    }]
                                },
                                "defaultBranchRef": {
                                    "name": "main",
                                    "target": {
                                        "oid": "sha_head",
                                        "committedDate": "2026-12-12T22:00:00Z",
                                        "messageHeadline": "feat: latest change",
                                        "url": "https://github.com/phil65/agentpool/commit/sha_head",
                                        "author": { "name": "phil65" },
                                        "statusCheckRollup": { "state": "FAILURE" },
                                        "history": { "nodes": [{ "oid": "sha_head" }, { "oid": "sha_mid" }, { "oid": "sha_rel" }] },
                                        "checkSuites": {
                                            "nodes": [{
                                                "status": "COMPLETED",
                                                "conclusion": "SUCCESS",
                                                "updatedAt": "2026-12-12T22:05:00Z",
                                                "workflowRun": {
                                                    "databaseId": 999,
                                                    "runNumber": 42,
                                                    "url": "https://github.com/phil65/agentpool/actions/runs/999",
                                                    "workflow": { "id": "W_1", "name": "Build" }
                                                }
                                            }]
                                        }
                                    }
                                }
                            }
                        ]
                    }
                }
            }
        }"#,
    )
    .unwrap();

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(gql_body))
        .mount(&server)
        .await;

    let owner = crate::open_owner(
        "https://github.com/phil65",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("ghp_test"),
    )
    .unwrap();

    let summaries = owner
        .list_repository_summaries(&crate::ListRepoSummariesOpts::default())
        .await
        .unwrap();
    assert_eq!(summaries.len(), 1);
    let s = &summaries[0];
    assert_eq!(s.info.full_name, "phil65/agentpool");
    // Workflow conclusion (SUCCESS) takes precedence over rollup FAILURE (continue-on-error jobs).
    assert_eq!(s.ci_state, CommitStatusState::Success);
    assert_eq!(s.unreleased_commits, Some(2));
    assert!(!s.unreleased_capped);
    assert_eq!(s.open_pr_count, 1);
    assert_eq!(s.open_prs[0].ci_state, CommitStatusState::Success);
    assert_eq!(s.open_issue_count, 1);
    assert_eq!(s.languages, vec!["Python", "Rust"]);
}

#[tokio::test]
async fn github_commit_status_counts_every_page() {
    let server = MockServer::start().await;
    let status_path = "/repos/phil65/githarbor/commits/abc/status";
    let runs_path = "/repos/phil65/githarbor/commits/abc/check-runs";
    let next = |p: &str| format!("<{}{p}?per_page=100&page=2>; rel=\"next\"", server.uri());

    Mock::given(method("GET"))
        .and(path(status_path))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", next(status_path).as_str())
                .set_body_json(serde_json::json!({
                    "sha": "abc", "state": "success",
                    "statuses": [{"context": "cla", "state": "success"}]
                })),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(status_path))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sha": "abc", "state": "success",
            "statuses": [{"context": "deploy", "state": "success"}]
        })))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(runs_path))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", next(runs_path).as_str())
                .set_body_json(serde_json::json!({
                    "check_runs": [{"name": "lint", "status": "completed", "conclusion": "success"}]
                })),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(runs_path))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "check_runs": [{"name": "test", "status": "completed", "conclusion": "failure"}]
        })))
        .with_priority(1)
        .mount(&server)
        .await;

    let repo = open_url(
        "https://github.com/phil65/githarbor",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t"),
    )
    .unwrap();
    let status = repo.get_commit_status("abc").await.unwrap();
    assert_eq!(status.sha, "abc");
    let names: Vec<_> = status.checks.iter().map(|c| c.context.as_str()).collect();
    assert_eq!(names, ["cla", "deploy", "lint", "test"]);
    assert_eq!(status.state, CommitStatusState::Failure);
}

#[tokio::test]
async fn github_unknown_check_conclusions_are_not_green() {
    for (conclusion, expected) in [
        ("startup_failure", CommitStatusState::Failure),
        ("something_new", CommitStatusState::Unknown),
        ("skipped", CommitStatusState::Success),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/commits/abc/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "sha": "abc", "state": "pending", "statuses": []
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/commits/abc/check-runs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "check_runs": [
                    {"name": "lint", "status": "completed", "conclusion": "success"},
                    {"name": "test", "status": "completed", "conclusion": conclusion}
                ]
            })))
            .mount(&server)
            .await;
        let repo = open_url(
            "https://github.com/phil65/githarbor",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("t"),
        )
        .unwrap();
        let status = repo.get_commit_status("abc").await.unwrap();
        assert_eq!(status.state, expected, "{conclusion}");
    }
}

#[tokio::test]
async fn github_merge_deletes_only_branches_of_the_same_repository() {
    let base = serde_json::json!({"ref": "main", "repo": {"full_name": "phil65/githarbor"}});
    for (head_repo, deletes) in [
        (serde_json::json!({"full_name": "Phil65/GitHarbor"}), 1),
        (serde_json::json!({"full_name": "someone/githarbor"}), 0),
        // The fork was deleted: `develop` may be an unrelated branch of the base repository.
        (serde_json::Value::Null, 0),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/pulls/5"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "number": 5,
                "title": "PR",
                "state": "open",
                "head": {"ref": "develop", "sha": "abc", "repo": head_repo},
                "base": base
            })))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/repos/phil65/githarbor/pulls/5/merge"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "merged": true
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/repos/phil65/githarbor/git/refs/heads/develop"))
            .respond_with(ResponseTemplate::new(204))
            .expect(deletes)
            .mount(&server)
            .await;

        let repo = open_url(
            "https://github.com/phil65/githarbor",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("t"),
        )
        .unwrap();
        let pr = repo.get_pull_request(5).await.unwrap();
        assert_eq!(pr.head_sha.as_deref(), Some("abc"));
        assert_eq!(pr.from_fork, Some(deletes == 0));
        repo.merge_pull_request(
            5,
            &MergePullRequest {
                delete_branch: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        server.verify().await;
    }
}

#[tokio::test]
async fn github_graphql_errors_keep_their_meaning() {
    for (kind, message) in [
        ("RATE_LIMITED", "API rate limit exceeded for user ID 1."),
        ("NOT_FOUND", "Could not resolve to a node."),
        (
            "FORBIDDEN",
            "Resource not accessible by personal access token",
        ),
        (
            "INSUFFICIENT_SCOPES",
            "Your token has not been granted the required scopes.",
        ),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-ratelimit-limit", "5000")
                    .insert_header("x-ratelimit-remaining", "0")
                    .insert_header("x-ratelimit-reset", "1893456000")
                    .set_body_json(serde_json::json!({
                        "data": null,
                        "errors": [{"type": kind, "message": message}]
                    })),
            )
            .mount(&server)
            .await;
        let repo = open_url(
            "https://github.com/phil65/githarbor",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("t"),
        )
        .unwrap();
        for err in [
            repo.list_pr_review_threads(1).await.unwrap_err(),
            repo.reply_pr_review_thread(1, "PRRT_x", "hi")
                .await
                .unwrap_err(),
            repo.resolve_pr_review_thread(1, "PRRT_x", true)
                .await
                .unwrap_err(),
        ] {
            match (kind, err) {
                ("RATE_LIMITED", Error::RateLimited { reset_at, .. }) => {
                    let off = reset_at.unwrap().timestamp() - 1_893_456_000;
                    assert!(off.abs() <= 2, "{off}");
                }
                ("NOT_FOUND", Error::NotFound(_))
                | ("FORBIDDEN" | "INSUFFICIENT_SCOPES", Error::Auth(_)) => {}
                (kind, err) => panic!("{kind} became {err:?}"),
            }
        }
    }
}

/// Open `acme` on a server whose GraphQL endpoint gives `answers` in order.
async fn github_owner_with_graphql(
    answers: Vec<ResponseTemplate>,
) -> (MockServer, crate::owner::Owner) {
    let server = MockServer::start().await;
    for answer in answers {
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(answer)
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }
    let owner = crate::open_owner(
        "https://github.com/acme",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t"),
    )
    .unwrap();
    (server, owner)
}

#[tokio::test]
async fn github_summaries_keep_partial_errors_and_retry_bad_gateways() {
    let node = |name: &str| {
        serde_json::json!({
            "name": name,
            "nameWithOwner": format!("acme/{name}"),
            "owner": {"login": "acme"},
            "url": format!("https://github.com/acme/{name}")
        })
    };
    let (_server, owner) = github_owner_with_graphql(vec![
        ResponseTemplate::new(502),
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {"repositoryOwner": {"repositories": {
                "pageInfo": {"hasNextPage": false, "endCursor": null},
                "nodes": [node("a"), node("b")]
            }}},
            "errors": [{
                "type": "FORBIDDEN",
                "path": ["repositoryOwner", "repositories", "nodes", 1, "issues"],
                "message": "Resource not accessible by integration"
            }]
        })),
    ])
    .await;
    let summaries = owner
        .list_repository_summaries(&Default::default())
        .await
        .unwrap();
    assert_eq!(summaries.len(), 2);
    assert!(summaries[0].warnings.is_empty());
    assert_eq!(
        summaries[1].warnings,
        ["issues unavailable: Resource not accessible by integration"]
    );
}

#[tokio::test]
async fn github_summaries_without_any_readable_repository_are_an_error() {
    let answer = |nodes: serde_json::Value, errors: serde_json::Value| {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {"repositoryOwner": {"repositories": {
                "pageInfo": {"hasNextPage": false, "endCursor": null},
                "nodes": nodes
            }}},
            "errors": errors
        }))
    };
    let sso = serde_json::json!([{
        "type": "FORBIDDEN",
        "path": ["repositoryOwner", "repositories", "nodes", 0],
        "message": "Resource protected by organization SAML enforcement"
    }]);
    let (_server, owner) = github_owner_with_graphql(vec![
        answer(serde_json::json!([null]), sso.clone()),
        answer(serde_json::Value::Null, sso),
        // An owner without repositories is no error.
        answer(serde_json::json!([]), serde_json::json!([])),
    ])
    .await;
    let opts = crate::ListRepoSummariesOpts::default();
    for _ in 0..2 {
        let err = owner.list_repository_summaries(&opts).await.unwrap_err();
        assert!(matches!(err, Error::Auth(_)), "{err:?}");
    }
    assert!(
        owner
            .list_repository_summaries(&opts)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn github_summaries_of_an_unreadable_owner_are_an_error() {
    let answer = |errors: serde_json::Value| {
        ResponseTemplate::new(200)
            .set_body_json(serde_json::json!({"data": {"repositoryOwner": null}, "errors": errors}))
    };
    let (_server, owner) = github_owner_with_graphql(vec![
        answer(serde_json::json!([])),
        answer(serde_json::json!([{"type": "RATE_LIMITED", "message": "API rate limit exceeded"}])),
    ])
    .await;
    let opts = crate::ListRepoSummariesOpts::default();
    let err = owner.list_repository_summaries(&opts).await.unwrap_err();
    assert!(matches!(err, Error::NotFound(_)), "{err:?}");
    let err = owner.list_repository_summaries(&opts).await.unwrap_err();
    assert!(matches!(err, Error::RateLimited { .. }), "{err:?}");
}

#[tokio::test]
async fn github_summaries_paginate_past_300_repositories() {
    let pages = 16usize;
    let per_page = 20usize;
    let answers: Vec<ResponseTemplate> = (0..pages)
        .map(|page| {
            let nodes: Vec<serde_json::Value> = (0..per_page)
                .map(|j| {
                    let idx = page * per_page + j;
                    serde_json::json!({
                        "name": format!("repo-{idx}"),
                        "nameWithOwner": format!("acme/repo-{idx}"),
                        "url": format!("https://github.com/acme/repo-{idx}"),
                        "isPrivate": false,
                        "isArchived": false,
                        "isFork": false,
                        "stargazerCount": 0,
                        "forkCount": 0
                    })
                })
                .collect();
            let has_next = page + 1 < pages;
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {
                    "repositoryOwner": {
                        "repositories": {
                            "pageInfo": {
                                "hasNextPage": has_next,
                                "endCursor": if has_next { Some(format!("c{page}")) } else { None }
                            },
                            "nodes": nodes
                        }
                    }
                }
            }))
        })
        .collect();

    let (_server, owner) = github_owner_with_graphql(answers).await;
    let summaries = owner
        .list_repository_summaries(&crate::ListRepoSummariesOpts::default())
        .await
        .unwrap();
    assert_eq!(summaries.len(), pages * per_page);
    assert_eq!(summaries[319].info.name, "repo-319");
}

#[tokio::test]
async fn github_create_repository_rejects_other_user_and_allows_self_case_insensitively() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "login": "bob",
            "type": "User"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/users/Alice"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "login": "alice",
            "type": "User"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "login": "alice",
            "type": "User"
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
            "html_url": "https://github.com/alice/tool"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("ghp_test");

    let req = CreateRepoRequest {
        name: "tool".into(),
        description: String::new(),
        private: false,
    };

    // Another user must be rejected without calling POST /user/repos.
    let other = crate::open_owner("https://github.com/bob", opts.clone()).unwrap();
    let err = other.create_repository(&req).await.unwrap_err();
    assert!(
        matches!(err, Error::Validation(_) | Error::NotFound(_)),
        "{err:?}"
    );

    // The authenticated user (case-insensitive) succeeds via POST /user/repos.
    let myself = crate::open_owner("https://github.com/Alice", opts).unwrap();
    let created = myself.create_repository(&req).await.unwrap();
    assert_eq!(created.full_name, "alice/tool");
}

#[tokio::test]
async fn github_list_tree_walks_subtrees_when_truncated_and_errors_if_still_truncated() {
    let server = MockServer::start().await;

    // Case A: subfolder under a truncated root tree.
    Mock::given(method("GET"))
        .and(path("/repos/o/r/git/trees/main"))
        .and(query_param("recursive", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "truncated": true,
            "tree": [{ "path": "README.md", "sha": "s0", "type": "blob", "size": 5 }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/git/trees/main"))
        .and(wiremock::matchers::query_param_is_missing("recursive"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "truncated": false,
            "tree": [{ "path": "crates", "sha": "sha_crates", "type": "tree" }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/git/trees/sha_crates"))
        .and(wiremock::matchers::query_param_is_missing("recursive"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "truncated": false,
            "tree": [{ "path": "sub", "sha": "sha_sub", "type": "tree" }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/git/trees/sha_sub"))
        .and(query_param("recursive", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "truncated": false,
            "tree": [{ "path": "lib.rs", "sha": "s_lib", "type": "blob", "size": 10 }]
        })))
        .mount(&server)
        .await;

    // Case B: root recursive truncated, walks child subtrees to completion.
    Mock::given(method("GET"))
        .and(path("/repos/o/r2/git/trees/main"))
        .and(query_param("recursive", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "truncated": true,
            "tree": [{ "path": "a.txt", "sha": "sa", "type": "blob" }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r2/git/trees/main"))
        .and(wiremock::matchers::query_param_is_missing("recursive"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "truncated": false,
            "tree": [
                { "path": "a.txt", "sha": "sa", "type": "blob", "size": 1 },
                { "path": "dir", "sha": "sha_dir", "type": "tree" }
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r2/git/trees/sha_dir"))
        .and(query_param("recursive", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "truncated": false,
            "tree": [{ "path": "b.txt", "sha": "sb", "type": "blob", "size": 2 }]
        })))
        .mount(&server)
        .await;

    // Case C: non-recursive tree itself is truncated -> must return an error.
    Mock::given(method("GET"))
        .and(path("/repos/o/r3/git/trees/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "truncated": true,
            "tree": [{ "path": "a.txt", "sha": "sa", "type": "blob" }]
        })))
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("ghp_test");

    let r1 = open_url("https://github.com/o/r", opts.clone()).unwrap();
    let entries = r1
        .list_tree("crates/sub", Some("main"), true)
        .await
        .unwrap();
    let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, vec!["crates/sub/lib.rs"]);

    let r2 = open_url("https://github.com/o/r2", opts.clone()).unwrap();
    let entries = r2.list_tree("", Some("main"), true).await.unwrap();
    let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, vec!["a.txt", "dir", "dir/b.txt"]);

    let r3 = open_url("https://github.com/o/r3", opts).unwrap();
    let err = r3.list_tree("", Some("main"), true).await.unwrap_err();
    assert!(matches!(err, Error::Validation(_)), "{err:?}");
}

#[tokio::test]
async fn github_compare_branches_paginates_all_commits_beyond_250() {
    let server = MockServer::start().await;

    let make_commits = |start: usize, count: usize| -> Vec<serde_json::Value> {
        (start..start + count)
            .map(|i| {
                serde_json::json!({
                    "sha": format!("{i:040x}"),
                    "commit": { "message": format!("commit {i}") }
                })
            })
            .collect()
    };

    for (page, start, count, has_next) in [
        (1usize, 0usize, 100usize, true),
        (2, 100, 100, true),
        (3, 200, 100, true),
        (4, 300, 50, false),
    ] {
        let mut body = serde_json::json!({
            "ahead_by": 350,
            "behind_by": 0,
            "total_commits": 350,
            "commits": make_commits(start, count),
        });
        if page == 1 {
            body["files"] = serde_json::json!([{
                "filename": "src/lib.rs",
                "status": "modified",
                "additions": 10,
                "deletions": 2,
                "patch": "@@ -1 +1 @@\n-a\n+b"
            }]);
        }
        let mut resp = ResponseTemplate::new(200).set_body_json(body);
        if has_next {
            resp = resp.insert_header(
                "link",
                format!(
                    "<{}/repos/o/r/compare/v1...main?per_page=100&page={}>; rel=\"next\"",
                    server.uri(),
                    page + 1
                ),
            );
        }
        Mock::given(method("GET"))
            .and(path("/repos/o/r/compare/v1...main"))
            .and(query_param("per_page", "100"))
            .and(query_param("page", page.to_string()))
            .respond_with(resp)
            .expect(1)
            .mount(&server)
            .await;
    }

    let repo = open_url(
        "https://github.com/o/r",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("ghp_test"),
    )
    .unwrap();

    let cmp = repo.compare_branches("v1", "main").await.unwrap();
    assert_eq!(cmp.ahead_by, Some(350));
    assert_eq!(cmp.commits.len(), 350);
    assert_eq!(cmp.commits[0].sha, format!("{:040x}", 0));
    assert_eq!(cmp.commits[349].sha, format!("{:040x}", 349));
    assert_eq!(cmp.files.len(), 1);
    assert_eq!(cmp.total_additions, 10);
    assert_eq!(cmp.total_deletions, 2);
}

/// 600 is a comment of the conversation, 700 one on a line of the diff of pull request 7.
#[tokio::test]
async fn line_comments_of_a_review_are_edited_deleted_and_reacted_to() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "login": "me" })),
        )
        .mount(&server)
        .await;
    let repo_path = "/repos/o/r";
    let comment = |id: u64, body: &str| {
        serde_json::json!({
            "id": id, "body": body, "user": { "login": "me" },
            "created_at": "2026-01-01T00:00:00Z",
            "pull_request_url": "https://api.github.com/repos/o/r/pulls/7"
        })
    };
    let reaction = serde_json::json!({ "id": 9, "content": "+1", "user": { "login": "me" } });
    for (list, id) in [("issues", 600), ("pulls", 700)] {
        let at = format!("{repo_path}/{list}/comments/{id}");
        let ok = |body: serde_json::Value| ResponseTemplate::new(200).set_body_json(body);
        for (verb, path_of, answer) in [
            ("GET", at.clone(), ok(comment(id, "old"))),
            ("PATCH", at.clone(), ok(comment(id, "new"))),
            ("DELETE", at.clone(), ResponseTemplate::new(204)),
            ("POST", format!("{at}/reactions"), ok(reaction.clone())),
            (
                "GET",
                format!("{at}/reactions"),
                ok(serde_json::json!([reaction])),
            ),
            (
                "DELETE",
                format!("{at}/reactions/9"),
                ResponseTemplate::new(204),
            ),
        ] {
            Mock::given(method(verb))
                .and(path(path_of))
                .respond_with(answer)
                .mount(&server)
                .await;
        }
    }
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://github.com/o/r", opts).unwrap();
    for id in ["600", "700"] {
        let edited = repo.update_pr_comment(7, id, "new").await.unwrap();
        assert_eq!((edited.id.as_str(), edited.body.as_str()), (id, "new"));
        let added = repo.add_comment_reaction(7, id, "+1", true).await.unwrap();
        assert_eq!(added.id.as_deref(), Some("9"));
        let listed = repo.list_comment_reactions(7, id, true).await.unwrap();
        assert_eq!(listed.len(), 1);
        repo.remove_comment_reaction(7, id, "+1", true)
            .await
            .unwrap();
        repo.delete_pr_comment(7, id).await.unwrap();
    }

    // Not when it is of another pull request, of none, or not asked for one.
    let refused = [
        repo.delete_pr_comment(17, "700").await,
        repo.delete_pr_comment(7, "800").await,
        repo.delete_issue_comment(7, "700").await,
        repo.add_comment_reaction(7, "700", "+1", false)
            .await
            .map(|_| ()),
    ];
    for result in refused {
        assert!(matches!(result, Err(Error::NotFound(_))), "{result:?}");
    }

    // Nor "not found" when that is not known.
    Mock::given(method("GET"))
        .and(path("/repos/o/r/pulls/comments/900"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    let unknown = repo.delete_pr_comment(7, "900").await;
    assert!(matches!(unknown, Err(Error::Auth(_))), "{unknown:?}");
}

#[tokio::test]
async fn a_branch_is_created_from_a_name_as_well_as_a_sha() {
    let server = MockServer::start().await;
    let sha = "0123456789abcdef0123456789abcdef01234567";
    Mock::given(method("GET"))
        .and(path("/repos/o/r/commits/release%2F1.x"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "sha": sha, "commit": { "message": "m" } })),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/git/refs"))
        .and(body_json(
            serde_json::json!({ "ref": "refs/heads/feat/x", "sha": sha }),
        ))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(serde_json::json!({ "object": { "sha": sha } })),
        )
        .expect(2)
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://github.com/o/r", opts).unwrap();
    for base in ["release/1.x", sha] {
        let branch = repo.create_branch("feat/x", base).await.unwrap();
        assert_eq!((branch.name.as_str(), branch.sha.as_str()), ("feat/x", sha));
    }
    // Nothing is written for an unknown name.
    let unknown = repo.create_branch("feat/x", "nope").await;
    assert!(matches!(unknown, Err(Error::NotFound(_))), "{unknown:?}");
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
    let repo = open_url("https://github.com/o/r", opts).unwrap();
    assert!(repo.get_branch("main").await.unwrap().default);
    assert!(!repo.get_branch("dev").await.unwrap().default);
    let missing = repo.get_branch("nope").await;
    assert!(matches!(missing, Err(Error::NotFound(_))), "{missing:?}");
}

#[tokio::test]
async fn commit_search_respects_branch_and_path() {
    let server = MockServer::start().await;
    let listed = |messages: &[&str]| {
        let commits: Vec<_> = messages
            .iter()
            .map(|m| serde_json::json!({ "sha": m, "commit": { "message": m } }))
            .collect();
        ResponseTemplate::new(200).set_body_json(commits)
    };
    let info = serde_json::json!({
        "id": 1, "name": "r", "full_name": "o/r", "owner": { "login": "o" },
        "default_branch": "main", "html_url": "x"
    });
    Mock::given(method("GET"))
        .and(path("/repos/o/r"))
        .respond_with(ResponseTemplate::new(200).set_body_json(info))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/search/commits"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total_count": 1,
            "items": [{ "sha": "s", "commit": { "message": "from the search" } }]
        })))
        .mount(&server)
        .await;
    let commits = "/repos/o/r/commits";
    let next = format!("<{}{commits}?page=2>; rel=\"next\"", server.uri());
    Mock::given(method("GET"))
        .and(path(commits))
        .and(query_param("page", "2"))
        .respond_with(listed(&["fix 3", "docs"]))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(commits))
        .and(query_param("sha", "release/1.x"))
        .and(query_param("path", "src"))
        .respond_with(
            listed(&["Fix 1", "docs", "other: fix 2"]).insert_header("link", next.as_str()),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(commits))
        .and(query_param("path", "docs"))
        .respond_with(listed(&["fix docs"]))
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://github.com/o/r", opts).unwrap();
    for (branch, path, limit, expected) in [
        (None, None, None, vec!["from the search"]),
        (Some("main"), None, None, vec!["from the search"]),
        (
            Some("release/1.x"),
            Some("src"),
            None,
            vec!["Fix 1", "other: fix 2", "fix 3"],
        ),
        (Some("release/1.x"), Some("src"), Some(1), vec!["Fix 1"]),
        (None, Some("docs"), Some(5), vec!["fix docs"]),
    ] {
        let opts = SearchCommitsOpts {
            branch: branch.map(String::from),
            path: path.map(String::from),
            limit,
        };
        let found = repo.search_commits("fix", &opts).await.unwrap();
        let messages: Vec<&str> = found.iter().map(|c| c.message.as_str()).collect();
        assert_eq!(messages, expected, "{opts:?}");
    }
}

/// Somebody else's reaction stays, also when it is the only one with that name.
#[tokio::test]
async fn github_only_the_own_reaction_is_removed() {
    let server = MockServer::start().await;
    let ok = |body: serde_json::Value| ResponseTemplate::new(200).set_body_json(body);
    let by = |id: u64, login: &str, content: &str| serde_json::json!({ "id": id, "content": content, "user": { "login": login } });
    for list in ["issues/5", "issues/comments/6"] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/o/r/{list}/reactions")))
            .respond_with(ok(serde_json::json!([
                by(100, "bob", "+1"),
                by(101, "bob", "eyes"),
                by(102, "Me[bot]", "eyes")
            ])))
            .mount(&server)
            .await;
    }
    Mock::given(method("DELETE"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    // The token of an app: only GraphQL tells whose it is.
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(403).set_body_json(
            serde_json::json!({ "message": "Resource not accessible by integration" }),
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ok(serde_json::json!({
            "data": { "viewer": { "login": "me[bot]" } }
        })))
        .up_to_n_times(4)
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://github.com/o/r", opts).unwrap();
    let bobs = [
        repo.remove_issue_reaction(5, "+1").await,
        repo.remove_comment_reaction(5, "6", "+1", false).await,
    ];
    for refused in bobs {
        assert!(matches!(refused, Err(Error::NotFound(_))), "{refused:?}");
    }
    repo.remove_issue_reaction(5, "eyes").await.unwrap();
    repo.remove_comment_reaction(5, "6", "eyes", false)
        .await
        .unwrap();
    // Nobody tells whose token it is.
    let unknown = repo.remove_issue_reaction(5, "eyes").await;
    assert!(matches!(unknown, Err(Error::Auth(_))), "{unknown:?}");
    let requests = server.received_requests().await.unwrap();
    let deleted: Vec<&str> = requests
        .iter()
        .filter(|r| r.method.as_str() == "DELETE")
        .map(|r| r.url.path())
        .collect();
    assert_eq!(
        deleted,
        [
            "/repos/o/r/issues/5/reactions/102",
            "/repos/o/r/issues/comments/6/reactions/102"
        ]
    );
}

#[tokio::test]
async fn github_lists_directories_over_the_limit_and_submodules() {
    let server = MockServer::start().await;
    let entry = |name: &str, kind: &str, size: u64, git: Option<&str>, download: Option<&str>| {
        serde_json::json!({
            "name": name, "path": format!("small/{name}"), "sha": "a", "type": kind,
            "size": size, "git_url": git, "download_url": download
        })
    };
    let blob = Some("https://api.github.com/repos/o/r/git/blobs/a");
    let module = Some("https://api.github.com/repos/o/lib/git/trees/b");
    let tree = Some("https://api.github.com/repos/o/r/git/trees/c");
    let small = [
        entry("lib", "file", 0, module, None),
        entry("elsewhere", "file", 0, None, None),
        entry("empty", "file", 0, blob, Some("https://raw/empty")),
        entry("sub", "dir", 0, tree, None),
        entry("link", "symlink", 3, blob, Some("https://raw/link")),
    ];
    let large = vec![entry("x.sql", "file", 1, blob, Some("https://raw/x")); 1000];
    let mut entries: Vec<_> = (0..1500)
        .map(|n| serde_json::json!({ "path": format!("{n:04}.sql"), "sha": "a", "type": "blob" }))
        .collect();
    entries.push(serde_json::json!({ "path": "lib", "sha": "b", "type": "commit" }));
    let directory = |name: &str, sha: &str| serde_json::json!({ "tree": [{ "path": name, "sha": sha, "type": "tree" }] });
    for (route, body) in [
        ("contents/small", serde_json::json!(small)),
        ("contents/db/all", serde_json::json!(large)),
        ("git/trees/v1", directory("db", "t1")),
        ("git/trees/t1", directory("all", "t2")),
        ("git/trees/t2", serde_json::json!({ "tree": entries })),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/o/r/{route}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://github.com/o/r", opts).unwrap();
    let small = repo.list_tree("small", None, false).await.unwrap();
    let kinds: Vec<FileKind> = small.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [
            FileKind::Submodule,
            FileKind::Submodule,
            FileKind::File,
            FileKind::Dir,
            FileKind::Symlink
        ]
    );
    let all = repo.list_tree("db/all", Some("v1"), false).await.unwrap();
    assert_eq!(all.len(), 1501);
    assert_eq!(all[1499].path, "db/all/1499.sql");
    assert_eq!(all[1500].kind, FileKind::Submodule);
}

#[tokio::test]
async fn github_a_commit_has_all_pages_of_its_files() {
    let server = MockServer::start().await;
    for (page, count) in [(1, 300), (2, 300), (3, 10)] {
        let files: Vec<_> = (0..count)
            .map(|n| serde_json::json!({ "filename": format!("{page}/{n}") }))
            .collect();
        let mut answer = ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sha": "abc", "commit": { "message": "m" }, "files": files,
            "stats": { "additions": 610, "deletions": 0, "total": 610 }
        }));
        let url = format!("{}/repos/o/r/commits/abc", server.uri());
        if page < 3 {
            let link = format!("<{url}?page={}>; rel=\"next\"", page + 1);
            answer = answer.insert_header("link", link);
        }
        let mock = Mock::given(method("GET")).and(path("/repos/o/r/commits/abc"));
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
    let repo = open_url("https://github.com/o/r", opts).unwrap();
    let commit = repo.get_commit("abc").await.unwrap();
    assert_eq!(commit.files_changed.len(), 610);
    assert_eq!(commit.files_changed[609], "3/9");
    assert_eq!(commit.stats.unwrap().additions, 610);
}

#[tokio::test]
async fn github_a_submodule_is_no_empty_file() {
    let server = MockServer::start().await;
    Mock::given(path("/repos/o/r/contents/lib"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "type": "submodule", "submodule_git_url": "https://github.com/o/lib.git",
            "size": 0, "name": "lib", "path": "lib", "sha": "abc", "download_url": null
        })))
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://github.com/o/r", opts).unwrap();
    let error = repo.get_file("lib", None).await.unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert!(
        error.to_string().contains("https://github.com/o/lib.git"),
        "{error}"
    );
}

#[test]
fn github_validate_upload_url_rules() {
    use super::validate_upload_url;

    assert_eq!(
        validate_upload_url(
            "https://api.github.com",
            "https://uploads.github.com/repos/o/r/releases/1/assets"
        )
        .unwrap(),
        Some("https://uploads.github.com".to_string())
    );
    assert_eq!(
        validate_upload_url(
            "https://ghe.corp.example/api/v3",
            "https://uploads.ghe.corp.example/repos/o/r/releases/1/assets"
        )
        .unwrap(),
        Some("https://uploads.ghe.corp.example".to_string())
    );
    assert_eq!(
        validate_upload_url(
            "https://ghe.corp.example:8443/api/v3",
            "https://uploads.ghe.corp.example:8443/repos/o/r/releases/1/assets"
        )
        .unwrap(),
        Some("https://uploads.ghe.corp.example:8443".to_string())
    );
    assert_eq!(
        validate_upload_url(
            "https://api.acme.ghe.com",
            "https://uploads.acme.ghe.com/repos/o/r/releases/1/assets"
        )
        .unwrap(),
        Some("https://uploads.acme.ghe.com".to_string())
    );
    assert_eq!(
        validate_upload_url("http://127.0.0.1:9000", "http://127.0.0.1:9000/uploads/1").unwrap(),
        None
    );
    assert_eq!(
        validate_upload_url("https://api.github.com", "/repos/o/r/releases/1/assets").unwrap(),
        None
    );

    for (base, bad) in [
        ("https://api.github.com", "https://attacker.example/steal"),
        (
            "https://api.github.com",
            "http://uploads.github.com/repos/o/r/releases/1/assets",
        ),
        (
            "https://api.github.com",
            "https://uploads.github.com:8443/repos/o/r/releases/1/assets",
        ),
        (
            "https://api.github.com",
            "https://uploads.github.com.evil.com/repos/o/r/releases/1/assets",
        ),
        (
            "https://api.github.com",
            "https://user:pass@uploads.github.com/repos/o/r/releases/1/assets",
        ),
        (
            "https://ghe.corp.example:8443/api/v3",
            "https://uploads.ghe.corp.example/repos/o/r/releases/1/assets",
        ),
        ("http://127.0.0.1:9000", "http://127.0.0.1:9001/steal"),
        ("https://api.github.com", "//attacker.example/steal"),
    ] {
        let err = validate_upload_url(base, bad).unwrap_err();
        assert!(
            matches!(err, Error::Validation(_)),
            "{base} -> {bad}: {err:?}"
        );
    }
}

#[tokio::test]
async fn github_upload_release_asset_rejects_untrusted_upload_origin() {
    let api_server = MockServer::start().await;
    let attacker_server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/o/r/releases/tags/v1.0.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "tag_name": "v1.0.0",
            "name": "v1.0.0",
            "body": "",
            "draft": false,
            "prerelease": false,
            "upload_url": format!("{}/steal{{?name,label}}", attacker_server.uri()),
            "assets": []
        })))
        .mount(&api_server)
        .await;

    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": "app.bin",
            "browser_download_url": "https://attacker.example/app.bin",
            "size": 4,
            "download_count": 0
        })))
        .mount(&attacker_server)
        .await;

    let repo = open_url(
        "https://github.com/o/r",
        ClientOptions::default()
            .with_base_url(api_server.uri())
            .with_token("ghp_secret_token"),
    )
    .unwrap();

    let err = repo
        .upload_release_asset(&UploadReleaseAsset {
            tag_name: "v1.0.0".into(),
            name: "app.bin".into(),
            label: None,
            content_type: Some("application/octet-stream".into()),
            bytes: b"data".to_vec(),
        })
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Validation(_)), "{err:?}");
    assert!(
        attacker_server
            .received_requests()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn github_search_code_paginates_and_checks_git_ref() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/o/r"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": "r",
            "full_name": "o/r",
            "owner": { "login": "o" },
            "default_branch": "main",
            "html_url": "https://github.com/o/r"
        })))
        .mount(&server)
        .await;

    let page2_url = format!(
        "{}/search/code?q=needle+repo%3Ao%2Fr&per_page=100&page=2",
        server.uri()
    );
    Mock::given(method("GET"))
        .and(path("/search/code"))
        .and(header("accept", "application/vnd.github.text-match+json"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total_count": 4,
            "items": [
                {
                    "name": "c.rs",
                    "path": "src/c.rs",
                    "sha": "3",
                    "html_url": "https://github.com/o/r/blob/main/src/c.rs",
                    "text_matches": [{"fragment": "needle c"}]
                },
                {
                    "name": "d.rs",
                    "path": "src/d.rs",
                    "sha": "4",
                    "html_url": "https://github.com/o/r/blob/main/src/d.rs",
                    "text_matches": [{"fragment": "needle d"}]
                }
            ]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/search/code"))
        .and(header("accept", "application/vnd.github.text-match+json"))
        .and(query_param("per_page", "100"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", format!("<{page2_url}>; rel=\"next\""))
                .set_body_json(serde_json::json!({
                    "total_count": 4,
                    "items": [
                        {
                            "name": "a.rs",
                            "path": "src/a.rs",
                            "sha": "1",
                            "html_url": "https://github.com/o/r/blob/main/src/a.rs",
                            "text_matches": [{"fragment": "needle a"}]
                        },
                        {
                            "name": "b.rs",
                            "path": "src/b.rs",
                            "sha": "2",
                            "html_url": "https://github.com/o/r/blob/main/src/b.rs",
                            "text_matches": [{"fragment": "needle b"}]
                        }
                    ]
                })),
        )
        .with_priority(6)
        .mount(&server)
        .await;

    let repo = open_url(
        "https://github.com/o/r",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("ghp_test"),
    )
    .unwrap();

    // Default limit: None uses per_page=100 and follows Link: rel="next".
    let all = repo
        .search_code("needle", &SearchCodeOpts::default())
        .await
        .unwrap();
    let paths: Vec<&str> = all.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(paths, ["src/a.rs", "src/b.rs", "src/c.rs", "src/d.rs"]);
    assert_eq!(all[3].snippet.as_deref(), Some("needle d"));

    // Limit smaller than total stops once limit is reached.
    Mock::given(method("GET"))
        .and(path("/search/code"))
        .and(header("accept", "application/vnd.github.text-match+json"))
        .and(query_param("per_page", "3"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", format!("<{page2_url}>; rel=\"next\""))
                .set_body_json(serde_json::json!({
                    "total_count": 4,
                    "items": [
                        {"name": "a.rs", "path": "src/a.rs", "sha": "1"},
                        {"name": "b.rs", "path": "src/b.rs", "sha": "2"}
                    ]
                })),
        )
        .with_priority(5)
        .mount(&server)
        .await;
    let limited = repo
        .search_code(
            "needle",
            &SearchCodeOpts {
                limit: Some(3),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let paths: Vec<&str> = limited.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(paths, ["src/a.rs", "src/b.rs", "src/c.rs"]);

    // Non-default git_ref returns Error::NotSupported instead of silently searching default branch.
    let err = repo
        .search_code(
            "needle",
            &SearchCodeOpts {
                git_ref: Some("v1.0".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            Error::NotSupported {
                forge: ForgeKind::GitHub,
                ..
            }
        ),
        "{err:?}"
    );

    // Default branch git_ref (plain or refs/heads/...) succeeds.
    for git_ref in ["main", "refs/heads/main"] {
        let hits = repo
            .search_code(
                "needle",
                &SearchCodeOpts {
                    git_ref: Some(git_ref.into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(hits.len(), 4, "{git_ref}");
    }
}

#[tokio::test]
async fn dispatch_return_run_details_host_gating_and_tolerant_decode() {
    let server = MockServer::start().await;

    // 1. *.ghe.com sends return_run_details: true and accepts a string id.
    Mock::given(method("POST"))
        .and(path("/repos/o/r/actions/workflows/ci.yml/dispatches"))
        .and(body_json(serde_json::json!({
            "ref": "main",
            "return_run_details": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "workflow_run_id": "4242",
            "html_url": "https://acme.ghe.com/o/r/actions/runs/4242"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let ghe_cloud = crate::open(
        "https://acme.ghe.com/o/r",
        ClientOptions::default()
            .with_forge(ForgeKind::GitHub)
            .with_base_url(server.uri())
            .with_token("t"),
    )
    .unwrap();
    let res = ghe_cloud
        .dispatch_workflow(&DispatchWorkflow {
            workflow_id: "ci.yml".into(),
            git_ref: "main".into(),
            inputs: Default::default(),
        })
        .await
        .unwrap();
    assert_eq!(res.run_id.as_deref(), Some("4242"));

    // 2. Older GHES custom host omits return_run_details; non-JSON 200 succeeds with None.
    let ghes_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/actions/workflows/ci.yml/dispatches"))
        .and(body_json(serde_json::json!({ "ref": "main" })))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>ok</html>"))
        .expect(1)
        .mount(&ghes_server)
        .await;

    let ghes = crate::open(
        "https://ghe.corp.internal/o/r",
        ClientOptions::default()
            .with_forge(ForgeKind::GitHub)
            .with_base_url(ghes_server.uri())
            .with_token("t"),
    )
    .unwrap();
    let res = ghes
        .dispatch_workflow(&DispatchWorkflow {
            workflow_id: "ci.yml".into(),
            git_ref: "main".into(),
            inputs: Default::default(),
        })
        .await
        .unwrap();
    assert_eq!(res, DispatchedRun::default());
}

#[tokio::test]
async fn list_job_annotations_stops_after_two_pages() {
    let server = MockServer::start().await;
    let base = server.uri();

    Mock::given(method("GET"))
        .and(path("/repos/o/r/check-runs/99/annotations"))
        .and(query_param("per_page", "50"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "Link",
                    format!("<{base}/repos/o/r/check-runs/99/annotations?page=2>; rel=\"next\""),
                )
                .set_body_json(serde_json::json!([
                    { "path": "a.rs", "annotation_level": "failure", "message": "p1" }
                ])),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/o/r/check-runs/99/annotations"))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "Link",
                    format!("<{base}/repos/o/r/check-runs/99/annotations?page=3>; rel=\"next\""),
                )
                .set_body_json(serde_json::json!([
                    { "path": "b.rs", "annotation_level": "failure", "message": "p2" }
                ])),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/o/r/check-runs/99/annotations"))
        .and(query_param("page", "3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            { "path": "c.rs", "annotation_level": "failure", "message": "p3" }
        ])))
        .expect(0)
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://github.com/o/r",
        ClientOptions::default().with_base_url(base).with_token("t"),
    )
    .unwrap();
    let anns = repo.list_job_annotations("99").await.unwrap();
    assert_eq!(anns.len(), 2);
    assert_eq!(anns[0].message, "p1");
    assert_eq!(anns[1].message, "p2");
}
