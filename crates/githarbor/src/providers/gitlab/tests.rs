use super::*;
use crate::open_url;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn gitlab_nested_subgroup_info_languages_and_mrs() {
    let server = MockServer::start().await;
    let pid = "org%2Fsub%2Fapp";

    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}")))
        .and(header("PRIVATE-TOKEN", "glpat-test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": "app",
            "path_with_namespace": "org/sub/app",
            "namespace": {"full_path": "org/sub"},
            "default_branch": "main",
            "visibility": "public",
            "star_count": 12,
            "forks_count": 2,
            "open_issues_count": 1,
            "web_url": "https://gitlab.com/org/sub/app"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}/languages")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"Rust": 82.5, "Python": 17.5})),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}/merge_requests")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "iid": 9,
                "title": "Add Rust core",
                "description": "Nice",
                "state": "opened",
                "draft": false,
                "source_branch": "feat/rust",
                "target_branch": "main",
                "merge_status": "can_be_merged",
                "web_url": "https://gitlab.com/org/sub/app/-/merge_requests/9"
            }
        ])))
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("glpat-test");
    let repo = open_url("https://gitlab.com/org/sub/app", opts).unwrap();

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.owner, "org/sub");
    assert_eq!(info.edit_base_uri, "-/edit/main/");

    let langs = repo.get_languages().await.unwrap();
    assert_eq!(langs.unit, LanguageUnit::Percent);
    assert_eq!(langs.languages.get("Rust"), Some(&82.5));

    let prs = repo
        .list_pull_requests(&ListPullRequestsOpts::default())
        .await
        .unwrap();
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[0].number, 9);
    assert_eq!(prs[0].mergeable, Some(true));
}

#[tokio::test]
async fn gitlab_upload_release_asset_and_search() {
    use wiremock::matchers::query_param;

    let server = MockServer::start().await;
    let pid = "org%2Fsub%2Fapp";

    Mock::given(method("POST"))
        .and(path(format!("/projects/{pid}/uploads")))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "alt": "app.zip",
            "url": "/uploads/abc/app.zip",
            "full_path": "/org/sub/app/uploads/abc/app.zip"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(format!(
            "/projects/{pid}/releases/v0.2.0/assets/links"
        )))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "app.zip",
            "url": "https://gitlab.com/org/sub/app/uploads/abc/app.zip",
            "direct_asset_url": "https://gitlab.com/org/sub/app/-/releases/v0.2.0/downloads/app.zip"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}/issues")))
        .and(query_param("search", "crash"))
        .and(query_param("state", "opened"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "iid": 4,
                "title": "Crash on startup",
                "description": "stack trace",
                "state": "opened",
                "labels": ["bug"]
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}/search")))
        .and(query_param("scope", "blobs"))
        .and(query_param("search", "fn main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "basename": "main.rs",
                "data": "fn main() {}",
                "path": "src/main.rs",
                "id": "sha1",
                "ref": "main",
                "startline": 12
            },
            {
                "basename": "README.md",
                "data": "fn main example",
                "path": "docs/README.md",
                "id": "sha2",
                "ref": "main",
                "startline": 3
            }
        ])))
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("glpat-test");
    let repo = open_url("https://gitlab.com/org/sub/app", opts).unwrap();
    assert!(repo.capabilities().code_search);

    let asset = repo
        .upload_release_asset(&UploadReleaseAsset {
            tag_name: "v0.2.0".into(),
            name: "app.zip".into(),
            label: None,
            content_type: Some("application/zip".into()),
            bytes: b"PK\x03\x04".to_vec(),
        })
        .await
        .unwrap();
    assert_eq!(asset.name, "app.zip");
    assert_eq!(asset.size, 4);
    assert!(asset.url.ends_with("/downloads/app.zip"));

    let issues = repo
        .search_issues(
            "crash",
            &SearchIssuesOpts {
                state: Some(IssueStateFilter::Open),
                labels: vec![],
                limit: Some(10),
            },
        )
        .await
        .unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].number, 4);

    let hits = repo
        .search_code(
            "fn main",
            &SearchCodeOpts {
                git_ref: Some("main".into()),
                path: Some("src".into()),
                extension: Some("rs".into()),
                limit: Some(10),
            },
        )
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "src/main.rs");
    assert_eq!(hits[0].line, Some(12));
    assert_eq!(
        hits[0].url.as_deref(),
        Some("https://gitlab.com/org/sub/app/-/blob/main/src/main.rs#L12")
    );
}

#[tokio::test]
async fn gitlab_ci_loop_and_labels_milestones() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v4/projects/org%2Fsub%2Fapp/pipelines"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "id": 501,
                "status": "failed",
                "ref": "main",
                "sha": "deadbeef"
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v4/projects/org%2Fsub%2Fapp/pipelines/501/jobs"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "id": 9001,
                "name": "cargo-test",
                "status": "failed",
                "runner": {"description": "shared-linux"}
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v4/projects/org%2Fsub%2Fapp/jobs/9001/trace"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string("error[E0308]: mismatched types\n"),
        )
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/api/v4/projects/org%2Fsub%2Fapp/pipeline"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 502,
            "web_url": "https://gitlab.com/org/sub/app/-/pipelines/502"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v4/projects/org%2Fsub%2Fapp/pipelines/501"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "id": 501, "status": "failed" })),
        )
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/api/v4/projects/org%2Fsub%2Fapp/pipelines/501/retry"))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(
            "/api/v4/projects/org%2Fsub%2Fapp/pipelines/501/cancel",
        ))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/api/v4/projects/org%2Fsub%2Fapp/labels"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "bug",
            "color": "#ff0000"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v4/projects/org%2Fsub%2Fapp/milestones"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "iid": 2,
                "title": "Sprint 2",
                "state": "active",
                "due_date": "2026-12-31"
            }])),
        )
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://gitlab.com/org/sub/app",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v4", server.uri()))
            .with_token("gltok"),
    )
    .unwrap();

    let runs = repo
        .list_workflow_runs(&ListWorkflowRunsOpts::default())
        .await
        .unwrap();
    assert_eq!(runs[0].id, "501");

    let jobs = repo.list_workflow_jobs("501").await.unwrap();
    assert_eq!(jobs[0].runner_name.as_deref(), Some("shared-linux"));

    let trace = repo.get_job_logs("9001").await.unwrap();
    assert!(trace.contains("E0308"));

    let dispatched = repo
        .dispatch_workflow(&DispatchWorkflow {
            workflow_id: "default".into(),
            git_ref: "main".into(),
            inputs: BTreeMap::new(),
        })
        .await
        .unwrap();
    assert_eq!(dispatched.run_id.as_deref(), Some("502"));
    assert_eq!(
        dispatched.url.as_deref(),
        Some("https://gitlab.com/org/sub/app/-/pipelines/502")
    );
    assert!(matches!(
        repo.list_job_annotations("9001").await,
        Err(Error::NotSupported {
            feature: "job_annotations",
            forge: ForgeKind::GitLab
        })
    ));
    repo.rerun_workflow_run("501", false).await.unwrap();
    repo.cancel_workflow_run("501").await.unwrap();

    let lbl = repo
        .create_label(&CreateLabel {
            name: "bug".into(),
            color: "ff0000".into(),
            description: None,
        })
        .await
        .unwrap();
    assert_eq!(lbl.color, "ff0000");

    let milestones = repo.list_milestones(IssueStateFilter::Open).await.unwrap();
    assert_eq!(milestones[0].state, "open");
    assert!(milestones[0].due_on.is_some());
}

