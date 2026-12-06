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
