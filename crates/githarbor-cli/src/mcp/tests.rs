use super::*;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn mcp_caches_repository_and_reuses_etag_across_calls() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ETag", "\"v1\"")
                .set_body_json(serde_json::json!({
                    "name": "githarbor",
                    "full_name": "phil65/githarbor",
                    "owner": {"login": "phil65"},
                    "default_branch": "main",
                    "stargazers_count": 50,
                    "html_url": "https://github.com/phil65/githarbor"
                })),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;

    // Second call MUST send If-None-Match: "v1" from the cached Repository's ETag cache!
    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor"))
        .and(header("if-none-match", "\"v1\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;

    let mcp = GitHarborMcp::new(
        Some("https://github.com/phil65/githarbor".into()),
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_cli_credentials(false),
    );

    let first = mcp
        .get_repo_info(Parameters(RepoParam { repo: None }))
        .await
        .unwrap();
    let second = mcp
        .get_repo_info(Parameters(RepoParam { repo: None }))
        .await
        .unwrap();

    assert_eq!(first, second);
    assert!(first.contains("\"stars\": 50"));
}

#[tokio::test]
async fn mcp_truncates_large_pr_diff_and_tree_entries() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/pulls/9"))
        .respond_with(ResponseTemplate::new(200).set_body_string("a".repeat(200)))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/contents"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"path": "a.rs", "name": "a.rs", "type": "file", "sha": "1"},
            {"path": "b.rs", "name": "b.rs", "type": "file", "sha": "2"},
            {"path": "c.rs", "name": "c.rs", "type": "file", "sha": "3"}
        ])))
        .mount(&server)
        .await;

    let mcp = GitHarborMcp::new(
        Some("https://github.com/phil65/githarbor".into()),
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_cli_credentials(false),
    );

    let diff = mcp
        .get_pr_diff(Parameters(PrDiffParam {
            repo: None,
            number: 9,
            max_bytes: Some(50),
        }))
        .await
        .unwrap();
    assert!(diff.starts_with(&"a".repeat(50)));
    assert!(diff.contains("[truncated: showed 50 of 200 bytes"));

    let tree_json = mcp
        .list_tree(Parameters(ListTreeParam {
            repo: None,
            path: None,
            git_ref: None,
            recursive: Some(false),
            limit: Some(2),
        }))
        .await
        .unwrap();
    let entries: Vec<serde_json::Value> = serde_json::from_str(&tree_json).unwrap();
    assert_eq!(entries.len(), 2);
}

#[tokio::test]
async fn mcp_search_and_upload_asset_tools_work() {
    let server = MockServer::start().await;
    let upload_url = format!("{}/uploads/releases/1/assets{{?name,label}}", server.uri());

    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "items": [{"number": 3, "title": "MCP issue", "body": "", "state": "open"}]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/releases/tags/v0.2.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "upload_url": upload_url,
            "tag_name": "v0.2.0",
            "draft": false,
            "prerelease": false
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/uploads/releases/1/assets"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "mcp.txt",
            "browser_download_url": "https://github.com/phil65/githarbor/releases/download/v0.2.0/mcp.txt",
            "size": 3,
            "download_count": 0
        })))
        .mount(&server)
        .await;

    let mcp = GitHarborMcp::new(
        Some("https://github.com/phil65/githarbor".into()),
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_cli_credentials(false),
    );

    let issues_json = mcp
        .search_issues(Parameters(SearchIssuesParam {
            repo: None,
            query: "MCP".into(),
            state: Some("open".into()),
            labels: None,
            limit: Some(5),
        }))
        .await
        .unwrap();
    assert!(issues_json.contains("MCP issue"));

    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("mcp.txt");
    std::fs::write(&file, b"abc").unwrap();

    let asset_json = mcp
        .upload_release_asset(Parameters(UploadReleaseAssetParam {
            repo: None,
            tag_name: "v0.2.0".into(),
            file_path: file.to_string_lossy().into_owned(),
            name: None,
            label: None,
            content_type: None,
        }))
        .await
        .unwrap();
    assert!(asset_json.contains("\"name\": \"mcp.txt\""));
}

#[tokio::test]
async fn mcp_composite_pr_context_and_triage_ci_work() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/pulls/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 5,
            "title": "Agent ergonomics",
            "body": "Composite view",
            "state": "open",
            "draft": false,
            "head": { "ref": "feat/composite" },
            "base": { "ref": "main" }
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(
            "/repos/phil65/githarbor/commits/feat%2Fcomposite/status",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sha": "deadbeef",
            "state": "failure",
            "statuses": [{ "context": "ci", "state": "failure" }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(
            "/repos/phil65/githarbor/commits/feat%2Fcomposite/check-runs",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total_count": 0,
            "check_runs": []
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/pulls/5/files"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "filename": "src/composite.rs",
                "status": "added",
                "additions": 200,
                "deletions": 0
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "repository": { "pullRequest": { "reviewThreads": { "nodes": [] }}}}
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/pulls/5"))
        .and(header("accept", "application/vnd.github.v3.diff"))
        .respond_with(ResponseTemplate::new(200).set_body_string("+pub fn hi() {}\n"))
        .with_priority(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/runs/77"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 77,
            "workflow_id": 1,
            "name": "CI",
            "status": "completed",
            "conclusion": "failure"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/runs/77/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jobs": [{
                "id": 88,
                "run_id": 77,
                "name": "clippy",
                "status": "completed",
                "conclusion": "failure",
                "steps": [{ "name": "cargo clippy", "status": "completed", "conclusion": "failure", "number": 1 }]
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/jobs/88/logs"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string("\x1b[31merror: unused import\x1b[0m\n"),
        )
        .mount(&server)
        .await;

    let mcp = GitHarborMcp::new(
        Some("https://github.com/phil65/githarbor".into()),
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("ghp_mcp")
            .with_cli_credentials(false),
    );

    let ctx_json = mcp
        .get_pr_context(Parameters(GetPrContextParam {
            repo: None,
            number: 5,
            include_diff: Some(true),
            max_diff_bytes: Some(1024),
            unresolved_threads_only: Some(true),
        }))
        .await
        .unwrap();
    let ctx: serde_json::Value = serde_json::from_str(&ctx_json).unwrap();
    assert_eq!(ctx["pr"]["number"], 5);
    assert_eq!(ctx["files"].as_array().unwrap().len(), 1);
    assert_eq!(ctx["diff"], "+pub fn hi() {}\n");

    let triage_json = mcp
        .triage_ci(Parameters(TriageCiParam {
            repo: None,
            run_id: Some("77".into()),
            branch: None,
            max_failed_jobs: Some(3),
            max_log_bytes_per_job: Some(4096),
            max_log_lines_per_job: Some(50),
            strip_ansi: Some(true),
        }))
        .await
        .unwrap();
    let triage: serde_json::Value = serde_json::from_str(&triage_json).unwrap();
    assert_eq!(triage["failed_job_count"], 1);
    assert_eq!(triage["failed_jobs"][0]["failed_steps"][0], "cargo clippy");
    assert_eq!(
        triage["failed_jobs"][0]["log_tail"],
        "error: unused import\n"
    );
}