#[tokio::test]
async fn gitlab_commit_status_follows_the_pipeline_rules() {
    use CommitStatusState::{Error, Failure, Pending, Success, Unknown};

    // Next to a job that passed: status, `allow_failure`, state of the check, state of the commit.
    for (status, allow_failure, check, commit) in [
        ("success", false, Success, Success),
        ("failed", false, Failure, Failure),
        ("failed", true, Failure, Success),
        ("canceled", false, Error, Failure),
        ("canceled", true, Error, Success),
        ("skipped", false, Success, Success),
        ("manual", true, Unknown, Success),
        ("manual", false, Pending, Pending),
        ("scheduled", false, Pending, Pending),
        ("running", true, Pending, Pending),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/projects/grp%2Fapp/repository/commits/abc/statuses"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"name": "test", "status": "success", "allow_failure": false, "sha": "abc"},
                {"name": "other", "status": status, "allow_failure": allow_failure, "sha": "abc"}
            ])))
            .mount(&server)
            .await;
        let repo = crate::open(
            "https://gitlab.com/grp/app",
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("gltok"),
        )
        .unwrap();
        let found = repo.get_commit_status("abc").await.unwrap();
        assert_eq!(
            (found.checks[1].state, found.state),
            (check, commit),
            "{status}, allow_failure: {allow_failure}"
        );
    }
}

#[tokio::test]
async fn gitlab_issue_and_mr_reactions() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/user"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "username": "alice" })),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v4/projects/grp%2Fapp/issues/5/award_emoji"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 101,
                "name": "thumbsup",
                "user": { "username": "alice" },
                "created_at": "2026-01-01T00:00:00Z"
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(
            "/api/v4/projects/grp%2Fapp/merge_requests/9/award_emoji",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 202,
            "name": "tada",
            "user": { "username": "alice" },
            "created_at": "2026-01-02T00:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/api/v4/projects/grp%2Fapp/issues/5/award_emoji/101"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path(
            "/api/v4/projects/grp%2Fapp/merge_requests/9/award_emoji/202",
        ))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://gitlab.com/grp/app",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v4", server.uri()))
            .with_token("gltok"),
    )
    .unwrap();

    let list = repo.list_issue_reactions(5).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].content, "+1");
    assert_eq!(list[0].id.as_deref(), Some("101"));

    let added = repo.add_pr_reaction(9, "hooray").await.unwrap();
    assert_eq!(added.content, "hooray");
    assert_eq!(added.id.as_deref(), Some("202"));

    repo.remove_issue_reaction(5, "+1").await.unwrap();
    repo.remove_pr_reaction(9, "202").await.unwrap();
}

