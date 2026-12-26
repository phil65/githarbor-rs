use chrono::TimeZone;
use wiremock::matchers::{body_string, body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::{
    ClientOptions, CreateIssue, CreateLabel, CreateMilestone, CreateRepoRequest, Error, ForgeKind,
    IssueState, IssueStateFilter, ListCommitsOpts, ListIssuesOpts, ListOwnerReposOpts,
    ListPullRequestsOpts, ListReleasesOpts, MergePullRequest, PullRequestState,
    PullRequestStateFilter, ReviewEvent, SubmitReview, UpdateIssue, open_owner, open_url,
};

fn gitly_repo(server: &MockServer) -> crate::Repository {
    open_url(
        "https://gitly.example.com/alice/demo",
        ClientOptions::default()
            .with_forge(ForgeKind::Gitly)
            .with_base_url(server.uri())
            .with_token("gitly-secret"),
    )
    .unwrap()
}

#[tokio::test]
async fn repo_info_user_and_capabilities() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo"))
        .and(header("authorization", "Bearer gitly-secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 7,
            "name": "demo",
            "full_name": "alice/demo",
            "user_name": "alice",
            "description": "Fast Git host in V",
            "is_public": true,
            "stars": 42,
            "open_issues": 3,
            "open_prs": 1,
            "branches": 2,
            "created_at": 1700000000,
            "required_approvals": 1,
            "forked_from_id": 0,
            "forks_count": 5,
            "http_url": "https://gitly.example.com/alice/demo.git",
            "ssh_url": "git@gitly.example.com:alice/demo.git"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/users/alice"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "username": "alice",
            "full_name": "Alice Example",
            "avatar": "/avatars/alice.png"
        })))
        .mount(&server)
        .await;

    let repo = gitly_repo(&server);
    assert_eq!(repo.forge(), ForgeKind::Gitly);

    let caps = repo.capabilities();
    assert!(!caps.workflows);
    assert!(!caps.releases);
    assert!(!caps.languages);
    assert!(!caps.diff_to_pr);

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.owner, "alice");
    assert_eq!(info.name, "demo");
    assert_eq!(info.full_name, "alice/demo");
    assert_eq!(info.description.as_deref(), Some("Fast Git host in V"));
    assert!(!info.private);
    assert!(!info.fork);
    assert_eq!(info.stars, 42);
    assert_eq!(info.forks, 5);
    assert_eq!(info.open_issues_count, 3);
    assert_eq!(info.html_url, "https://gitly.example.com/alice/demo");
    assert_eq!(
        info.clone_url.as_deref(),
        Some("https://gitly.example.com/alice/demo.git")
    );
    assert!(info.created_at.is_some());

    let user = repo.get_owner_user().await.unwrap();
    assert_eq!(user.username, "alice");
    assert_eq!(user.name.as_deref(), Some("Alice Example"));
    assert_eq!(
        user.avatar_url.as_deref(),
        Some("https://gitly.example.com/avatars/alice.png")
    );
}

#[tokio::test]
async fn branches_list_get_and_create() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/branches"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "name": "main",
                "hash": "abc123",
                "author": "alice",
                "updated_at": 1700000100,
                "is_default": true,
                "is_protected": true
            },
            {
                "name": "dev",
                "hash": "def456",
                "author": "bob",
                "updated_at": 1700000200,
                "is_default": false,
                "is_protected": false
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/branches"))
        .and(header("content-type", "application/x-www-form-urlencoded"))
        .and(body_string("name=feat%2Fgitly&source=main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": "feat/gitly",
            "hash": "abc123",
            "author": "alice",
            "updated_at": 1700000300,
            "is_default": false,
            "is_protected": false
        })))
        .mount(&server)
        .await;

    let repo = gitly_repo(&server);
    let branches = repo.list_branches().await.unwrap();
    assert_eq!(branches.len(), 2);
    assert!(branches[0].default);
    assert!(branches[0].protected);
    assert_eq!(branches[0].sha, "abc123");

    let dev = repo.get_branch("dev").await.unwrap();
    assert_eq!(dev.sha, "def456");
    assert_eq!(
        dev.last_commit_author.as_ref().map(|u| u.username.as_str()),
        Some("bob")
    );

    let missing = repo.get_branch("nope").await;
    assert!(matches!(missing, Err(Error::NotFound(_))));

    let created = repo.create_branch("feat/gitly", "main").await.unwrap();
    assert_eq!(created.name, "feat/gitly");
    assert_eq!(created.sha, "abc123");
}

