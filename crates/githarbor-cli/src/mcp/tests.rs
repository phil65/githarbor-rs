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

#[test]
fn mcp_annotations_read_only_and_toolsets_filter_accurately() {
    let full = GitHarborMcp::new(None, ClientOptions::default());
    let all_tools = full.registered_tools();
    assert!(
        all_tools.len() >= 75,
        "expected ~80 tools, got {}",
        all_tools.len()
    );

    // Every single tool MUST declare explicit ToolAnnotations with read_only_hint set.
    for tool in &all_tools {
        let ann = tool
            .annotations
            .as_ref()
            .unwrap_or_else(|| panic!("tool '{}' missing annotations", tool.name));
        assert!(
            ann.read_only_hint.is_some(),
            "tool '{}' missing read_only_hint",
            tool.name
        );
    }

    // Spot-check destructive hints on dangerous mutations.
    let merge = all_tools
        .iter()
        .find(|t| t.name == "merge_pull_request")
        .unwrap();
    assert_eq!(
        merge.annotations.as_ref().unwrap().destructive_hint,
        Some(true)
    );
    assert_eq!(
        merge.annotations.as_ref().unwrap().read_only_hint,
        Some(false)
    );

    // Capabilities must advertise tools, resources, and prompts.
    let info = full.get_info();
    assert!(info.capabilities.tools.is_some());
    assert!(info.capabilities.resources.is_some());
    assert!(info.capabilities.prompts.is_some());

    // --read-only strips every mutation & destructive tool.
    let ro = GitHarborMcp::new_with_config(
        None,
        ClientOptions::default(),
        McpConfig {
            read_only: true,
            toolset: McpToolset::Full,
        },
    );
    let ro_tools = ro.registered_tools();
    assert!(!ro_tools.is_empty());
    assert!(ro_tools.len() < all_tools.len());
    for tool in &ro_tools {
        assert_eq!(
            tool.annotations.as_ref().and_then(|a| a.read_only_hint),
            Some(true),
            "non-read-only tool '{}' leaked into --read-only mode",
            tool.name
        );
    }
    assert!(!ro_tools.iter().any(|t| t.name == "merge_pull_request"));
    assert!(!ro_tools.iter().any(|t| t.name == "request_json"));
    assert!(ro_tools.iter().any(|t| t.name == "get_pr_context"));
    assert!(ro_tools.iter().any(|t| t.name == "watch_workflow_run"));

    // --toolset ci + --read-only keeps only read-only CI tools.
    let ci_ro = GitHarborMcp::new_with_config(
        None,
        ClientOptions::default(),
        McpConfig {
            read_only: true,
            toolset: McpToolset::Ci,
        },
    );
    let ci_tools = ci_ro.registered_tools();
    let ci_names: Vec<&str> = ci_tools.iter().map(|t| t.name.as_ref()).collect();
    assert!(ci_names.contains(&"triage_ci"));
    assert!(ci_names.contains(&"watch_workflow_run"));
    assert!(!ci_names.contains(&"dispatch_workflow"));
    assert!(!ci_names.contains(&"cancel_workflow_run"));
    assert!(!ci_names.contains(&"create_issue"));
}

#[tokio::test]
async fn mcp_resources_prompts_watch_and_new_tools_work() {
    use rmcp::model::{GetPromptRequestParams, ResourceContents};

    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": "githarbor",
            "full_name": "phil65/githarbor",
            "owner": { "login": "phil65" },
            "default_branch": "main",
            "html_url": "https://github.com/phil65/githarbor"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/contents/README.md"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "path": "README.md",
            "sha": "abc",
            "size": 5,
            "content": "aGVsbG8="
        })))
        .mount(&server)
        .await;

    // watch_workflow_run: first poll returns in_progress, second poll returns completed/failure
    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/runs/77"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 77,
            "workflow_id": 1,
            "name": "CI",
            "status": "in_progress",
            "conclusion": null
        })))
        .up_to_n_times(1)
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
                "name": "test",
                "status": "completed",
                "conclusion": "failure",
                "steps": [{ "name": "cargo test", "status": "completed", "conclusion": "failure", "number": 1 }]
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/actions/jobs/88/logs"))
        .respond_with(ResponseTemplate::new(200).set_body_string("test failed!\n"))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/phil65/githarbor/issues/1/comments"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 501,
            "body": "hello issue",
            "user": { "login": "phil65" },
            "created_at": "2026-01-01T00:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/users/phil65/repos"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "name": "githarbor",
                "full_name": "phil65/githarbor",
                "owner": { "login": "phil65" },
                "default_branch": "main",
                "html_url": "https://github.com/phil65/githarbor"
            }])),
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

    // Static resources + templates + URI reads
    assert_eq!(resources::list_static_resources().resources.len(), 3);
    assert_eq!(resources::list_templates().resource_templates.len(), 4);

    let info_res = resources::read_uri(&mcp, "githarbor://repo/info")
        .await
        .unwrap();
    match &info_res.contents[0] {
        ResourceContents::TextResourceContents {
            text, mime_type, ..
        } => {
            assert_eq!(mime_type.as_deref(), Some("application/json"));
            assert!(text.contains("phil65/githarbor"));
        }
        _ => panic!("expected text resource"),
    }

    let file_res = resources::read_uri(&mcp, "githarbor://file/main/README.md")
        .await
        .unwrap();
    match &file_res.contents[0] {
        ResourceContents::TextResourceContents { text, .. } => assert_eq!(text, "hello"),
        _ => panic!("expected text resource"),
    }

    assert!(
        resources::read_uri(&mcp, "githarbor://unknown/foo")
            .await
            .is_err()
    );

    // watch_workflow_run polls until terminal (in_progress -> completed/failure) and auto-attaches CiTriage
    let watch_json = mcp
        .watch_workflow_run_inner(
            WatchWorkflowRunParam {
                repo: None,
                run_id: Some("77".into()),
                branch: None,
                interval_secs: Some(1),
                timeout_secs: Some(10),
                include_triage: Some(true),
            },
            None,
        )
        .await
        .unwrap();
    let watched: serde_json::Value = serde_json::from_str(&watch_json).unwrap();
    assert_eq!(watched["failed"], true);
    assert_eq!(watched["polls"], 2);
    assert_eq!(
        watched["triage"]["failed_jobs"][0]["log_tail"],
        "test failed!\n"
    );

    // Prompts
    assert_eq!(prompts::list_all_prompts().prompts.len(), 4);
    let mut args = serde_json::Map::new();
    args.insert("run_id".into(), serde_json::Value::String("77".into()));
    let prompt = prompts::render_prompt(
        &mcp,
        GetPromptRequestParams::new("fix-ci").with_arguments(args),
    )
    .await
    .unwrap();
    assert_eq!(prompt.messages.len(), 1);

    // New tools: add_issue_comment & list_owner_repositories
    let cmt = mcp
        .add_issue_comment(Parameters(CommentParam {
            repo: None,
            number: 1,
            body: "hello issue".into(),
        }))
        .await
        .unwrap();
    assert!(cmt.contains("hello issue"));

    let repos = mcp
        .list_owner_repositories(Parameters(ListOwnerReposParam {
            owner_url: "https://github.com/phil65".into(),
            limit: Some(5),
        }))
        .await
        .unwrap();
    assert!(repos.contains("phil65/githarbor"));
}