#[tokio::test]
async fn gitlab_write_paths_diff_pr_and_owner_crud() {
    use crate::{CreatePullRequestFromDiff, open_owner};
    use wiremock::matchers::{body_partial_json, query_param};

    let server = MockServer::start().await;
    let pid = "org%2Fsub%2Fapp";

    // Issues CRUD + comments
    Mock::given(method("POST"))
        .and(path(format!("/projects/{pid}/issues")))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "iid": 5,
            "title": "GL bug",
            "description": "Details",
            "state": "opened"
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path(format!("/projects/{pid}/issues/5")))
        .and(body_partial_json(
            serde_json::json!({"state_event": "close"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "iid": 5,
            "title": "GL bug",
            "description": "Fixed",
            "state": "closed"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(format!("/projects/{pid}/issues/5/notes")))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 50,
            "body": "Noted",
            "author": {"username": "alice"},
            "created_at": "2026-12-06T12:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}/issues/5/notes")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "id": 50,
                "body": "Noted",
                "author": {"username": "alice"},
                "created_at": "2026-12-06T12:00:00Z"
            }])),
        )
        .mount(&server)
        .await;

    // MR create, update, diffs, notes, discussion, approve, merge
    Mock::given(method("POST"))
        .and(path(format!("/projects/{pid}/merge_requests")))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "iid": 14,
            "title": "MR title",
            "description": "Body",
            "state": "opened",
            "source_branch": "feat/gl",
            "target_branch": "main",
            "diff_refs": {"base_sha": "b1", "start_sha": "s1", "head_sha": "h1"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}/merge_requests/14")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "iid": 14,
            "title": "MR title",
            "description": "Body",
            "state": "opened",
            "source_branch": "feat/gl",
            "target_branch": "main",
            "diff_refs": {"base_sha": "b1", "start_sha": "s1", "head_sha": "h1"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path(format!("/projects/{pid}/merge_requests/14")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "iid": 14,
            "title": "MR renamed",
            "description": "Body",
            "state": "opened",
            "source_branch": "feat/gl",
            "target_branch": "main"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}/merge_requests/14/diffs")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "new_path": "lib.rs",
                "diff": "@@ -1 +1 @@\n-old\n+new\n"
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(format!("/projects/{pid}/merge_requests/14/notes")))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 61,
            "body": "Looks good",
            "author": {"username": "bob"},
            "created_at": "2026-12-06T12:01:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(format!(
            "/projects/{pid}/merge_requests/14/discussions"
        )))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "notes": [{
                "id": 62,
                "body": "Line comment",
                "author": {"username": "bob"},
                "created_at": "2026-12-06T12:02:00Z"
            }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(format!("/projects/{pid}/merge_requests/14/approve")))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path(format!("/projects/{pid}/merge_requests/14/merge")))
        .and(body_partial_json(
            serde_json::json!({"squash": true, "should_remove_source_branch": true}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;

    // Diff-to-PR hooks (branch + file get/upsert/delete + release)
    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}/repository/branches/main")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": "main",
            "commit": {"id": "base999", "message": "init"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(format!("/projects/{pid}/repository/branches")))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "feat/gl",
            "commit": {"id": "base999", "message": "init"}
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}/repository/files/a.txt")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "file_path": "a.txt",
            "blob_id": "blob1",
            "size": 10,
            "content": "b2xkMQpvbGQyCg=="
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("/projects/{pid}/repository/files/gone.txt")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "file_path": "gone.txt",
            "blob_id": "blob2",
            "size": 4,
            "content": "YnllCg=="
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path(format!("/projects/{pid}/repository/files/a.txt")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"file_path": "a.txt"})),
        )
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(format!("/projects/{pid}/repository/files/new.txt")))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(serde_json::json!({"file_path": "new.txt"})),
        )
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path(format!("/projects/{pid}/repository/files/gone.txt")))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(format!("/projects/{pid}/releases")))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "tag_name": "v0.3.0",
            "name": "v0.3.0",
            "description": "Notes"
        })))
        .mount(&server)
        .await;

    // Owner CRUD
    Mock::given(method("GET"))
        .and(path("/users"))
        .and(query_param("username", "alice"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "username": "alice",
                "name": "Alice"
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/groups/alice/projects"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/users/alice/projects"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "name": "demo",
                "path_with_namespace": "alice/demo",
                "namespace": {"full_path": "alice"},
                "default_branch": "main",
                "web_url": "https://gitlab.com/alice/demo"
            }])),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "username": "alice"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/projects"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "demo2",
            "path_with_namespace": "alice/demo2",
            "namespace": {"full_path": "alice"},
            "default_branch": "main",
            "visibility": "private",
            "web_url": "https://gitlab.com/alice/demo2"
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/projects/alice%2Fdemo2"))
        .respond_with(ResponseTemplate::new(202))
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("glpat-test");
    let repo = open_url("https://gitlab.com/org/sub/app", opts.clone()).unwrap();

    assert_eq!(
        repo.create_issue(&CreateIssue::new("GL bug", "Details"))
            .await
            .unwrap()
            .number,
        5
    );
    assert_eq!(
        repo.update_issue(
            5,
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
    assert_eq!(
        repo.add_issue_comment(5, "Noted").await.unwrap().body,
        "Noted"
    );
    assert_eq!(repo.list_issue_comments(5).await.unwrap().len(), 1);

    let mr = repo
        .create_pull_request_from_diff(&CreatePullRequestFromDiff {
            title: "MR title".into(),
            body: "Body".into(),
            base_branch: "main".into(),
            head_branch: Some("feat/gl".into()),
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
    assert_eq!(mr.number, 14);

    assert_eq!(
        repo.update_pull_request(
            14,
            &UpdatePullRequest {
                title: Some("MR renamed".into()),
                ..Default::default()
            }
        )
        .await
        .unwrap()
        .title,
        "MR renamed"
    );
    assert_eq!(repo.list_pr_files(14).await.unwrap().len(), 1);
    assert!(repo.get_pr_diff(14).await.unwrap().contains("+new"));
    assert_eq!(
        repo.add_pr_review_comment(&CreatePullRequestReviewComment {
            number: 14,
            body: "Line comment".into(),
            commit_id: "h1".into(),
            path: "lib.rs".into(),
            line: 1,
            ..Default::default()
        })
        .await
        .unwrap()
        .body,
        "Line comment"
    );
    assert_eq!(
        repo.submit_pr_review(14, &SubmitReview::new(ReviewEvent::Approve, "Looks good"))
            .await
            .unwrap()
            .body,
        "Looks good"
    );
    repo.merge_pull_request(
        14,
        &MergePullRequest {
            method: MergeMethod::Squash,
            delete_branch: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        repo.create_release(&CreateRelease {
            tag_name: "v0.3.0".into(),
            name: None,
            body: "Notes".into(),
            target_commitish: None,
            draft: false,
            prerelease: false,
        })
        .await
        .unwrap()
        .tag_name,
        "v0.3.0"
    );

    let owner = open_owner("https://gitlab.com/alice", opts).unwrap();
    assert_eq!(owner.get_user().await.unwrap().username, "alice");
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
            name: "demo2".into(),
            description: "Private".into(),
            private: true,
        })
        .await
        .unwrap();
    assert!(created_repo.private);
    owner.delete_repository("demo2").await.unwrap();
}

#[tokio::test]
async fn gitlab_comment_lifecycle_and_review_threads() {
    let server = MockServer::start().await;

    Mock::given(method("PUT"))
        .and(path("/api/v4/projects/grp%2Fapp/issues/5/notes/300"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 300,
            "body": "edited note",
            "author": { "username": "alice" },
            "created_at": "2026-01-01T00:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path(
            "/api/v4/projects/grp%2Fapp/merge_requests/9/notes/301",
        ))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(
            "/api/v4/projects/grp%2Fapp/merge_requests/9/notes/301/award_emoji",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 401,
            "name": "thumbsup",
            "user": { "username": "alice" }
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(
            "/api/v4/projects/grp%2Fapp/merge_requests/9/discussions",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": "disc1",
                "individual_note": false,
                "notes": [{
                    "id": 800,
                    "body": "fix null check",
                    "author": { "username": "bob" },
                    "created_at": "2026-01-01T00:00:00Z",
                    "resolvable": true,
                    "resolved": false,
                    "position": { "new_path": "src/main.rs", "new_line": 18 }
                }]
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path(
            "/api/v4/projects/grp%2Fapp/merge_requests/9/discussions/disc1/notes",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 801,
            "body": "Fixed!",
            "author": { "username": "alice" },
            "created_at": "2026-01-02T00:00:00Z"
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path(
            "/api/v4/projects/grp%2Fapp/merge_requests/9/discussions/disc1",
        ))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://gitlab.com/grp/app",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v4", server.uri()))
            .with_token("gltok"),
    )
    .unwrap();

    let edited = repo
        .update_issue_comment(5, "300", "edited note")
        .await
        .unwrap();
    assert_eq!(edited.body, "edited note");
    repo.delete_pr_comment(9, "301").await.unwrap();

    let rx = repo
        .add_comment_reaction(9, "301", "+1", true)
        .await
        .unwrap();
    assert_eq!(rx.content, "+1");

    let threads = repo.list_pr_review_threads(9).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].id, "disc1");
    assert_eq!(threads[0].path.as_deref(), Some("src/main.rs"));
    assert_eq!(threads[0].line, Some(18));
    assert!(!threads[0].is_resolved);

    let reply = repo
        .reply_pr_review_thread(9, "disc1", "Fixed!")
        .await
        .unwrap();
    assert_eq!(reply.id, "801");
    repo.resolve_pr_review_thread(9, "disc1", true)
        .await
        .unwrap();
}

#[tokio::test]
async fn gitlab_system_notes_are_no_comments() {
    let server = MockServer::start().await;
    let note = |id: u64, body: &str, system: bool| {
        serde_json::json!({
            "id": id,
            "body": body,
            "system": system,
            "author": {"username": "alice"},
            "created_at": "2026-01-01T00:00:00Z"
        })
    };
    let notes = [
        note(1, "Looks good", false),
        note(2, "added 3 commits", true),
        note(3, "changed the description", true),
        note(4, "Thanks", false),
    ];
    for kind in ["issues", "merge_requests"] {
        Mock::given(method("GET"))
            .and(path(format!("/projects/grp%2Fapp/{kind}/5/notes")))
            .respond_with(ResponseTemplate::new(200).set_body_json(&notes))
            .mount(&server)
            .await;
    }

    let repo = crate::open(
        "https://gitlab.com/grp/app",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("gltok"),
    )
    .unwrap();
    for comments in [
        repo.list_issue_comments(5).await.unwrap(),
        repo.list_pr_comments(5).await.unwrap(),
    ] {
        let bodies: Vec<&str> = comments.iter().map(|c| c.body.as_str()).collect();
        assert_eq!(bodies, ["Looks good", "Thanks"]);
    }
}

#[tokio::test]
async fn gitlab_refuses_draft_and_prerelease_releases() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/projects/grp%2Fapp/releases"))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(serde_json::json!({"tag_name": "v2"})),
        )
        .expect(0)
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://gitlab.com/grp/app",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("gltok"),
    )
    .unwrap();
    for (draft, prerelease, expected) in [
        (true, false, "draft releases"),
        (false, true, "pre-releases"),
        (true, true, "draft releases"),
    ] {
        let result = repo
            .create_release(&CreateRelease {
                tag_name: "v2".into(),
                name: None,
                body: "Notes".into(),
                target_commitish: Some("main".into()),
                draft,
                prerelease,
            })
            .await;
        assert!(
            matches!(
                result,
                Err(Error::NotSupported { feature, forge: ForgeKind::GitLab }) if feature == expected
            ),
            "{result:?}"
        );
    }
}