#[tokio::test]
async fn issues_crud_labels_and_comments() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 1,
                "number": 1,
                "repo_id": 7,
                "title": "Bug report",
                "body": "Broken",
                "author": "alice",
                "status": "open",
                "assignees": ["bob"],
                "labels": ["bug"],
                "comments_count": 2,
                "created_at": 1700000000
            },
            {
                "id": 2,
                "number": 2,
                "repo_id": 7,
                "title": "Done task",
                "body": "Fixed",
                "author": "bob",
                "status": "closed",
                "assignees": [],
                "labels": ["docs"],
                "comments_count": 0,
                "created_at": 1700000100
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/issues/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "number": 1,
            "repo_id": 7,
            "title": "Bug report",
            "body": "Broken",
            "author": "alice",
            "status": "open",
            "assignees": ["bob"],
            "labels": ["bug"],
            "comments_count": 2,
            "created_at": 1700000000
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            { "id": 10, "name": "bug", "color": "#d73a4a" },
            { "id": 11, "name": "enhancement", "color": "#a2eeef" }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/issues"))
        .and(body_string("title=New+bug&body=Details"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 3,
            "number": 3,
            "repo_id": 7,
            "title": "New bug",
            "body": "Details",
            "author": "alice",
            "status": "open",
            "assignees": [],
            "labels": [],
            "comments_count": 0,
            "created_at": 1700000500
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/issues/3/labels"))
        .and(body_string("label_id=10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 3,
            "number": 3,
            "repo_id": 7,
            "title": "New bug",
            "body": "Details",
            "author": "alice",
            "status": "open",
            "assignees": [],
            "labels": ["bug"],
            "comments_count": 0,
            "created_at": 1700000500
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/issues/1"))
        .and(body_string("title=Updated+title&body=Broken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "number": 1,
            "repo_id": 7,
            "title": "Updated title",
            "body": "Broken",
            "author": "alice",
            "status": "open",
            "assignees": ["bob"],
            "labels": ["bug"],
            "comments_count": 2,
            "created_at": 1700000000
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/issues/1/close"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "number": 1,
            "repo_id": 7,
            "title": "Updated title",
            "body": "Broken",
            "author": "alice",
            "status": "closed",
            "assignees": ["bob"],
            "labels": ["bug"],
            "comments_count": 2,
            "created_at": 1700000000
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/issues/1/comments"))
        .and(body_string("text=Looks+good"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "success": true })),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/issues/1/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 99,
                "author": "alice",
                "text": "Looks good",
                "created_at": 1700000900
            }
        ])))
        .mount(&server)
        .await;

    let repo = gitly_repo(&server);

    let open = repo
        .list_issues(&ListIssuesOpts {
            state: IssueStateFilter::Open,
            labels: vec!["bug".into()],
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].number, 1);

    let all = repo
        .list_issues(&ListIssuesOpts {
            state: IssueStateFilter::All,
            labels: Vec::new(),
            limit: Some(1),
        })
        .await
        .unwrap();
    assert_eq!(all.len(), 1);

    let created = repo
        .create_issue(&CreateIssue {
            title: "New bug".into(),
            body: "Details".into(),
            labels: vec!["bug".into()],
            assignees: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(created.number, 3);
    assert_eq!(created.labels.len(), 1);
    assert_eq!(created.labels[0].name, "bug");

    let updated = repo
        .update_issue(
            1,
            &UpdateIssue {
                title: Some("Updated title".into()),
                body: None,
                state: Some(IssueState::Closed),
                labels: None,
                assignees: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.title, "Updated title");
    assert_eq!(updated.state, IssueState::Closed);

    let comment = repo.add_issue_comment(1, "Looks good").await.unwrap();
    assert_eq!(comment.id, "99");
    assert_eq!(comment.body, "Looks good");
    assert_eq!(comment.author.username, "alice");
}

#[tokio::test]
async fn pulls_comments_and_approve() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 4,
                "repo_id": 7,
                "title": "Add Gitly support",
                "description": "Implements v1 API",
                "head_branch": "feat/gitly",
                "head_repo_id": 7,
                "base_branch": "main",
                "author": "alice",
                "status": "open",
                "comments_count": 1,
                "created_at": 1700001000,
                "merged_at": 0,
                "approvals": 0,
                "required_approvals": 1,
                "approvals_satisfied": false
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls/4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 4,
            "repo_id": 7,
            "title": "Add Gitly support",
            "description": "Implements v1 API",
            "head_branch": "feat/gitly",
            "head_repo_id": 7,
            "base_branch": "main",
            "author": "alice",
            "status": "merged",
            "comments_count": 1,
            "created_at": 1700001000,
            "merged_at": 1700002000,
            "approvals": 1,
            "required_approvals": 1,
            "approvals_satisfied": true
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls/4/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 12,
                "author": "bob",
                "text": "Nice work!",
                "created_at": 1700001500
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/4/approve"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "count": 1,
            "required": 1,
            "satisfied": true,
            "approved_by": [
                { "user_id": 2, "username": "bob", "created_at": 1700001600 }
            ]
        })))
        .mount(&server)
        .await;

    let repo = gitly_repo(&server);
    let prs = repo
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::Open,
            head_branch: Some("feat/gitly".into()),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[0].number, 4);
    assert_eq!(prs[0].source_branch, "feat/gitly");
    assert_eq!(prs[0].target_branch, "main");

    let pr = repo.get_pull_request(4).await.unwrap();
    assert_eq!(pr.state, PullRequestState::Merged);
    assert!(pr.merged_at.is_some());

    let comments = repo.list_pr_comments(4).await.unwrap();
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].body, "Nice work!");

    let approved = repo
        .submit_pr_review(4, &SubmitReview::new(ReviewEvent::Approve, "LGTM"))
        .await
        .unwrap();
    assert_eq!(approved.author.username, "bob");
    assert_eq!(approved.body, "LGTM");

    let unsupported = repo
        .submit_pr_review(
            4,
            &SubmitReview::new(ReviewEvent::RequestChanges, "Fix nit"),
        )
        .await;
    assert!(matches!(
        unsupported,
        Err(Error::NotSupported {
            forge: ForgeKind::Gitly,
            ..
        })
    ));
}