#[tokio::test]
async fn mcp_scopes_explicit_token_and_decodes_file_resources() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/contents/src/lib.rs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "path": "src/lib.rs",
            "sha": "111",
            "size": 5,
            "encoding": "base64",
            "content": "aGVsbG8="
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/phil65/githarbor/contents/logo.bin"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "path": "logo.bin",
            "sha": "222",
            "size": 3,
            "encoding": "base64",
            "content": "/+8A"
        })))
        .mount(&server)
        .await;

    // 1. Token scoping strips explicit --token when target host differs from default_repo host.
    let scoped_mcp = GitHarborMcp::new(
        Some("https://github.com/phil65/githarbor".into()),
        ClientOptions::default()
            .with_token("ghp_topsecret")
            .with_cli_credentials(false),
    );
    assert!(
        scoped_mcp
            .opts_for_target("https://github.com/other/repo")
            .token
            .is_some()
    );
    assert!(
        scoped_mcp
            .opts_for_target("https://gitlab.attacker.example/a/b")
            .token
            .is_none()
    );

    // 2. Resource percent-decoding and binary blob response.
    let mcp = GitHarborMcp::new(
        Some("https://github.com/phil65/githarbor".into()),
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_cli_credentials(false),
    );
    let text_res = resources::read_uri(&mcp, "githarbor://file/feat%2Ftest/src%2Flib.rs")
        .await
        .unwrap();
    assert!(matches!(
        &text_res.contents[0],
        rmcp::model::ResourceContents::TextResourceContents { text, .. } if text == "hello"
    ));

    let bin_res = resources::read_uri(&mcp, "githarbor://file/main/logo.bin")
        .await
        .unwrap();
    assert!(matches!(
        &bin_res.contents[0],
        rmcp::model::ResourceContents::BlobResourceContents { blob, .. } if blob == "/+8A"
    ));

    // 3. request_json rejects absolute URLs and surfaces tool failures as `isError: true`
    //    `CallToolResult`s (not JSON-RPC protocol errors).
    let res = mcp
        .request_json(Parameters(RawRequestParam {
            repo: None,
            method: "GET".into(),
            path: "https://attacker.example/steal".into(),
            body: None,
        }))
        .await;
    let err = res.as_ref().unwrap_err();
    assert!(err.message().contains("relative API path"));

    use rmcp::handler::server::tool::IntoCallToolResult as _;
    let wire = res
        .into_call_tool_result()
        .expect("must not be a JSON-RPC protocol error");
    match wire {
        rmcp::model::CallToolResponse::Complete(call_res) => {
            assert_eq!(call_res.is_error, Some(true));
        }
        other => panic!("expected CallToolResponse::Complete, got {other:?}"),
    }

    // 4. Forge API errors (e.g. 404 Not Found) also map to `CallToolResult { isError: true }`.
    let not_found_res = mcp
        .get_issue(Parameters(NumberParam {
            repo: None,
            number: 999_999,
        }))
        .await;
    assert!(not_found_res.is_err());
    let nf_wire = not_found_res
        .into_call_tool_result()
        .expect("404 tool failure must not be a JSON-RPC protocol error");
    match nf_wire {
        rmcp::model::CallToolResponse::Complete(call_res) => {
            assert_eq!(call_res.is_error, Some(true));
        }
        other => panic!("expected CallToolResponse::Complete, got {other:?}"),
    }
}