/// A small file and two that GitLab leaves out, with or without saying so.
async fn repo_with_left_out_diffs(
    server: &MockServer,
    says_so: bool,
    raw: bool,
) -> crate::Repository {
    let file = |name: &str, diff: &str, left_out: &str| {
        let mut file = serde_json::json!({
            "old_path": name, "new_path": name, "diff": diff, "new_file": false,
            "deleted_file": false, "renamed_file": false
        });
        if says_so {
            file["collapsed"] = (left_out == "collapsed").into();
            file["too_large"] = (left_out == "too_large").into();
        }
        file
    };
    let diffs = serde_json::json!([
        file("small.rs", "@@ -1 +1 @@\n-a\n+b\n", ""),
        file("big.rs", "", "collapsed"),
        file("huge.json", "", "too_large"),
    ]);
    let compared = serde_json::json!({ "commits": [], "diffs": diffs });
    for (at, answer) in [
        ("/merge_requests/7/diffs", diffs),
        ("/repository/compare", compared),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/projects/g%2Fr{at}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer))
            .mount(server)
            .await;
    }
    if raw {
        let section = |name: &str, hunks: &str| {
            format!("diff --git a/{name} b/{name}\nindex 1..2\n--- a/{name}\n+++ b/{name}\n{hunks}")
        };
        let huge = format!("@@ -0,0 +1,30000 @@\n{}", "+123456789\n".repeat(30_000));
        let text = [
            section("big.rs", "@@ -1,2 +1 @@\n-c\n-d\n+e\n"),
            section("huge.json", &huge),
            section("small.rs", "@@ -1 +1 @@\n-a\n+b\n"),
        ]
        .concat();
        Mock::given(method("GET"))
            .and(path("/projects/g%2Fr/merge_requests/7/raw_diffs"))
            .respond_with(ResponseTemplate::new(200).set_body_string(text))
            .mount(server)
            .await;
    }
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    open_url("https://gitlab.com/g/r", opts).unwrap()
}

#[tokio::test]
async fn gitlab_left_out_diffs_are_read_from_the_raw_diff() {
    for says_so in [true, false] {
        let server = MockServer::start().await;
        let repo = repo_with_left_out_diffs(&server, says_so, true).await;
        let files = repo.list_pr_files(7).await.unwrap();
        let found: Vec<_> = files
            .iter()
            .map(|f| {
                (
                    f.path.as_str(),
                    f.additions,
                    f.deletions,
                    f.patch.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("small.rs", 1, 1, Some("@@ -1 +1 @@\n-a\n+b\n")),
                ("big.rs", 1, 2, Some("@@ -1,2 +1 @@\n-c\n-d\n+e\n")),
                ("huge.json", 30_000, 0, None),
            ]
        );
        let diff = repo.get_pr_diff(7).await.unwrap();
        assert!(diff.contains("+++ b/big.rs\n@@ -1,2 +1 @@\n-c\n-d\n+e\n--- a/huge.json\n"));
        assert_eq!(diff.matches("+123456789\n").count(), 30_000);
    }
}

#[test]
fn lines_that_look_like_a_file_header_are_counted() {
    let hunk = "@@ -1,2 +1,2 @@\n--- old\n-x\n+++ new\n+++i;\n";
    assert_eq!(count_diff_lines(hunk), (2, 2));
    let with_header = format!("--- a/f\n+++ b/f\n{hunk}");
    assert_eq!(count_diff_lines(&with_header), (2, 2));
}

#[tokio::test]
async fn gitlab_raw_diffs_are_read_up_to_a_limit() {
    let server = MockServer::start().await;
    let head = |name: &str| format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n");
    let mut text = head("big.rs") + "@@ -1 +1 @@\n-c\n+d\n" + &head("huge.json");
    text.push_str("@@ -0,0 +1,2 @@\n+a\n+");
    text.push_str(&"b".repeat(super::diffs::MAX_RAW_BYTES));
    Mock::given(method("GET"))
        .and(path("/projects/g%2Fr/merge_requests/7/raw_diffs"))
        .respond_with(ResponseTemplate::new(200).set_body_string(text))
        .mount(&server)
        .await;
    let repo = repo_with_left_out_diffs(&server, true, false).await;
    let files = repo.list_pr_files(7).await.unwrap();
    let patches: Vec<_> = files.iter().map(|f| f.patch.as_deref()).collect();
    let small = Some("@@ -1 +1 @@\n-a\n+b\n");
    assert_eq!(patches, [small, Some("@@ -1 +1 @@\n-c\n+d\n"), None]);
    let diff = repo.get_pr_diff(7).await.unwrap();
    assert_eq!(diff.matches("# diff left out by GitLab").count(), 1);
}

#[tokio::test]
async fn gitlab_diffs_that_cannot_be_read_are_marked() {
    for says_so in [true, false] {
        let server = MockServer::start().await;
        let repo = repo_with_left_out_diffs(&server, says_so, false).await;
        let compared = repo.compare_branches("a", "b").await.unwrap();
        for files in [repo.list_pr_files(7).await.unwrap(), compared.files] {
            let patches: Vec<bool> = files.iter().map(|f| f.patch.is_some()).collect();
            assert_eq!(patches, [true, false, false]);
        }
        let diff = repo.get_pr_diff(7).await.unwrap();
        assert_eq!(diff.matches("# diff left out by GitLab").count(), 2);
    }
}

#[tokio::test]
async fn gitlab_commit_search_respects_the_path() {
    use wiremock::matchers::query_param;

    let server = MockServer::start().await;
    let commit = |message: &str| serde_json::json!({ "id": message, "message": message });
    let listed = |page: &str, next: &str, commits: Vec<serde_json::Value>| {
        Mock::given(method("GET"))
            .and(path("/projects/g%2Fr/repository/commits"))
            .and(query_param("path", "src"))
            .and(query_param("ref_name", "dev"))
            .and(query_param("page", page))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-next-page", next)
                    .set_body_json(commits),
            )
    };
    listed("1", "2", vec![commit("Fix 1"), commit("docs")])
        .mount(&server)
        .await;
    listed("2", "", vec![commit("fix 2")]).mount(&server).await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://gitlab.com/g/r", opts).unwrap();
    for (limit, expected) in [(None, vec!["Fix 1", "fix 2"]), (Some(1), vec!["Fix 1"])] {
        let opts = SearchCommitsOpts {
            branch: Some("dev".into()),
            path: Some("src".into()),
            limit,
        };
        let found = repo.search_commits("fix", &opts).await.unwrap();
        let messages: Vec<&str> = found.iter().map(|c| c.message.as_str()).collect();
        assert_eq!(messages, expected);
    }
}

