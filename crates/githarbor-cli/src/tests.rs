use super::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn cli_info_parses_and_executes_against_mock() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": "githarbor",
            "full_name": "phil65/githarbor",
            "owner": {"login": "phil65"},
            "default_branch": "main",
            "stars_count": 10,
            "html_url": "https://github.com/phil65/githarbor"
        })))
        .mount(&server)
        .await;

    let cli = Cli::try_parse_from([
        "githarbor",
        "--json",
        "--base-url",
        &server.uri(),
        "info",
        "https://github.com/phil65/githarbor",
    ])
    .unwrap();
    run(cli).await.unwrap();
}

#[tokio::test]
async fn cli_search_and_upload_asset_work_against_mock() {
    let server = MockServer::start().await;
    let upload_url = format!(
        "{}/uploads/repos/phil65/githarbor/releases/5/assets{{?name,label}}",
        server.uri()
    );

    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "items": [{
                "number": 7,
                "title": "CLI issue hit",
                "body": "",
                "state": "open"
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/search/code"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "items": [{
                "name": "lib.rs",
                "path": "src/lib.rs",
                "sha": "abc",
                "text_matches": [{"fragment": "pub fn open"}]
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/releases/tags/v0.2.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 5,
            "upload_url": upload_url,
            "tag_name": "v0.2.0",
            "draft": false,
            "prerelease": false
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/uploads/repos/phil65/githarbor/releases/5/assets"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "artifact.txt",
            "browser_download_url": "https://github.com/phil65/githarbor/releases/download/v0.2.0/artifact.txt",
            "size": 4,
            "download_count": 0
        })))
        .mount(&server)
        .await;

    let cli_issues = Cli::try_parse_from([
        "githarbor",
        "--no-cli-credentials",
        "--base-url",
        &server.uri(),
        "search-issues",
        "CLI",
        "--repo",
        "https://github.com/phil65/githarbor",
    ])
    .unwrap();
    run(cli_issues).await.unwrap();

    let cli_code = Cli::try_parse_from([
        "githarbor",
        "--base-url",
        &server.uri(),
        "search-code",
        "open",
        "--repo",
        "https://github.com/phil65/githarbor",
    ])
    .unwrap();
    run(cli_code).await.unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let asset_file = tmp.path().join("artifact.txt");
    std::fs::write(&asset_file, b"test").unwrap();

    let cli_upload = Cli::try_parse_from([
        "githarbor",
        "--base-url",
        &server.uri(),
        "upload-asset",
        "v0.2.0",
        asset_file.to_str().unwrap(),
        "--repo",
        "https://github.com/phil65/githarbor",
    ])
    .unwrap();
    run(cli_upload).await.unwrap();
}

#[tokio::test]
async fn cli_workflows_labels_and_milestones_work_against_mock() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "workflow_runs": [{
                "id": 501,
                "workflow_id": 10,
                "name": "CI",
                "status": "completed",
                "conclusion": "failure",
                "head_branch": "main"
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/runs/501/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jobs": [{
                "id": 9001,
                "run_id": 501,
                "name": "test",
                "status": "completed",
                "conclusion": "failure",
                "steps": []
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/jobs/9001/logs"))
        .respond_with(ResponseTemplate::new(200).set_body_string("test failed\n"))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"name": "bug", "color": "d73a4a", "description": "Broken"}
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/milestones"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"number": 1, "title": "v0.3.0", "description": "", "state": "open"}
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/issues/12/reactions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"id": 77, "content": "+1", "user": {"login": "phil65"}}
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/issues/12/reactions"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 88,
            "content": "rocket",
            "user": {"login": "phil65"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/repos/phil65/githarbor/issues/12/reactions/88"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let uri = server.uri();
    for args in [
        vec!["workflow-runs", "https://github.com/phil65/githarbor"],
        vec![
            "workflow-jobs",
            "501",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "job-logs",
            "9001",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec!["labels", "https://github.com/phil65/githarbor"],
        vec!["milestones", "https://github.com/phil65/githarbor"],
        vec![
            "reactions",
            "12",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "react",
            "12",
            "rocket",
            "--pr",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "unreact",
            "12",
            "88",
            "--pr",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
    ] {
        let mut full = vec![
            "githarbor",
            "--no-cli-credentials",
            "--json",
            "--base-url",
            &uri,
        ];
        full.extend(args);
        let cli = Cli::try_parse_from(full).unwrap();
        run(cli).await.unwrap();
    }
}

#[tokio::test]
async fn cli_parity_comment_threads_watch_run_and_completions() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/issues"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "number": 42,
            "title": "New bug",
            "body": "details",
            "state": "open"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/releases"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "tag_name": "v0.4.0",
            "name": "v0.4.0",
            "body": "notes",
            "draft": false,
            "prerelease": false
        })))
        .mount(&server)
        .await;

    Mock::given(method("PATCH"))
        .and(path("/repos/phil65/githarbor/issues/comments/500"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 500,
            "body": "edited",
            "user": { "login": "phil65" },
            "created_at": "2026-01-01T00:00:00Z"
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
            {"id": 91, "content": "+1", "user": {"login": "phil65"}}
        ])))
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
                                "id": "PRRT_1",
                                "isResolved": false,
                                "isOutdated": false,
                                "path": "src/lib.rs",
                                "line": 10,
                                "comments": { "nodes": [] }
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
            "resolveReviewThread",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "resolveReviewThread": { "thread": { "isResolved": true } } }
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/runs/501"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 501,
            "workflow_id": 10,
            "name": "CI",
            "status": "completed",
            "conclusion": "success"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/runs/501/artifacts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "artifacts": [{
                "id": 777,
                "name": "build-linux",
                "size_in_bytes": 6,
                "expired": false
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/artifacts/777/zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"zipbin"))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let dl_dest = tmp.path().join("artifact.zip");
    let dl_dest_str = dl_dest.to_str().unwrap().to_string();

    let uri = server.uri();
    for args in [
        vec![
            "create-issue",
            "New bug",
            "--body",
            "details",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "create-release",
            "v0.4.0",
            "--name",
            "v0.4.0",
            "--body",
            "notes",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "edit-comment",
            "42",
            "500",
            "edited",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "delete-comment",
            "42",
            "500",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "comment-reactions",
            "42",
            "500",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "pr-threads",
            "7",
            "--unresolved-only",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "resolve-thread",
            "7",
            "PRRT_1",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "watch-run",
            "501",
            "--interval",
            "1",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "workflow-artifacts",
            "501",
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec![
            "download-artifact",
            "777",
            &dl_dest_str,
            "--repo",
            "https://github.com/phil65/githarbor",
        ],
        vec!["completions", "bash"],
    ] {
        let mut full = vec![
            "githarbor",
            "--no-cli-credentials",
            "--json",
            "--base-url",
            &uri,
        ];
        full.extend(args);
        let cli = Cli::try_parse_from(full).unwrap();
        run(cli).await.unwrap();
    }
    assert_eq!(std::fs::read(&dl_dest).unwrap(), b"zipbin");
}