#[tokio::test]
async fn labels_milestones_raw_and_owner() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            { "id": 10, "name": "bug", "color": "#d73a4a" }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/labels"))
        .and(body_string("name=perf&color=00ff00"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 12,
            "name": "perf",
            "color": "#00ff00"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/labels/10/delete"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "success": true })),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/milestones"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 1,
                "repo_id": 7,
                "title": "v1.0",
                "description": "First release",
                "due_date": 1735689600,
                "is_closed": false,
                "created_at": 1700000000
            },
            {
                "id": 2,
                "repo_id": 7,
                "title": "v0.1",
                "description": "Old",
                "due_date": 0,
                "is_closed": true,
                "created_at": 1690000000
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/milestones"))
        .and(body_string_contains("title=v2.0"))
        .and(body_string_contains("due_date=2026-12-31"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 3,
            "repo_id": 7,
            "title": "v2.0",
            "description": "Next",
            "due_date": 1798675200,
            "is_closed": false,
            "created_at": 1700000000
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/discussions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            { "id": 1, "title": "Roadmap" }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/users/alice"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "username": "alice",
            "full_name": "Alice Example",
            "avatar": ""
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/users/alice/repos"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "id": 7,
                "name": "demo",
                "full_name": "alice/demo",
                "user_name": "alice",
                "description": "",
                "is_public": true,
                "stars": 1,
                "open_issues": 0,
                "open_prs": 0,
                "branches": 1,
                "created_at": 1700000000,
                "required_approvals": 0,
                "forked_from_id": 0,
                "forks_count": 0,
                "http_url": "https://gitly.example.com/alice/demo.git",
                "ssh_url": ""
            }
        ])))
        .mount(&server)
        .await;

    let repo = gitly_repo(&server);
    let labels = repo.list_labels().await.unwrap();
    assert_eq!(labels[0].color, "d73a4a");

    let created_label = repo
        .create_label(&CreateLabel {
            name: "perf".into(),
            color: "#00ff00".into(),
            description: None,
        })
        .await
        .unwrap();
    assert_eq!(created_label.color, "00ff00");

    repo.delete_label("bug").await.unwrap();

    let open_ms = repo.list_milestones(IssueStateFilter::Open).await.unwrap();
    assert_eq!(open_ms.len(), 1);
    assert_eq!(open_ms[0].title, "v1.0");

    let all_ms = repo.list_milestones(IssueStateFilter::All).await.unwrap();
    assert_eq!(all_ms.len(), 2);

    let due = chrono::Utc.with_ymd_and_hms(2026, 12, 31, 0, 0, 0).unwrap();
    let created_ms = repo
        .create_milestone(&CreateMilestone {
            title: "v2.0".into(),
            description: Some("Next".into()),
            due_on: Some(due),
        })
        .await
        .unwrap();
    assert_eq!(created_ms.number, 3);

    // Raw escape hatch works for Gitly-only endpoints like discussions
    let raw = repo
        .request_json("GET", "/repos/alice/demo/discussions", None)
        .await
        .unwrap();
    assert_eq!(raw[0]["title"], "Roadmap");

    // Unsupported endpoints cleanly return Error::NotSupported
    assert!(matches!(
        repo.list_commits(&ListCommitsOpts::default()).await,
        Err(Error::NotSupported {
            forge: ForgeKind::Gitly,
            ..
        })
    ));
    assert!(matches!(
        repo.get_file("README.md", None).await,
        Err(Error::NotSupported {
            forge: ForgeKind::Gitly,
            ..
        })
    ));
    assert!(matches!(
        repo.list_releases(&ListReleasesOpts::default()).await,
        Err(Error::NotSupported {
            forge: ForgeKind::Gitly,
            ..
        })
    ));
    assert!(matches!(
        repo.list_workflows().await,
        Err(Error::NotSupported {
            forge: ForgeKind::Gitly,
            ..
        })
    ));
    assert!(matches!(
        repo.merge_pull_request(4, &MergePullRequest::default())
            .await,
        Err(Error::NotSupported {
            forge: ForgeKind::Gitly,
            ..
        })
    ));

    // Owner operations
    let owner = open_owner(
        "https://gitly.example.com/alice",
        ClientOptions::default()
            .with_forge(ForgeKind::Gitly)
            .with_base_url(server.uri()),
    )
    .unwrap();
    assert_eq!(owner.forge(), ForgeKind::Gitly);
    assert_eq!(owner.get_user().await.unwrap().username, "alice");
    assert_eq!(
        owner
            .list_repositories(&ListOwnerReposOpts::default())
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(matches!(
        owner
            .create_repository(&CreateRepoRequest {
                name: "x".into(),
                description: String::new(),
                private: false,
            })
            .await,
        Err(Error::NotSupported {
            forge: ForgeKind::Gitly,
            ..
        })
    ));
}

#[tokio::test]
async fn an_unknown_label_changes_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let req = UpdateIssue {
        state: Some(IssueState::Closed),
        labels: Some(vec!["typo".into()]),
        ..Default::default()
    };
    let refused = gitly_repo(&server).update_issue(1, &req).await;
    assert!(matches!(refused, Err(Error::Validation(_))), "{refused:?}");
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}