#[tokio::test]
async fn gitlab_pipeline_artifacts() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v4/projects/grp%2Fapp/pipelines/501/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 9001,
                "name": "build",
                "artifacts_file": { "filename": "artifacts.zip", "size": 9 },
                "finished_at": "2026-01-01T00:00:00Z"
            },
            {
                "id": 9002,
                "name": "lint",
                "artifacts_file": null
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v4/projects/grp%2Fapp/jobs/9001/artifacts"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PK\x03\x04glzip"))
        .mount(&server)
        .await;

    let repo = crate::open(
        "https://gitlab.com/grp/app",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v4", server.uri()))
            .with_token("gltok"),
    )
    .unwrap();

    let artifacts = repo.list_workflow_artifacts("501").await.unwrap();
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0].id, "9001");
    assert_eq!(artifacts[0].name, "artifacts.zip");
    assert_eq!(artifacts[0].size_in_bytes, Some(9));

    let bytes = repo.download_workflow_artifact("9001").await.unwrap();
    assert_eq!(bytes, b"PK\x03\x04glzip");
}

#[tokio::test]
async fn gitlab_owner_list_repository_summaries_graphql() {
    let server = MockServer::start().await;

    let gql_body: serde_json::Value = serde_json::from_str(
        r##"{
            "data": {
                "group": {
                    "projects": {
                        "pageInfo": { "hasNextPage": false, "endCursor": null },
                        "nodes": [
                            {
                                "name": "My App",
                                "fullPath": "grp/app",
                                "description": "GitLab project",
                                "visibility": "private",
                                "archived": false,
                                "webUrl": "https://gitlab.com/grp/app",
                                "httpUrlToRepo": "https://gitlab.com/grp/app.git",
                                "starCount": 5,
                                "forksCount": 1,
                                "openIssuesCount": 2,
                                "topics": ["rust"],
                                "createdAt": "2025-01-01T00:00:00Z",
                                "lastActivityAt": "2026-12-12T10:00:00Z",
                                "languages": [{ "name": "Rust" }],
                                "repository": { "rootRef": "main" },
                                "releases": {
                                    "nodes": [{
                                        "tagName": "v1.2.0",
                                        "name": "v1.2.0",
                                        "releasedAt": "2026-12-01T00:00:00Z",
                                        "commit": { "sha": "abc123" },
                                        "links": { "selfUrl": "https://gitlab.com/grp/app/-/releases/v1.2.0" }
                                    }]
                                },
                                "pipelines": {
                                    "nodes": [{
                                        "id": "gid://gitlab/Ci::Pipeline/700",
                                        "iid": "14",
                                        "status": "SUCCESS",
                                        "ref": "main",
                                        "sha": "def456",
                                        "path": "/grp/app/-/pipelines/700",
                                        "createdAt": "2026-12-12T09:00:00Z",
                                        "updatedAt": "2026-12-12T09:05:00Z"
                                    }]
                                },
                                "mergeRequests": {
                                    "count": 1,
                                    "nodes": [{
                                        "iid": "9",
                                        "title": "feat: gl graphql",
                                        "draft": false,
                                        "updatedAt": "2026-12-12T08:00:00Z",
                                        "webUrl": "https://gitlab.com/grp/app/-/merge_requests/9",
                                        "author": { "username": "alice" },
                                        "headPipeline": { "status": "RUNNING" }
                                    }]
                                },
                                "issues": {
                                    "count": 2,
                                    "nodes": [{
                                        "iid": "3",
                                        "title": "Bug",
                                        "updatedAt": "2026-12-11T08:00:00Z",
                                        "webUrl": "https://gitlab.com/grp/app/-/issues/3",
                                        "author": { "username": "bob" },
                                        "labels": { "nodes": [{ "title": "bug", "color": "#d73a4a", "description": "" }] }
                                    }]
                                }
                            }
                        ]
                    }
                },
                "namespace": null
            }
        }"##,
    )
    .unwrap();

    Mock::given(method("POST"))
        .and(path("/api/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(gql_body))
        .mount(&server)
        .await;

    let owner = crate::open_owner(
        "https://gitlab.com/grp",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v4", server.uri()))
            .with_token("gltok"),
    )
    .unwrap();

    let summaries = owner
        .list_repository_summaries(&crate::ListRepoSummariesOpts::default())
        .await
        .unwrap();
    assert_eq!(summaries.len(), 1);
    let s = &summaries[0];
    assert_eq!(s.forge, ForgeKind::GitLab);
    assert_eq!(s.info.name, "app");
    assert_eq!(s.info.full_name, "grp/app");
    assert_eq!(s.ci_state, CommitStatusState::Success);
    assert_eq!(s.latest_release.as_ref().unwrap().tag_name, "v1.2.0");
    assert_eq!(s.open_pr_count, 1);
    assert_eq!(s.open_prs[0].ci_state, CommitStatusState::Pending);
    assert_eq!(s.open_issue_count, 2);
}

#[tokio::test]
async fn gitlab_summaries_know_forks() {
    use wiremock::matchers::body_string_contains;

    let server = MockServer::start().await;
    let project = |name: &str, fork: bool| {
        serde_json::json!({
            "fullPath": format!("grp/{name}"), "visibility": "public", "archived": false,
            "webUrl": "x", "isForked": fork
        })
    };
    let page = |nodes: [serde_json::Value; 2], next: Option<&str>| {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": { "group": {
            "projects": {
                "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
                "nodes": nodes
            }
        } } }))
    };
    Mock::given(method("POST"))
        .and(path("/api/graphql"))
        .and(body_string_contains("isForked"))
        .and(body_string_contains(r#""after":"c1""#))
        .respond_with(page([project("lib", false), project("tool", false)], None))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/graphql"))
        .and(body_string_contains("isForked"))
        .respond_with(page(
            [project("fork", true), project("app", false)],
            Some("c1"),
        ))
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(format!("{}/api/v4", server.uri()))
        .with_token("t");
    let owner = crate::open_owner("https://gitlab.com/grp", opts).unwrap();
    for (exclude_forks, limit, expected) in [
        (true, None, vec!["app", "lib", "tool"]),
        (true, Some(2), vec!["app", "lib"]),
        (false, Some(2), vec!["fork", "app"]),
    ] {
        let opts = crate::ListRepoSummariesOpts {
            exclude_forks,
            limit,
            ..Default::default()
        };
        let found = owner.list_repository_summaries(&opts).await.unwrap();
        let names: Vec<&str> = found.iter().map(|s| s.info.name.as_str()).collect();
        assert_eq!(names, expected);
        assert!(found.iter().all(|s| s.info.fork == (s.info.name == "fork")));
    }
}

#[tokio::test]
async fn gitlab_listed_projects_are_opened_and_deleted_by_name() {
    let server = MockServer::start().await;
    let project = |name: &str, slug: &str| {
        serde_json::json!({
            "name": name,
            "path": slug,
            "path_with_namespace": format!("team/{slug}"),
            "namespace": {"full_path": "team"},
            "web_url": format!("https://gitlab.com/team/{slug}")
        })
    };
    // The display name of the second project is the path of the third.
    let site = project("My Website", "my-website");
    let projects = [
        site.clone(),
        project("api", "api-old"),
        project("API v2", "api"),
    ];
    Mock::given(method("GET"))
        .and(path("/groups/team/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(projects))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/projects/team%2Fmy-website"))
        .respond_with(ResponseTemplate::new(200).set_body_json(site))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/projects/team%2Fapi-old"))
        .respond_with(ResponseTemplate::new(202))
        .expect(1)
        .mount(&server)
        .await;

    let owner = crate::open_owner(
        "https://gitlab.com/team",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("gltok"),
    )
    .unwrap();
    let listed = owner
        .list_repositories(&ListOwnerReposOpts::default())
        .await
        .unwrap();
    let names: Vec<&str> = listed.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["my-website", "api-old", "api"]);

    let opened = owner.open_repository(&listed[0].name).unwrap();
    let info = opened.get_info().await.unwrap();
    assert_eq!(info.name, "my-website");
    assert_eq!(info.full_name, "team/my-website");
    owner.delete_repository(&listed[1].name).await.unwrap();
}