#[tokio::test]
async fn cli_merge_and_review_take_the_expected_head() {
    let server = MockServer::start().await;
    let head = "0123456789abcdef0123456789abcdef01234567";
    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 7, "title": "T", "state": "open",
            "head": { "ref": "feat", "sha": head }, "base": { "ref": "main" }
        })))
        .mount(&server)
        .await;
    let sha = wiremock::matchers::body_partial_json;
    Mock::given(method("PUT"))
        .and(path("/repos/phil65/githarbor/pulls/7/merge"))
        .and(sha(serde_json::json!({ "sha": head })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/pulls/7/reviews"))
        .and(sha(serde_json::json!({ "commit_id": head })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": 1 })))
        .expect(1)
        .mount(&server)
        .await;
    let uri = server.uri();
    let run = async |command: &[&str], expected: &str| {
        let common = [
            "--repo",
            "https://github.com/phil65/githarbor",
            "--base-url",
            &uri,
            "--no-cli-credentials",
            "--expected-head-sha",
            expected,
        ];
        let args = ["githarbor"].iter().chain(command).chain(&common);
        crate::run(Cli::parse_from(args)).await
    };
    for command in [&["merge-pr", "7"][..], &["review-pr", "7", "approve"]] {
        run(command, &head[..8]).await.unwrap();
        let error = run(command, "fedcba98").await.unwrap_err();
        assert!(error.to_string().contains(head), "{error}");
        assert_eq!(crate::exit_code(error.as_ref()), 3);
        let error = run(command, "main").await.unwrap_err();
        assert_eq!(crate::exit_code(error.as_ref()), 1);
    }
}

#[tokio::test]
async fn cli_review_reads_line_comments_from_a_file() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 7, "title": "T", "state": "open",
            "head": { "ref": "feat", "sha": "abc" }, "base": { "ref": "main" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/pulls/7/reviews"))
        .and(wiremock::matchers::body_json(serde_json::json!({
            "event": "COMMENT", "body": "", "commit_id": "abc",
            "comments": [{ "path": "a.rs", "line": 3, "side": "RIGHT", "body": "x" }]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": 1 })))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("comments.json");
    let uri = server.uri();
    let review = async || {
        let args = [
            "githarbor",
            "review-pr",
            "7",
            "comment",
            "--repo",
            "https://github.com/phil65/githarbor",
            "--base-url",
            &uri,
            "--no-cli-credentials",
            "--comments",
            file.to_str().unwrap(),
        ];
        crate::run(Cli::parse_from(args)).await
    };
    let error = review().await.unwrap_err().to_string();
    assert!(error.contains("cannot read"), "{error}");
    std::fs::write(&file, r#"[{"path": "a.rs", "line": 3, "body": "x"}]"#).unwrap();
    review().await.unwrap();
    std::fs::write(&file, r#"[{"path": "a.rs", "body": "x"}]"#).unwrap();
    let error = review().await.unwrap_err().to_string();
    assert!(error.contains("invalid line comments"), "{error}");
}