#[test]
fn gitlab_confidential_issues_are_private() {
    let issue = |confidential: serde_json::Value| {
        let mut raw = serde_json::json!({"iid": 1, "title": "t", "state": "opened"});
        if !confidential.is_null() {
            raw["confidential"] = confidential;
        }
        serde_json::from_value::<GlIssue>(raw)
            .unwrap()
            .into_model()
            .visibility
    };
    assert_eq!(issue(true.into()), Some(crate::Visibility::Private));
    assert_eq!(issue(false.into()), Some(crate::Visibility::Public));
    assert_eq!(issue(serde_json::Value::Null), None);
}

#[test]
fn merged_by_comes_from_merge_user() {
    let merged_by = |state: &str, extra: serde_json::Value| {
        let mut raw = serde_json::json!({
            "iid": 1, "title": "t", "state": state,
            "source_branch": "feat", "target_branch": "main"
        });
        raw.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let mr: types::GlMergeRequest = serde_json::from_value(raw).unwrap();
        mr.into_model().merged_by.map(|u| u.username)
    };
    let user = |name: &str| serde_json::json!({ "username": name });
    // The field that is going away in v5 of the API may be missing, or alone on an old server.
    let new = serde_json::json!({ "merge_user": user("ann") });
    assert_eq!(merged_by("merged", new.clone()).as_deref(), Some("ann"));
    let old = serde_json::json!({ "merged_by": user("bob") });
    assert_eq!(merged_by("merged", old).as_deref(), Some("bob"));
    // An open merge request names who set it to merge automatically.
    assert_eq!(merged_by("opened", new), None);
}

#[tokio::test]
async fn gitlab_summaries_paginate_past_300_repositories() {
    let server = MockServer::start().await;
    let pages = 16usize;
    let per_page = 20usize;

    for page in 0..pages {
        let nodes: Vec<serde_json::Value> = (0..per_page)
            .map(|j| {
                let idx = page * per_page + j;
                serde_json::json!({
                    "name": format!("Repo {idx}"),
                    "fullPath": format!("grp/repo-{idx}"),
                    "visibility": "public",
                    "archived": false,
                    "webUrl": format!("https://gitlab.com/grp/repo-{idx}"),
                    "starCount": 0,
                    "forksCount": 0,
                    "openIssuesCount": 0
                })
            })
            .collect();
        let has_next = page + 1 < pages;
        Mock::given(method("POST"))
            .and(path("/api/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {
                    "group": {
                        "projects": {
                            "pageInfo": {
                                "hasNextPage": has_next,
                                "endCursor": if has_next { Some(format!("c{page}")) } else { None }
                            },
                            "nodes": nodes
                        }
                    },
                    "namespace": null
                }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }

    let owner = crate::open_owner(
        "https://gitlab.com/grp",
        ClientOptions::default()
            .with_base_url(format!("{}/api/v4", server.uri()))
            .with_token("glpat-test"),
    )
    .unwrap();
    let summaries = owner
        .list_repository_summaries(&crate::ListRepoSummariesOpts::default())
        .await
        .unwrap();
    assert_eq!(summaries.len(), pages * per_page);
    assert_eq!(summaries[319].info.name, "repo-319");
}

#[tokio::test]
async fn gitlab_create_repository_rejects_missing_group_or_other_user() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/groups/acme-crop"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/groups/Alice"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/groups/acme"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 42,
            "full_path": "acme",
            "name": "Acme"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 7,
            "username": "alice"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/projects"))
        .and(wiremock::matchers::body_json(serde_json::json!({
            "name": "tool",
            "description": "",
            "visibility": "public"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "tool",
            "path": "tool",
            "path_with_namespace": "alice/tool",
            "namespace": {"full_path": "alice"},
            "default_branch": "main",
            "visibility": "public",
            "web_url": "https://gitlab.com/alice/tool"
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/projects"))
        .and(wiremock::matchers::body_json(serde_json::json!({
            "name": "tool",
            "description": "",
            "visibility": "public",
            "namespace_id": 42
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "name": "tool",
            "path": "tool",
            "path_with_namespace": "acme/tool",
            "namespace": {"full_path": "acme"},
            "default_branch": "main",
            "visibility": "public",
            "web_url": "https://gitlab.com/acme/tool"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("glpat-test");
    let req = CreateRepoRequest {
        name: "tool".into(),
        description: String::new(),
        private: false,
    };

    // Missing group must be rejected without calling POST /projects.
    let typo = crate::open_owner("https://gitlab.com/acme-crop", opts.clone()).unwrap();
    let err = typo.create_repository(&req).await.unwrap_err();
    assert!(
        matches!(err, Error::NotFound(_) | Error::Validation(_)),
        "{err:?}"
    );

    // Authenticated user (case-insensitive) succeeds.
    let myself = crate::open_owner("https://gitlab.com/Alice", opts.clone()).unwrap();
    myself.create_repository(&req).await.unwrap();

    // Existing group succeeds with its namespace_id.
    let group = crate::open_owner("https://gitlab.com/acme", opts).unwrap();
    group.create_repository(&req).await.unwrap();
}

#[tokio::test]
async fn gitlab_a_draft_stays_one_when_its_title_changes() {
    let server = MockServer::start().await;
    let merge_request = |title: &str| {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "iid": 1, "title": title, "state": "opened", "draft": title.starts_with('['),
            "source_branch": "a", "target_branch": "main"
        }))
    };
    for (iid, title) in [(1, "[Draft] Add cache"), (2, "Add cache")] {
        Mock::given(method("GET"))
            .and(path(format!("/projects/acme%2Fapp/merge_requests/{iid}")))
            .respond_with(merge_request(title))
            .mount(&server)
            .await;
    }
    Mock::given(method("PUT"))
        .respond_with(merge_request("x"))
        .mount(&server)
        .await;
    let repo = open_url(
        "https://gitlab.com/acme/app",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t"),
    )
    .unwrap();
    for (iid, new, sent) in [
        (1, "Add a cache", "[Draft] Add a cache"),
        (1, "Draft: Add a cache", "Draft: Add a cache"),
        // Only the prefix is gone: it is ready.
        (1, "Add cache", "Add cache"),
        (2, "Add a cache", "Add a cache"),
    ] {
        let req = UpdatePullRequest {
            title: Some(new.into()),
            ..Default::default()
        };
        repo.update_pull_request(iid, &req).await.unwrap();
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = requests.last().unwrap().body_json().unwrap();
        assert_eq!(body, serde_json::json!({ "title": sent }));
    }
}

/// Somebody else's reaction stays, also when it is the only one with that name.
#[tokio::test]
async fn gitlab_only_the_own_reaction_is_removed() {
    let server = MockServer::start().await;
    let by = |id: u64, name: &str, user: &str| serde_json::json!({ "id": id, "name": name, "user": { "username": user } });
    for list in ["issues/5", "merge_requests/7/notes/6"] {
        Mock::given(method("GET"))
            .and(path(format!("/projects/o%2Fr/{list}/award_emoji")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                by(100, "thumbsup", "bob"),
                by(101, "tada", "bob"),
                by(102, "tada", "me")
            ])))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "username": "me" })),
        )
        .up_to_n_times(4)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://gitlab.com/o/r", opts).unwrap();
    let bobs = [
        repo.remove_issue_reaction(5, "+1").await,
        repo.remove_comment_reaction(7, "6", "+1", true).await,
    ];
    for refused in bobs {
        assert!(matches!(refused, Err(Error::NotFound(_))), "{refused:?}");
    }
    repo.remove_issue_reaction(5, "hooray").await.unwrap();
    repo.remove_comment_reaction(7, "6", "hooray", true)
        .await
        .unwrap();
    // `/user` cannot be read any more.
    assert!(repo.remove_issue_reaction(5, "hooray").await.is_err());
    let requests = server.received_requests().await.unwrap();
    let deleted: Vec<&str> = requests
        .iter()
        .filter(|r| r.method.as_str() == "DELETE")
        .map(|r| r.url.path())
        .collect();
    assert_eq!(
        deleted,
        [
            "/projects/o%2Fr/issues/5/award_emoji/102",
            "/projects/o%2Fr/merge_requests/7/notes/6/award_emoji/102"
        ]
    );
}

#[tokio::test]
async fn gitlab_comments_come_oldest_first_and_threads_without_system_notes() {
    let server = MockServer::start().await;
    let note = |id: u64, system: bool| {
        serde_json::json!({
            "id": id, "body": format!("n{id}"), "system": system, "resolvable": !system,
            "author": { "username": "bob" }, "created_at": "2026-01-01T00:00:00Z"
        })
    };
    let ok = |body: serde_json::Value| ResponseTemplate::new(200).set_body_json(body);
    for list in ["issues/5/notes", "merge_requests/5/notes"] {
        let at = format!("/projects/o%2Fr/{list}");
        let mut notes = [note(3, false), note(2, true), note(1, false)];
        Mock::given(path(at.clone()))
            .respond_with(ok(serde_json::json!(notes)))
            .mount(&server)
            .await;
        notes.reverse();
        Mock::given(path(at))
            .and(query_param("sort", "asc"))
            .respond_with(ok(serde_json::json!(notes)))
            .with_priority(1)
            .mount(&server)
            .await;
    }
    Mock::given(path("/projects/o%2Fr/merge_requests/5/discussions"))
        .respond_with(ok(serde_json::json!([
            { "id": "d1", "notes": [note(1, false), note(2, true)] },
            { "id": "d2", "notes": [note(4, true)] }
        ])))
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://gitlab.com/o/r", opts).unwrap();
    for comments in [
        repo.list_issue_comments(5).await.unwrap(),
        repo.list_pr_comments(5).await.unwrap(),
    ] {
        let ids: Vec<&str> = comments.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["1", "3"]);
    }
    let threads = repo.list_pr_review_threads(5).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].comments.len(), 1);
    assert_eq!(threads[0].comments[0].id, "1");
    assert!(!threads[0].is_resolved);
}

#[tokio::test]
async fn gitlab_runs_of_a_workflow_and_reruns_without_failed_jobs() {
    let server = MockServer::start().await;
    let ok = |body: serde_json::Value| ResponseTemplate::new(200).set_body_json(body);
    let pipeline = |id: u64, status: &str| serde_json::json!({ "id": id, "status": status, "ref": "main", "sha": "abc" });
    let failed_job = serde_json::json!([{ "id": 9, "status": "failed", "allow_failure": true }]);
    for (route, body) in [
        (
            "",
            serde_json::json!([pipeline(1, "success"), pipeline(2, "failed")]),
        ),
        ("/1", pipeline(1, "success")),
        ("/1/jobs", serde_json::json!([])),
        ("/2", pipeline(2, "failed")),
        ("/3", pipeline(3, "success")),
        ("/3/jobs", failed_job),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/projects/o%2Fr/pipelines{route}")))
            .respond_with(ok(body))
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .respond_with(ok(pipeline(2, "pending")))
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://gitlab.com/o/r", opts).unwrap();
    let runs = async |status: Option<&str>, branch: Option<&str>| -> Vec<String> {
        let opts = ListWorkflowRunsOpts {
            workflow_id: Some("2".into()),
            status: status.map(Into::into),
            branch: branch.map(Into::into),
            ..Default::default()
        };
        let runs = repo.list_workflow_runs(&opts).await.unwrap();
        runs.into_iter().map(|run| run.id).collect()
    };
    assert_eq!(runs(None, None).await, ["2"]);
    assert_eq!(runs(Some("failed"), Some("main")).await, ["2"]);
    assert!(runs(Some("success"), None).await.is_empty());
    assert!(runs(None, Some("dev")).await.is_empty());

    let nothing = repo.rerun_workflow_run("1", false).await;
    assert!(matches!(nothing, Err(Error::Validation(_))), "{nothing:?}");
    repo.rerun_workflow_run("2", false).await.unwrap();
    repo.rerun_workflow_run("3", true).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    let writes: Vec<&str> = requests
        .iter()
        .filter(|r| r.method.as_str() == "POST")
        .map(|r| r.url.path())
        .collect();
    assert_eq!(
        writes,
        [
            "/projects/o%2Fr/pipelines/2/retry",
            "/projects/o%2Fr/pipelines/3/retry"
        ]
    );
}

#[tokio::test]
async fn gitlab_links_of_a_code_search_are_encoded() {
    let server = MockServer::start().await;
    Mock::given(path("/projects/o%2Fr/search"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "path": "docs/50% a#b?.md", "basename": "50% a#b?", "ref": "fix/#7",
                "startline": 3, "data": "x"
            }])),
        )
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://gitlab.com/o/r", opts).unwrap();
    let hits = repo
        .search_code("x", &SearchCodeOpts::default())
        .await
        .unwrap();
    assert_eq!(hits[0].path, "docs/50% a#b?.md");
    assert_eq!(
        hits[0].url.as_deref(),
        Some("https://gitlab.com/o/r/-/blob/fix/%237/docs/50%25%20a%23b%3F.md#L3")
    );
}

#[tokio::test]
async fn gitlab_commit_status_without_checks_names_the_commit() {
    let server = MockServer::start().await;
    for (route, body) in [
        ("commits/main/statuses", serde_json::json!([])),
        (
            "commits/main",
            serde_json::json!({ "id": "abc", "title": "t" }),
        ),
    ] {
        Mock::given(path(format!("/projects/o%2Fr/repository/{route}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_token("t");
    let repo = open_url("https://gitlab.com/o/r", opts).unwrap();
    let status = repo.get_commit_status("main").await.unwrap();
    assert_eq!(status.sha, "abc");
    assert!(status.checks.is_empty());
}

#[tokio::test]
async fn gitlab_list_pull_requests_closed_includes_merged_and_excludes_opened() {
    use crate::PullRequestState;

    let server = MockServer::start().await;
    let mr = |iid: u64, state: &str| {
        serde_json::json!({
            "iid": iid,
            "title": format!("MR {iid}"),
            "state": state,
            "source_branch": format!("feat-{iid}"),
            "target_branch": "main"
        })
    };
    Mock::given(method("GET"))
        .and(path("/projects/o%2Fr/merge_requests"))
        .and(query_param("state", "all"))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-next-page", "2")
                .set_body_json(serde_json::json!([
                    mr(1, "opened"),
                    mr(2, "merged"),
                    mr(3, "locked")
                ])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/projects/o%2Fr/merge_requests"))
        .and(query_param("state", "all"))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!([mr(4, "closed"), mr(5, "merged")])),
        )
        .mount(&server)
        .await;

    let repo = open_url(
        "https://gitlab.com/o/r",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t"),
    )
    .unwrap();

    let closed = repo
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::Closed,
            ..Default::default()
        })
        .await
        .unwrap();
    let summary: Vec<(u64, PullRequestState)> =
        closed.iter().map(|p| (p.number, p.state)).collect();
    assert_eq!(
        summary,
        [
            (2, PullRequestState::Merged),
            (4, PullRequestState::Closed),
            (5, PullRequestState::Merged),
        ]
    );

    let limited = repo
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::Closed,
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    let numbers: Vec<u64> = limited.iter().map(|p| p.number).collect();
    assert_eq!(numbers, [2, 4]);
}

#[tokio::test]
async fn gitlab_list_workflow_runs_translates_unified_statuses() {
    let server = MockServer::start().await;
    let pipeline = |id: u64, status: &str| {
        serde_json::json!({
            "id": id,
            "status": status,
            "ref": "main",
            "sha": "abc123"
        })
    };

    // Translated server-side statuses
    for (gitlab_status, id) in [
        ("failed", 10),
        ("running", 11),
        ("canceled", 12),
        ("pending", 13),
    ] {
        Mock::given(method("GET"))
            .and(path("/projects/o%2Fr/pipelines"))
            .and(query_param("status", gitlab_status))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!([pipeline(id, gitlab_status)])),
            )
            .mount(&server)
            .await;
    }

    // `completed` queries without `status` and filters client-side via `is_finished()`
    Mock::given(method("GET"))
        .and(path("/projects/o%2Fr/pipelines"))
        .and(query_param("page", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            pipeline(1, "running"),
            pipeline(2, "success"),
            pipeline(3, "pending"),
            pipeline(4, "failed"),
            pipeline(5, "canceled"),
            pipeline(6, "skipped")
        ])))
        .with_priority(6)
        .mount(&server)
        .await;

    // Single-pipeline `workflow_id` path also translates statuses
    Mock::given(method("GET"))
        .and(path("/projects/o%2Fr/pipelines/4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pipeline(4, "failed")))
        .mount(&server)
        .await;

    let repo = open_url(
        "https://gitlab.com/o/r",
        ClientOptions::default()
            .with_base_url(server.uri())
            .with_token("t"),
    )
    .unwrap();

    for (unified, expected_id) in [
        ("failure", "10"),
        ("failed", "10"),
        ("in_progress", "11"),
        ("running", "11"),
        ("cancelled", "12"),
        ("canceled", "12"),
        ("queued", "13"),
        ("pending", "13"),
    ] {
        let runs = repo
            .list_workflow_runs(&ListWorkflowRunsOpts {
                status: Some(unified.into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(runs.len(), 1, "{unified}");
        assert_eq!(runs[0].id, expected_id, "{unified}");
    }

    let completed = repo
        .list_workflow_runs(&ListWorkflowRunsOpts {
            status: Some("completed".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let ids: Vec<&str> = completed.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["2", "4", "5", "6"]);

    // Verify no `status` param was sent for `completed`
    let requests = server.received_requests().await.unwrap();
    let completed_req = requests.last().unwrap();
    assert!(
        completed_req.url.query_pairs().all(|(k, _)| k != "status"),
        "completed should not send status query param: {}",
        completed_req.url
    );

    // Single-pipeline `workflow_id` branch with unified status names
    for (status, expected) in [
        ("completed", vec!["4"]),
        ("failure", vec!["4"]),
        ("in_progress", vec![]),
    ] {
        let runs = repo
            .list_workflow_runs(&ListWorkflowRunsOpts {
                workflow_id: Some("4".into()),
                status: Some(status.into()),
                ..Default::default()
            })
            .await
            .unwrap();
        let ids: Vec<&str> = runs.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, expected, "{status}");
    }
}
