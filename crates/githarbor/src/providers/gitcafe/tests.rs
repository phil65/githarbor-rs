use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use wiremock::matchers::{
    body_bytes, body_partial_json, header, method, path, query_param, query_param_is_missing,
};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{GitCafeOwner, GitCafeRepository, PollConfig, request_key};
use crate::traits::ForgeRepository;
use crate::{
    ClientOptions, CommitStatusState, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DispatchWorkflow, Error,
    FileKind, ForgeKind, GetLatestReleaseOpts, IssueState, IssueStateFilter, ListCommitsOpts,
    ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts,
    ListWorkflowRunsOpts, MergeMethod, MergePullRequest, Owner, PullRequestState,
    PullRequestStateFilter, Repository, ReviewEvent, SearchCodeOpts, SearchCommitsOpts,
    SearchIssuesOpts, SubmitReview, UpdateIssue, UpdatePullRequest, UploadReleaseAsset, open_url,
    parse_owner_url, parse_repo_url,
};

const TOKEN: &str = "cafe-secret";
const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OID_C: &str = "cccccccccccccccccccccccccccccccccccccccc";
const JOB: &str = "gpush_0000000000000000000000000000000000000000000000000000000000000001";

fn fast_poll() -> PollConfig {
    PollConfig {
        initial: Duration::from_millis(5),
        max: Duration::from_millis(10),
        timeout: Duration::from_secs(5),
    }
}

fn opts(server: &MockServer) -> ClientOptions {
    ClientOptions::default()
        .with_base_url(server.uri())
        .with_token(TOKEN)
        .with_cli_credentials(false)
        .with_max_retries(0)
}

fn cafe_provider(server: &MockServer, poll: PollConfig) -> GitCafeRepository {
    let opts = opts(server);
    let repo_ref = parse_repo_url("https://git.cafe/alice/demo", &opts).unwrap();
    GitCafeRepository::new(repo_ref, &opts)
        .unwrap()
        .with_poll_config(poll)
}

fn cafe_repo_with(server: &MockServer, poll: PollConfig) -> Repository {
    Repository::new(Arc::new(cafe_provider(server, poll)))
}

fn cafe_repo(server: &MockServer) -> Repository {
    cafe_repo_with(server, fast_poll())
}

fn cafe_owner(server: &MockServer, authenticated: bool) -> Owner {
    let mut opts = opts(server);
    if !authenticated {
        opts.token = None;
    }
    let owner_ref = parse_owner_url("https://git.cafe/alice", &opts).unwrap();
    let provider = GitCafeOwner::new(owner_ref, &opts)
        .unwrap()
        .with_poll_config(fast_poll());
    Owner::new(Arc::new(provider))
}

fn author(handle: &str) -> Value {
    json!({
        "kind": "local",
        "actorId": format!("act_{handle}"),
        "handle": handle,
        "displayName": format!("{handle} Example"),
        "avatarUrl": null
    })
}

fn repo_json() -> Value {
    json!({
        "id": "repo_demo",
        "name": "demo",
        "visibility": "public",
        "owner": "alice",
        "canReadSettings": true,
        "description": "Coffee-powered forge",
        "homepage": null,
        "topics": ["rust", "git"],
        "defaultBranch": "main",
        "version": 7,
        "archivedAt": null,
        "createdAt": "2026-10-22T19:40:13.374Z",
        "updatedAt": "2026-12-04T17:08:41.803599Z",
        "parent": null
    })
}

fn issue_json(number: u64, state_type: &str, labels: &[&str], version: u64) -> Value {
    let closed_at = if state_type == "completed" {
        json!("2026-11-02T00:00:00Z")
    } else {
        Value::Null
    };
    let labels: Vec<Value> = labels
        .iter()
        .map(|l| json!({"id": format!("label_{l}"), "name": l, "color": "#ff0000"}))
        .collect();
    json!({
        "author": author("alice"),
        "id": format!("issue_{number}"),
        "repoId": "repo_demo",
        "number": number,
        "title": format!("Issue {number}"),
        "description": "Body",
        "version": version,
        "stateType": state_type,
        "priority": 0,
        "closedAt": closed_at,
        "createdAt": "2026-11-01T00:00:00Z",
        "updatedAt": "2026-11-01T00:00:00Z",
        "labels": labels,
        "assignees": [{"id": "act_bob", "actor": author("bob"), "handle": "bob", "displayName": "Bob", "avatarUrl": null}],
        "milestone": {"id": "milestone_1", "number": 1, "title": "M1", "state": "open"},
        "reactionCounts": {"items": [], "truncated": false}
    })
}

fn pull_json(number: u64, state: &str, version: u64) -> Value {
    let merged_at = if state == "merged" {
        json!("2026-11-03T00:00:00Z")
    } else {
        Value::Null
    };
    json!({
        "id": format!("pr_{number}"),
        "number": number,
        "title": format!("PR {number}"),
        "state": state,
        "draft": false,
        "createdAt": "2026-11-01T00:00:00Z",
        "updatedAt": "2026-11-01T00:00:00Z",
        "author": author("alice"),
        "sourceBranch": format!("feature-{number}"),
        "targetBranch": "main",
        "headOid": OID_B,
        "authorActorId": "act_alice",
        "version": version,
        "additions": 3,
        "deletions": 1,
        "changedFiles": 2,
        "mergedAt": merged_at,
        "labels": [],
        "assignees": [],
        "reviewers": [],
        "description": "PR body",
        "repoId": "repo_demo",
        "sourceRepoId": null,
        "sourceRepo": null,
        "isCrossFork": false,
        "observedBaseOid": OID_A,
        "mergeRoute": "native"
    })
}

fn push_status(state: &str, accounted: bool, after: Option<&str>) -> Value {
    let receipt = after.map(|oid| {
        json!({
            "version": 1,
            "pushId": "push_1",
            "actor": {"type": "user", "id": "act_alice", "username": "alice"},
            "refUpdatesCount": 1,
            "refUpdates": [{"ref": "refs/heads/x", "beforeOid": null, "afterOid": oid,
                            "created": true, "deleted": false, "forced": false}],
            "refUpdatesTruncated": false
        })
    });
    json!({
        "id": JOB,
        "repoId": "repo_demo",
        "actorId": "act_alice",
        "state": state,
        "version": 1,
        "effectPermitted": true,
        "cancellationRequested": false,
        "accounted": accounted,
        "native": null,
        "receipt": receipt
    })
}

fn commit_json(oid: &str, message: &str, author_name: &str, ts: i64) -> Value {
    let sig = json!({
        "name": author_name,
        "email": format!("{author_name}@example.com"),
        "timestamp": ts,
        "timezoneOffsetMinutes": 0
    });
    json!({
        "oid": oid,
        "tree": OID_C,
        "parents": [OID_A],
        "parentCount": 1,
        "message": message,
        "summary": message.lines().next().unwrap_or_default(),
        "time": ts,
        "author": sig,
        "committer": sig,
        "verification": {"verified": true, "reason": "valid", "signer": null}
    })
}

fn problem(status: u16, kind: &str, detail: &str) -> ResponseTemplate {
    ResponseTemplate::new(status)
        .insert_header("content-type", "application/problem+json")
        .set_body_json(json!({
            "type": format!("https://cafe.sh/errors/{kind}"),
            "title": kind,
            "status": status,
            "detail": detail
        }))
}

async fn mount_get(server: &MockServer, p: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(p))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

/// Mount `GET /refs?kind=branches&search=<name>` lookups (used to qualify short ref names).
async fn mount_branches(server: &MockServer, branches: &[(&str, &str)]) {
    for (name, oid) in branches {
        Mock::given(method("GET"))
            .and(path("/repos/alice/demo/refs"))
            .and(query_param("kind", "branches"))
            .and(query_param("search", *name))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [branch_json(name, oid, *name == "main")],
                "next": null
            })))
            .mount(server)
            .await;
    }
}

fn label_json(id: &str, name: &str, color: &str, version: u64) -> Value {
    json!({
        "id": id, "repoId": "repo_demo", "name": name, "color": color, "description": null,
        "version": version, "createdAt": "2026-11-01T00:00:00Z", "updatedAt": "2026-11-01T00:00:00Z"
    })
}

#[test]
fn request_keys_are_uuid_v4_and_unique() {
    let a = request_key();
    let b = request_key();
    assert_ne!(a, b);
    for key in [&a, &b] {
        let parts: Vec<&str> = key.split('-').collect();
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(parts[2].starts_with('4'), "{key}");
        assert!(matches!(&parts[3][..1], "8" | "9" | "a" | "b"), "{key}");
        assert!(key.chars().all(|c| c == '-' || c.is_ascii_hexdigit()));
    }
}

#[test]
fn opens_git_cafe_urls_with_gitcafe_provider() {
    let repo = open_url(
        "https://git.cafe/alice/demo/pull/3",
        ClientOptions::default().with_cli_credentials(false),
    )
    .unwrap();
    assert_eq!(repo.forge(), ForgeKind::GitCafe);
    assert_eq!(repo.owner(), "alice");
    assert_eq!(repo.name(), "demo");
}

#[tokio::test]
async fn repo_info_owner_user_and_capabilities() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/"))
        .and(header("authorization", "Bearer cafe-secret"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ratelimit", "\"api\";r=990;t=30")
                .insert_header("ratelimit-policy", "\"api\";q=1000;w=60")
                .set_body_json(repo_json()),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/issues/"))
        .and(query_param("statuses", "open"))
        .and(query_param("limit", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [issue_json(1, "backlog", &[], 0)],
            "next": "c1",
            "total": 12
        })))
        .mount(&server)
        .await;
    mount_get(
        &server,
        "/explore/owners/alice",
        json!({
            "actorId": "act_alice", "handle": "alice", "displayName": "Alice Example",
            "bio": "Barista", "location": "Berlin", "company": null,
            "websiteUrl": "https://alice.example", "avatarUrl": "https://cdn.example/a.png",
            "kind": "user", "app": null
        }),
    )
    .await;

    let repo = cafe_repo(&server);
    assert_eq!(repo.forge(), ForgeKind::GitCafe);
    let caps = repo.capabilities();
    assert!(caps.workflows && caps.releases && caps.code_search && caps.commit_search);
    assert!(caps.review_comments);
    assert!(!caps.languages);

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.full_name, "alice/demo");
    assert_eq!(info.description.as_deref(), Some("Coffee-powered forge"));
    assert_eq!(info.default_branch, "main");
    assert!(!info.private && !info.fork && !info.archived);
    assert_eq!(info.open_issues_count, 12);
    assert_eq!(info.topics, ["rust", "git"]);
    assert_eq!(info.html_url, "https://git.cafe/alice/demo");
    assert_eq!(
        info.clone_url.as_deref(),
        Some("https://git.cafe/alice/demo.git")
    );
    assert_eq!(info.edit_base_uri, "blob/main/");
    assert!(info.created_at.is_some() && info.updated_at.is_some());

    let rl = repo.get_rate_limit().await.unwrap().unwrap();
    assert_eq!((rl.limit, rl.remaining), (1000, 990));

    let user = repo.get_owner_user().await.unwrap();
    assert_eq!(user.username, "alice");
    assert_eq!(user.name.as_deref(), Some("Alice Example"));
    assert_eq!(user.blog.as_deref(), Some("https://alice.example"));
    assert_eq!(user.url.as_deref(), Some("https://git.cafe/alice"));

    let unsupported = [
        repo.get_languages().await.err(),
        repo.get_contributors(&Default::default()).await.err(),
        repo.list_workflows().await.err(),
        repo.get_workflow("ci.yml").await.err(),
        repo.list_workflow_artifacts("run").await.err(),
        repo.download_workflow_artifact("a").await.err(),
    ];
    for res in unsupported {
        assert!(matches!(
            res,
            Some(Error::NotSupported {
                forge: ForgeKind::GitCafe,
                ..
            })
        ));
    }
}

#[tokio::test]
async fn maps_problem_json_errors() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/issues/404"))
        .respond_with(problem(
            404,
            "not-found",
            "The requested resource was not found.",
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls/401"))
        .respond_with(problem(
            401,
            "authentication-required",
            "Valid credentials are required.",
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/releases/latest"))
        .respond_with(
            problem(429, "rate-limit-exceeded", "Slow down.").insert_header("retry-after", "17"),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/labels"))
        .respond_with(problem(409, "conflict", "A label with this name exists."))
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    match repo.get_issue(404).await {
        Err(Error::NotFound(msg)) => assert!(msg.contains("not found"), "{msg}"),
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(
        repo.get_pull_request(401).await,
        Err(Error::Auth(_))
    ));
    match repo.get_latest_release(&Default::default()).await {
        Err(Error::RateLimited { reset_at, message }) => {
            assert_eq!(message, "Slow down.");
            assert!(reset_at.is_some());
        }
        other => panic!("unexpected {other:?}"),
    }
    let conflict = repo
        .create_label(&CreateLabel {
            name: "bug".into(),
            color: "ff0000".into(),
            description: None,
        })
        .await;
    assert!(matches!(conflict, Err(Error::Validation(m)) if m.contains("exists")));
}

fn branch_json(name: &str, oid: &str, head: bool) -> Value {
    json!({
        "name": name, "oid": oid, "isHead": head, "annotated": false,
        "targetCommit": {"oid": oid, "summary": format!("tip of {name}"), "committedAt": 1_793_146_531,
                         "author": {"name": "Alice", "email": "alice@example.com"}},
        "verification": null
    })
}

#[tokio::test]
async fn branches_and_tags_follow_cursor_pagination() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/refs"))
        .and(query_param("kind", "branches"))
        .and(query_param_is_missing("after"))
        .and(query_param_is_missing("search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [branch_json("dev", OID_B, false)],
            "next": "page2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/refs"))
        .and(query_param("kind", "branches"))
        .and(query_param("after", "page2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [branch_json("main", OID_A, true)],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/refs"))
        .and(query_param("kind", "branches"))
        .and(query_param("search", "main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [branch_json("main-old", OID_C, false), branch_json("main", OID_A, true)],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/refs"))
        .and(query_param("kind", "tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [{
                "name": "v1.0.0", "oid": OID_C, "isHead": false, "annotated": true,
                "targetCommit": {"oid": OID_A, "summary": "release", "committedAt": 1_793_146_531,
                                 "author": {"name": "Alice", "email": "alice@example.com"}},
                "verification": {"verified": true, "reason": "valid", "signer": null}
            }],
            "next": null
        })))
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let branches = repo.list_branches().await.unwrap();
    assert_eq!(
        branches.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(),
        ["dev", "main"]
    );
    assert!(branches[1].default);
    assert_eq!(
        branches[0].last_commit_message.as_deref(),
        Some("tip of dev")
    );

    let main = repo.get_branch("main").await.unwrap();
    assert_eq!(main.sha, OID_A);
    assert!(main.last_commit_date.is_some());

    let tags = repo.list_tags().await.unwrap();
    assert_eq!(tags[0].name, "v1.0.0");
    assert_eq!(tags[0].sha, OID_A, "tags point at their target commit");
    assert!(tags[0].verified);
    let tag = repo.get_tag("v1.0.0").await.unwrap();
    assert_eq!(tag.sha, OID_A);
    assert!(matches!(repo.get_tag("v9").await, Err(Error::NotFound(_))));
}

#[tokio::test]
async fn create_branch_polls_ref_creation_job() {
    let server = MockServer::start().await;
    mount_get(&server, "/repos/alice/demo/", repo_json()).await;
    mount_branches(&server, &[("main", OID_A)]).await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/commit"))
        .and(query_param("ref", "refs/heads/main"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(OID_A, "tip", "Alice", 1)),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/refs/creations/"))
        .and(body_partial_json(json!({
            "ref": "refs/heads/feat/cafe",
            "oid": OID_A,
            "expectedVersion": 7
        })))
        .respond_with(
            ResponseTemplate::new(202).set_body_json(push_status("admitted", false, None)),
        )
        .expect(1)
        .mount(&server)
        .await;
    let job_path = format!("/repos/alice/demo/refs/creations/{JOB}");
    Mock::given(method("GET"))
        .and(path(job_path.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(push_status(
            "receiving",
            false,
            None,
        )))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(job_path.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(push_status(
            "succeeded",
            false,
            Some(OID_A),
        )))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(job_path.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(push_status(
            "succeeded",
            true,
            Some(OID_A),
        )))
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let branch = repo.create_branch("feat/cafe", "main").await.unwrap();
    assert_eq!(branch.name, "feat/cafe");
    assert_eq!(branch.sha, OID_A);

    let requests = server.received_requests().await.unwrap();
    let polls = requests.iter().filter(|r| r.url.path() == job_path).count();
    assert_eq!(polls, 3, "polls until succeeded and accounted");
    let post = requests
        .iter()
        .find(|r| r.method == wiremock::http::Method::POST)
        .unwrap();
    let body: Value = serde_json::from_slice(&post.body).unwrap();
    assert_eq!(body["requestKey"].as_str().unwrap().len(), 36);
}

#[tokio::test]
async fn failed_and_stuck_push_jobs_return_errors() {
    let server = MockServer::start().await;
    mount_get(&server, "/repos/alice/demo/", repo_json()).await;
    let mut failed = push_status("failed", false, None);
    failed["native"] =
        json!({"state": "conflict", "failure": {"code": "ref_exists"}, "message": "ref exists"});
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/refs/creations/"))
        .and(body_partial_json(json!({"ref": "refs/heads/taken"})))
        .respond_with(ResponseTemplate::new(202).set_body_json(failed))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/refs/creations/"))
        .and(body_partial_json(json!({"ref": "refs/heads/slow"})))
        .respond_with(
            ResponseTemplate::new(202).set_body_json(push_status("admitted", false, None)),
        )
        .mount(&server)
        .await;
    mount_get(
        &server,
        &format!("/repos/alice/demo/refs/creations/{JOB}"),
        push_status("receiving", false, None),
    )
    .await;

    let repo = cafe_repo_with(
        &server,
        PollConfig {
            initial: Duration::from_millis(5),
            max: Duration::from_millis(5),
            timeout: Duration::from_millis(60),
        },
    );
    match repo.create_branch("taken", OID_A).await {
        Err(Error::Validation(msg)) => {
            assert!(
                msg.contains("failed") && msg.contains("ref_exists"),
                "{msg}"
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    match repo.create_branch("slow", OID_A).await {
        Err(Error::Validation(msg)) => assert!(msg.contains("did not finish"), "{msg}"),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn commits_compare_and_status() {
    let server = MockServer::start().await;
    mount_branches(&server, &[("main", OID_C), ("dev", OID_B)]).await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/commits"))
        .and(query_param("ref", "refs/heads/main"))
        .and(query_param_is_missing("after"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [commit_json(OID_C, "Fix bug in parser", "Bob", 1_796_000_000)],
            "next": "c2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/commits"))
        .and(query_param("after", "c2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [commit_json(OID_B, "Add feature", "Alice", 1_795_000_000)],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/commit"))
        .and(query_param("oid", OID_B))
        .respond_with(ResponseTemplate::new(200).set_body_json(commit_json(
            OID_B,
            "Add feature",
            "Alice",
            1_795_000_000,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/commit"))
        .and(query_param("ref", "refs/heads/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(commit_json(OID_C, "tip", "Bob", 1)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/compare"))
        .and(query_param("base", "refs/heads/main"))
        .and(query_param("head", "refs/heads/dev"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "next": null, "base": OID_A, "head": OID_B,
            "items": [
                {"path": "src/lib.rs", "status": "modified", "additions": 2, "deletions": 1},
                {"path": "logo.png", "status": "added", "binary": true}
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/compare/files"))
        .and(body_partial_json(json!({
            "base": "refs/heads/main", "baseOid": OID_A,
            "head": "refs/heads/dev", "headOid": OID_B, "paths": ["src/lib.rs"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "base": OID_A, "head": OID_B,
            "items": [{"path": "src/lib.rs", "status": "modified", "hunks": [{
                "oldStart": 1, "oldLines": 2, "newStart": 1, "newLines": 3,
                "lines": [
                    {"origin": " ", "content": "fn a() {}\n"},
                    {"origin": "-", "content": "fn b() {}\n"},
                    {"origin": "+", "content": "fn b() { todo!() }\n"},
                    {"origin": "+", "content": "fn c() {}"}
                ]
            }]}]
        })))
        .mount(&server)
        .await;
    let checks_path = format!("/repos/alice/demo/commits/{OID_C}/checks");
    Mock::given(method("GET"))
        .and(path(checks_path.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "commitOid": OID_C,
            "items": [
                {"id": "checkrun_1", "provider": "gitcafe", "name": "CI / test", "status": "completed",
                 "conclusion": "failure", "detailsUrl": "https://git.cafe/alice/demo/actions/runs/r1",
                 "summary": null, "runId": null, "publication": null, "version": null},
                {"id": "checkrun_2", "provider": "external", "name": "lint", "status": "in_progress",
                 "conclusion": null, "detailsUrl": null, "summary": "running", "runId": null,
                 "publication": null, "version": null}
            ],
            "next": null, "unstarted": [],
            "summary": {"state": "failure", "total": 2, "pending": 1, "failing": 1, "successful": 0, "skipped": 0}
        })))
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let all = repo
        .list_commits(&ListCommitsOpts {
            branch: Some("main".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(
        all[0].url.as_deref(),
        Some(format!("https://git.cafe/alice/demo/commit/{OID_C}").as_str())
    );
    assert!(all[0].verified);
    assert_eq!(all[0].parents, [OID_A]);

    let by_alice = repo
        .list_commits(&ListCommitsOpts {
            branch: Some("main".into()),
            author: Some("alice".into()),
            limit: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(by_alice[0].sha, OID_B);
    assert!(matches!(
        repo.list_commits(&ListCommitsOpts {
            path: Some("src".into()),
            ..Default::default()
        })
        .await,
        Err(Error::NotSupported { .. })
    ));

    let found = repo
        .search_commits(
            "PARSER",
            &SearchCommitsOpts {
                branch: Some("main".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].sha, OID_C);

    let commit = repo.get_commit(OID_B).await.unwrap();
    assert_eq!(commit.message, "Add feature");
    assert_eq!(
        commit.author.unwrap().email.as_deref(),
        Some("Alice@example.com")
    );

    let cmp = repo.compare_branches("main", "dev").await.unwrap();
    assert_eq!(cmp.files.len(), 2);
    assert_eq!(cmp.total_additions, 2);
    assert_eq!(
        cmp.files[0].patch.as_deref(),
        Some("@@ -1,2 +1,3 @@\n fn a() {}\n-fn b() {}\n+fn b() { todo!() }\n+fn c() {}\n")
    );
    assert!(cmp.files[1].patch.is_none());
    assert!(matches!(
        repo.compare_branches(OID_A, "dev").await,
        Err(Error::Validation(_))
    ));
    assert!(matches!(
        repo.compare_branches("main", "nope").await,
        Err(Error::NotFound(_))
    ));

    let status = repo.get_commit_status("main").await.unwrap();
    assert_eq!(status.sha, OID_C);
    assert_eq!(status.state, CommitStatusState::Failure);
    assert_eq!(status.checks.len(), 2);
    assert_eq!(status.checks[0].state, CommitStatusState::Failure);
    assert_eq!(status.checks[1].state, CommitStatusState::Pending);
}

#[tokio::test]
async fn files_tree_and_code_search() {
    let server = MockServer::start().await;
    mount_branches(&server, &[("main", OID_A)]).await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/refs"))
        .and(query_param("kind", "tags"))
        .and(query_param("search", "v1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [{"name": "v1", "oid": OID_C, "isHead": false, "annotated": false,
                       "targetCommit": null, "verification": null}],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/refs"))
        .and(query_param("search", "v1"))
        .and(query_param("kind", "branches"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"items": [], "next": null})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/blob"))
        .and(query_param("path", "README.md"))
        .and(query_param("ref", "refs/tags/v1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "commit": OID_C, "oid": OID_A, "path": "README.md", "size": 3, "binary": false, "content": "old"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/blob"))
        .and(query_param("path", "README.md"))
        .and(query_param("ref", "refs/heads/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "commit": OID_A, "oid": OID_B, "path": "README.md", "size": 6, "binary": false, "content": "# Demo"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/blob"))
        .and(query_param("path", "logo.png"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "commit": OID_A, "oid": OID_C, "path": "logo.png", "size": 4, "binary": true, "content": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/raw"))
        .and(query_param("path", "logo.png"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0x89, b'P', b'N', b'G']))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/blob"))
        .and(query_param("path", "big.bin"))
        .respond_with(problem(413, "too-large", "File too large."))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/raw"))
        .and(query_param("path", "big.bin"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![1, 2, 3]))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/tree"))
        .and(query_param_is_missing("path"))
        .and(query_param("ref", "refs/heads/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "oid": OID_A,
            "items": [
                {"name": "src", "path": "src", "oid": OID_B, "mode": 16384, "kind": "tree"},
                {"name": "README.md", "path": "README.md", "oid": OID_C, "mode": 33188, "kind": "blob"}
            ],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/tree"))
        .and(query_param("path", "src"))
        .and(query_param("oid", OID_A))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "oid": OID_A,
            "items": [{"name": "lib.rs", "path": "src/lib.rs", "oid": OID_C, "mode": "100644", "kind": "blob"}],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/search"))
        .and(query_param("pattern", "fn main"))
        .and(query_param("maxMatches", "1000"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ref": "HEAD", "commit": OID_A, "truncated": false,
            "matches": [
                {"lineNumber": 4, "line": "fn main() {", "path": "src/main.rs", "contextBefore": [], "contextAfter": []},
                {"lineNumber": 1, "line": "fn main", "path": "docs/notes.md", "contextBefore": [], "contextAfter": []}
            ]
        })))
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let readme = repo.get_file("README.md", Some("main")).await.unwrap();
    assert_eq!(readme.text().unwrap(), "# Demo");
    assert_eq!(readme.sha.as_deref(), Some(OID_B));
    let tagged = repo.get_file("README.md", Some("v1")).await.unwrap();
    assert_eq!(
        tagged.text().unwrap(),
        "old",
        "short tag names resolve to refs/tags/"
    );

    let logo = repo.get_file("logo.png", None).await.unwrap();
    assert_eq!(logo.bytes, [0x89, b'P', b'N', b'G']);
    assert_eq!(logo.sha.as_deref(), Some(OID_C));

    let big = repo.get_file("big.bin", None).await.unwrap();
    assert_eq!(big.bytes, [1, 2, 3]);
    assert!(big.sha.is_none());

    let flat = repo.list_tree("", Some("main"), false).await.unwrap();
    assert_eq!(flat.len(), 2);
    assert_eq!(flat[0].kind, FileKind::Dir);
    let deep = repo.list_tree("/", Some("main"), true).await.unwrap();
    assert_eq!(
        deep.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
        ["src", "README.md", "src/lib.rs"]
    );

    let hits = repo
        .search_code(
            "fn main",
            &SearchCodeOpts {
                extension: Some("rs".into()),
                limit: Some(5),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "main.rs");
    assert_eq!(hits[0].line, Some(4));
    assert_eq!(
        hits[0].url.as_deref(),
        Some(format!("https://git.cafe/alice/demo/blob/{OID_A}/src/main.rs#L4").as_str())
    );
}

#[tokio::test]
async fn issues_list_search_create_update() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/issues/"))
        .and(query_param("statuses", "open"))
        .and(query_param_is_missing("after"))
        .and(query_param_is_missing("q"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [issue_json(1, "backlog", &["bug"], 0), issue_json(2, "started", &["docs"], 0)],
            "next": "p2", "total": 3
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/issues/"))
        .and(query_param("after", "p2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [issue_json(3, "triage", &["bug", "ui"], 0)],
            "next": null, "total": 3
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/issues/"))
        .and(query_param("q", "crash"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [issue_json(9, "completed", &[], 0)], "next": null, "total": 1
        })))
        .mount(&server)
        .await;
    mount_get(
        &server,
        "/repos/alice/demo/labels",
        json!({
            "items": [label_json("label_bug", "bug", "#ff0000", 2), label_json("label_ui", "UI", "#00ff00", 1)],
            "next": null
        }),
    )
    .await;
    mount_get(
        &server,
        "/users/bob",
        json!({"actorId": "act_bob", "handle": "bob", "displayName": "Bob"}),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/issues/"))
        .and(body_partial_json(json!({
            "title": "New", "description": "Body",
            "labelIds": ["label_bug", "label_ui"], "assigneeIds": ["act_bob"]
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "author": author("alice"), "id": "issue_5", "repoId": "repo_demo", "number": 5, "title": "New",
            "description": "Body", "version": 0, "stateType": "triage", "priority": 0,
            "createdAt": "2026-11-01T00:00:00Z", "updatedAt": "2026-11-01T00:00:00Z"
        })))
        .expect(1)
        .mount(&server)
        .await;
    mount_get(
        &server,
        "/repos/alice/demo/issues/5",
        issue_json(5, "triage", &["bug", "UI"], 3),
    )
    .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/alice/demo/issues/5"))
        .and(body_partial_json(
            json!({"expectedVersion": 3, "title": "Renamed"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(
            5,
            "triage",
            &["bug", "UI"],
            4,
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/issues/5/close"))
        .and(body_partial_json(json!({"expectedVersion": 4})))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(
            5,
            "completed",
            &["bug", "UI"],
            5,
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/alice/demo/issues/5/labels"))
        .and(body_partial_json(
            json!({"expectedVersion": 5, "labelIds": ["label_ui"]}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "version": 6, "items": [{"id": "label_ui", "name": "UI", "color": "#00ff00", "description": null}]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/alice/demo/issues/5/assignees"))
        .and(body_partial_json(
            json!({"expectedVersion": 6, "actorIds": ["act_bob"]}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"version": 7, "items": []})))
        .expect(1)
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let open = repo.list_issues(&ListIssuesOpts::default()).await.unwrap();
    assert_eq!(open.len(), 3);
    assert_eq!(open[0].state, IssueState::Open);
    assert_eq!(open[0].milestone.as_deref(), Some("M1"));
    assert_eq!(open[0].assignees[0].username, "bob");
    assert_eq!(open[0].labels[0].color, "ff0000");
    assert_eq!(
        open[0].url.as_deref(),
        Some("https://git.cafe/alice/demo/issues/1")
    );

    let bugs = repo
        .list_issues(&ListIssuesOpts {
            labels: vec!["BUG".into()],
            limit: Some(5),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        bugs.iter().map(|i| i.number).collect::<Vec<_>>(),
        [1, 3],
        "client-side label filter across pages"
    );

    let found = repo
        .search_issues("crash", &SearchIssuesOpts::default())
        .await
        .unwrap();
    assert_eq!(found[0].state, IssueState::Closed);
    assert!(found[0].closed_at.is_some());

    let mut req = CreateIssue::new("New", "Body");
    req.labels = vec!["bug".into(), "ui".into()];
    req.assignees = vec!["@bob".into()];
    let created = repo.create_issue(&req).await.unwrap();
    assert_eq!(created.number, 5);
    assert_eq!(created.labels.len(), 2);

    let unknown = repo
        .create_issue(&CreateIssue {
            labels: vec!["nope".into()],
            ..CreateIssue::new("x", "y")
        })
        .await;
    assert!(matches!(unknown, Err(Error::Validation(m)) if m.contains("nope")));

    repo.update_issue(
        5,
        &UpdateIssue {
            title: Some("Renamed".into()),
            state: Some(IssueState::Closed),
            labels: Some(vec!["ui".into()]),
            assignees: Some(vec!["bob".into()]),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // A label that does not exist changes nothing.
    let writes = async || {
        let requests = server.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|r| r.method.as_str() != "GET")
            .count()
    };
    let before = writes().await;
    let req = UpdateIssue {
        title: Some("Renamed again".into()),
        labels: Some(vec!["nope".into()]),
        ..Default::default()
    };
    let unknown = repo.update_issue(5, &req).await;
    assert!(matches!(unknown, Err(Error::Validation(m)) if m.contains("nope")));
    assert_eq!(writes().await, before);
}

fn issue_comment_json(id: &str, body: &str, version: u64) -> Value {
    json!({
        "author": author("alice"), "id": id, "issueId": "issue_1", "repoId": "repo_demo",
        "authorActorId": "act_alice", "body": body, "version": version,
        "createdAt": "2026-11-01T00:00:00Z", "updatedAt": "2026-11-01T00:00:00Z",
        "hiddenAt": null, "hiddenReason": null,
        "capabilities": {"edit": true, "delete": true, "hide": false, "unhide": false}
    })
}

fn reaction_receipt(id: &str, kind: &str, subject: &str, emoji: &str) -> Value {
    json!({
        "id": id, "repoId": "repo_demo", "subject": {"kind": kind, "id": subject},
        "emoji": {"kind": "unicode", "value": emoji}, "actorId": "act_alice",
        "createdAt": "2026-11-01T00:00:00Z"
    })
}

#[tokio::test]
async fn issue_comments_and_reactions() {
    let server = MockServer::start().await;
    mount_get(
        &server,
        "/repos/alice/demo/issues/1/comments/",
        json!({"items": [issue_comment_json("icomment_1", "First", 2)], "next": null}),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/issues/1/comments/"))
        .and(body_partial_json(json!({"body": "Hello"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(issue_comment_json(
            "icomment_2",
            "Hello",
            0,
        )))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/alice/demo/issues/1/comments/icomment_1"))
        .and(body_partial_json(
            json!({"body": "Edited", "expectedVersion": 2}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_comment_json(
            "icomment_1",
            "Edited",
            3,
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/alice/demo/issues/1/comments/icomment_1"))
        .and(body_partial_json(json!({"expectedVersion": 2})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    mount_get(
        &server,
        "/repos/alice/demo/issues/1",
        issue_json(1, "backlog", &[], 0),
    )
    .await;
    mount_get(
        &server,
        "/repos/alice/demo/issues/1/reactions/",
        json!({
            "items": [
                {"subject": {"kind": "issue", "id": "issue_1"}, "emoji": {"kind": "unicode", "value": "\u{1F44D}"},
                 "count": 2, "viewerReactionId": "reaction_mine", "reactors": [author("alice"), author("bob")]},
                {"subject": {"kind": "issue", "id": "issue_1"}, "emoji": {"kind": "unicode", "value": "\u{2764}\u{FE0F}"},
                 "count": 1, "viewerReactionId": "reaction_heart", "reactors": [author("alice")]},
                {"subject": {"kind": "issue_comment", "id": "icomment_1"}, "emoji": {"kind": "unicode", "value": "\u{1F680}"},
                 "count": 1, "viewerReactionId": null, "reactors": [author("bob")]}
            ],
            "next": null
        }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/issues/1/reactions/"))
        .and(body_partial_json(json!({
            "subject": {"kind": "issue", "id": "issue_1"},
            "emoji": {"kind": "unicode", "value": "\u{1F389}"}
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(reaction_receipt(
            "reaction_new",
            "issue",
            "issue_1",
            "\u{1F389}",
        )))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/issues/1/reactions/"))
        .and(body_partial_json(
            json!({"subject": {"kind": "issue_comment", "id": "icomment_1"}}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(reaction_receipt(
            "reaction_c",
            "issue_comment",
            "icomment_1",
            "\u{1F440}",
        )))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/alice/demo/issues/1/reactions/reaction_mine"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let comments = repo.list_issue_comments(1).await.unwrap();
    assert_eq!(comments[0].id, "icomment_1");
    assert_eq!(comments[0].author.username, "alice");
    assert_eq!(
        comments[0].url.as_deref(),
        Some("https://git.cafe/alice/demo/issues/1#comment-icomment_1")
    );
    let added = repo.add_issue_comment(1, "Hello").await.unwrap();
    assert_eq!(added.id, "icomment_2");
    let edited = repo
        .update_issue_comment(1, "icomment_1", "Edited")
        .await
        .unwrap();
    assert_eq!(edited.body, "Edited");
    repo.delete_issue_comment(1, "icomment_1").await.unwrap();
    assert!(matches!(
        repo.update_issue_comment(1, "missing", "x").await,
        Err(Error::NotFound(_))
    ));

    let reactions = repo.list_issue_reactions(1).await.unwrap();
    assert_eq!(
        reactions.len(),
        3,
        "one entry per reactor, issue subject only"
    );
    assert_eq!(reactions[0].content, "+1");
    assert_eq!(reactions[2].content, "heart");
    assert_eq!(reactions[2].id.as_deref(), Some("reaction_heart"));

    let added = repo.add_issue_reaction(1, "tada").await.unwrap();
    assert_eq!(added.content, "hooray");
    assert_eq!(added.id.as_deref(), Some("reaction_new"));
    repo.remove_issue_reaction(1, "thumbsup").await.unwrap();

    let comment_reactions = repo
        .list_comment_reactions(1, "icomment_1", false)
        .await
        .unwrap();
    assert_eq!(comment_reactions.len(), 1);
    assert_eq!(comment_reactions[0].content, "rocket");
    let r = repo
        .add_comment_reaction(1, "icomment_1", "eyes", false)
        .await
        .unwrap();
    assert_eq!(r.content, "eyes");
    // The viewer has no rocket reaction on the comment.
    assert!(matches!(
        repo.remove_comment_reaction(1, "icomment_1", "rocket", false)
            .await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn pull_requests_read_create_update() {
    let server = MockServer::start().await;
    mount_get(&server, "/repos/alice/demo/", repo_json()).await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls/"))
        .and(query_param("state", "open"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [pull_json(1, "open", 1), pull_json(2, "open", 1)], "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls/"))
        .and(query_param_is_missing("state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [pull_json(1, "open", 1), pull_json(3, "merged", 4), pull_json(4, "closed", 2)],
            "next": null
        })))
        .mount(&server)
        .await;
    mount_get(
        &server,
        "/repos/alice/demo/pulls/3",
        pull_json(3, "merged", 4),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/"))
        .and(body_partial_json(json!({
            "repo": "repo_demo", "source": "feature-7", "target": "main",
            "title": "Add cafe", "description": "Body"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull_json(7, "open", 1)))
        .expect(1)
        .mount(&server)
        .await;
    let mut draft = pull_json(7, "open", 2);
    draft["draft"] = json!(true);
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/7/draft"))
        .and(body_partial_json(json!({"expectedVersion": 1})))
        .respond_with(ResponseTemplate::new(200).set_body_json(draft))
        .expect(1)
        .mount(&server)
        .await;
    mount_get(
        &server,
        "/repos/alice/demo/pulls/7",
        pull_json(7, "open", 2),
    )
    .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/alice/demo/pulls/7"))
        .and(body_partial_json(
            json!({"expectedVersion": 2, "title": "Renamed", "targetBranch": "dev"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull_json(7, "open", 3)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/7/close"))
        .and(body_partial_json(json!({"expectedVersion": 3})))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull_json(7, "closed", 4)))
        .expect(1)
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let open = repo
        .list_pull_requests(&ListPullRequestsOpts::default())
        .await
        .unwrap();
    assert_eq!(open.len(), 2);
    assert_eq!(open[0].source_branch, "feature-1");
    assert_eq!(
        open[0].url.as_deref(),
        Some("https://git.cafe/alice/demo/pull/1")
    );

    let closed = repo
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::Closed,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(closed.iter().map(|p| p.number).collect::<Vec<_>>(), [3, 4]);
    let by_head = repo
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::All,
            head_branch: Some("feature-4".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(by_head.len(), 1);

    let merged = repo.get_pull_request(3).await.unwrap();
    assert_eq!(merged.state, PullRequestState::Merged);
    assert!(merged.merged_at.is_some());
    assert_eq!(merged.body, "PR body");
    assert_eq!((merged.additions, merged.changed_files), (Some(3), Some(2)));

    let created = repo
        .create_pull_request(&CreatePullRequest {
            title: "Add cafe".into(),
            body: "Body".into(),
            head_branch: "feature-7".into(),
            base_branch: "main".into(),
            draft: true,
        })
        .await
        .unwrap();
    assert!(created.draft);

    let updated = repo
        .update_pull_request(
            7,
            &UpdatePullRequest {
                title: Some("Renamed".into()),
                base_branch: Some("dev".into()),
                state: Some(IssueState::Closed),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.state, PullRequestState::Closed);
}

#[tokio::test]
async fn pull_request_files_diff_and_review() {
    let server = MockServer::start().await;
    mount_get(
        &server,
        "/repos/alice/demo/pulls/5",
        pull_json(5, "open", 9),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls/5/changes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "pr_5", "version": 9, "headOid": OID_B, "baseOid": OID_A, "comparisonBaseOid": OID_A,
            "items": [
                {"path": "new.txt", "status": "added", "additions": 1, "deletions": 0},
                {"path": "old.txt", "status": "deleted", "additions": 0, "deletions": 1},
                {"path": "bin.dat", "status": "modified", "binary": true}
            ],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/5/diff-files"))
        .and(body_partial_json(
            json!({"paths": ["new.txt", "old.txt"], "expectedVersion": 9}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "pr_5", "version": 9, "headOid": OID_B, "baseOid": OID_A, "comparisonBaseOid": OID_A,
            "items": [
                {"path": "new.txt", "status": "added", "hunks": [{"oldStart": 0, "oldLines": 0, "newStart": 1, "newLines": 1,
                  "lines": [{"origin": "+", "content": "hello\n"}]}]},
                {"path": "old.txt", "status": "deleted", "hunks": [{"oldStart": 1, "oldLines": 1, "newStart": 0, "newLines": 0,
                  "lines": [{"origin": "-", "content": "bye\n"}]}]}
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/5/reviews"))
        .and(body_partial_json(json!({
            "verdict": "request_changes", "body": "Please fix", "commitOid": OID_B, "expectedVersion": 9
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "author": author("bob"), "id": "review_1", "commitOid": OID_B, "verdict": "request_changes",
            "submittedPullVersion": 10
        })))
        .expect(1)
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let files = repo.list_pr_files(5).await.unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!(files[0].status, "added");
    assert_eq!(files[0].patch.as_deref(), Some("@@ -0,0 +1,1 @@\n+hello\n"));
    assert!(files[2].patch.is_none());

    let diff = repo.get_pr_diff(5).await.unwrap();
    assert_eq!(
        diff,
        "diff --git a/new.txt b/new.txt\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,1 @@\n+hello\n\
         diff --git a/old.txt b/old.txt\n--- a/old.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-bye\n\
         diff --git a/bin.dat b/bin.dat\nBinary files a/bin.dat and b/bin.dat differ\n"
    );

    let review = repo
        .submit_pr_review(
            5,
            &SubmitReview::new(ReviewEvent::RequestChanges, "Please fix"),
        )
        .await
        .unwrap();
    assert_eq!(review.id, "review_1");
    assert_eq!(review.author.username, "bob");
    let posted = server.received_requests().await.unwrap();
    let review_req = posted
        .iter()
        .find(|r| r.url.path() == "/repos/alice/demo/pulls/5/reviews")
        .unwrap();
    let body: Value = serde_json::from_slice(&review_req.body).unwrap();
    assert_eq!(body["requestId"].as_str().unwrap().len(), 36);
}

fn pr_comment_json(
    id: &str,
    thread: &str,
    body: &str,
    file: Option<&str>,
    resolved: bool,
) -> Value {
    let resolved_at = if resolved {
        json!("2026-11-02T00:00:00Z")
    } else {
        Value::Null
    };
    json!({
        "id": id, "threadId": thread, "reviewId": null, "authorActorId": "act_alice", "author": author("alice"),
        "body": body, "version": 4, "createdAt": "2026-11-01T00:00:00Z", "updatedAt": "2026-11-01T00:00:00Z",
        "path": file, "line": file.map(|_| 12), "side": file.map(|_| "right"), "commitOid": file.map(|_| OID_B),
        "resolvedAt": resolved_at, "hiddenAt": null, "deletedAt": null, "resolvedBy": null,
        "capabilities": {"edit": true, "hide": false, "unhide": false, "delete": true, "resolve": true, "unresolve": true}
    })
}

#[tokio::test]
async fn pull_request_comments_and_review_threads() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls/5/comments/"))
        .and(query_param("filter", "general"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [pr_comment_json("prcomment_g", "prcomment_g", "LGTM", None, false)],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls/5/comments/"))
        .and(query_param("filter", "inline"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [
                pr_comment_json("prcomment_t1", "prcomment_t1", "Nit", Some("src/lib.rs"), true),
                pr_comment_json("prcomment_t2", "prcomment_t2", "Why?", Some("src/main.rs"), false),
                pr_comment_json("prcomment_r1", "prcomment_t1", "Fixed", Some("src/lib.rs"), false)
            ],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/5/comments/"))
        .and(body_partial_json(json!({
            "body": "Inline", "path": "src/lib.rs", "line": 3, "side": "right", "commitOid": OID_B
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(pr_comment_json(
            "prcomment_new",
            "prcomment_new",
            "Inline",
            Some("src/lib.rs"),
            false,
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(
            "/repos/alice/demo/pulls/5/comments/prcomment_t2/replies",
        ))
        .and(body_partial_json(json!({"body": "Because"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(pr_comment_json(
            "prcomment_r2",
            "prcomment_t2",
            "Because",
            Some("src/main.rs"),
            false,
        )))
        .mount(&server)
        .await;
    mount_get(
        &server,
        "/repos/alice/demo/pulls/5/comments/prcomment_t2/detail",
        pr_comment_json(
            "prcomment_t2",
            "prcomment_t2",
            "Why?",
            Some("src/main.rs"),
            false,
        ),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(
            "/repos/alice/demo/pulls/5/comments/prcomment_t2/resolve",
        ))
        .and(body_partial_json(json!({"expectedVersion": 4})))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_comment_json(
            "prcomment_t2",
            "prcomment_t2",
            "Why?",
            Some("src/main.rs"),
            true,
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/alice/demo/pulls/5/comments/prcomment_t2"))
        .and(body_partial_json(
            json!({"body": "Why not?", "expectedVersion": 4}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_comment_json(
            "prcomment_t2",
            "prcomment_t2",
            "Why not?",
            Some("src/main.rs"),
            false,
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/alice/demo/pulls/5/comments/prcomment_t2"))
        .and(body_partial_json(json!({"expectedVersion": 4})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "prcomment_t2", "threadId": "prcomment_t2", "version": 5,
            "hiddenAt": null, "deletedAt": "2026-11-03T00:00:00Z"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let general = repo.list_pr_comments(5).await.unwrap();
    assert_eq!(general.len(), 1);
    assert_eq!(general[0].body, "LGTM");
    assert!(general[0].reply_to.is_none());

    let threads = repo.list_pr_review_threads(5).await.unwrap();
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].id, "prcomment_t1");
    assert!(threads[0].is_resolved);
    assert_eq!(threads[0].comments.len(), 2);
    assert_eq!(
        threads[0].comments[1].reply_to.as_deref(),
        Some("prcomment_t1")
    );
    assert_eq!(threads[1].path.as_deref(), Some("src/main.rs"));
    assert_eq!(threads[1].line, Some(12));

    let inline = repo
        .add_pr_review_comment(&CreatePullRequestReviewComment {
            number: 5,
            body: "Inline".into(),
            commit_id: OID_B.into(),
            path: "src/lib.rs".into(),
            line: 3,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(inline.id, "prcomment_new");
    let reply = repo
        .reply_pr_review_thread(5, "prcomment_t2", "Because")
        .await
        .unwrap();
    assert_eq!(reply.reply_to.as_deref(), Some("prcomment_t2"));
    repo.resolve_pr_review_thread(5, "prcomment_t2", true)
        .await
        .unwrap();
    repo.update_pr_comment(5, "prcomment_t2", "Why not?")
        .await
        .unwrap();
    repo.delete_pr_comment(5, "prcomment_t2").await.unwrap();
}

#[tokio::test]
async fn merge_polls_operation_and_deletes_branch() {
    let server = MockServer::start().await;
    mount_get(&server, "/repos/alice/demo/", repo_json()).await;
    mount_get(
        &server,
        "/repos/alice/demo/pulls/5",
        pull_json(5, "open", 9),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/commit"))
        .and(query_param("ref", "refs/heads/main"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(OID_A, "tip", "Alice", 1)),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/commit"))
        .and(query_param("ref", "refs/heads/feature-5"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(OID_B, "feature", "Alice", 1)),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/5/merge"))
        .and(body_partial_json(json!({
            "expectedVersion": 9, "headOid": OID_B, "baseOid": OID_A, "strategy": "squash"
        })))
        .respond_with(
            ResponseTemplate::new(202)
                .set_body_json(json!({"id": "prmerge_1", "state": "accepted"})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls/5/merge/prmerge_1"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "prmerge_1", "state": "accepted"})),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/pulls/5/merge/prmerge_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "prmerge_1", "state": "completed", "resultOid": OID_C
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/refs/deletions/"))
        .and(body_partial_json(json!({
            "ref": "refs/heads/feature-5", "expectedOid": OID_B, "expectedVersion": 7
        })))
        .respond_with(ResponseTemplate::new(202).set_body_json(push_status(
            "succeeded",
            true,
            None,
        )))
        .expect(1)
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    repo.merge_pull_request(
        5,
        &MergePullRequest {
            method: MergeMethod::Squash,
            delete_branch: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let polls = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/repos/alice/demo/pulls/5/merge/prmerge_1")
        .count();
    assert_eq!(polls, 2);

    assert!(matches!(
        repo.merge_pull_request(
            5,
            &MergePullRequest {
                commit_title: Some("custom".into()),
                ..Default::default()
            },
        )
        .await,
        Err(Error::NotSupported { .. })
    ));
}

#[tokio::test]
async fn merge_failure_is_reported() {
    let server = MockServer::start().await;
    mount_get(
        &server,
        "/repos/alice/demo/pulls/6",
        pull_json(6, "open", 2),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/commit"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(OID_A, "tip", "Alice", 1)),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/6/merge"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "prmerge_2", "state": "failed", "reason": "native-conflict", "failure": "conflict"
        })))
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    match repo
        .merge_pull_request(6, &MergePullRequest::default())
        .await
    {
        Err(Error::Validation(msg)) => {
            assert!(
                msg.contains("native-conflict") && msg.contains("#6"),
                "{msg}"
            );
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn merge_timeout_names_what_github_still_needs() {
    let server = MockServer::start().await;
    let mut pull = pull_json(6, "open", 2);
    pull["mergeRoute"] = json!("provider");
    pull["observedBaseOid"] = json!(OID_A);
    mount_get(&server, "/repos/alice/demo/pulls/6", pull).await;
    let accepted = json!({
        "id": "prmerge_3", "state": "accepted",
        "waiting": {"reason": "provider-authority-required", "jobKind": null, "jobId": null}
    });
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/6/merge"))
        .respond_with(ResponseTemplate::new(202).set_body_json(&accepted))
        .mount(&server)
        .await;
    let poll = PollConfig {
        timeout: Duration::ZERO,
        ..fast_poll()
    };
    let error = cafe_repo_with(&server, poll)
        .merge_pull_request(6, &MergePullRequest::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("#6 (provider-authority-required) did not finish"),
        "{error}"
    );
}

/// A GitHub Actions run that waits for an approval has no job, so no check: it is only in
/// `unstarted`, and the summary does not count it.
#[tokio::test]
async fn commit_with_an_unstarted_run_is_not_green() {
    use CommitStatusState::{Failure, Pending, Success, Unknown};
    for (summary, conclusion, expected, entry) in [
        ("success", json!("action_required"), Pending, Pending),
        ("none", json!("action_required"), Pending, Pending),
        ("success", Value::Null, Pending, Pending),
        ("success", json!("startup_failure"), Failure, Failure),
        ("failure", json!("action_required"), Failure, Pending),
        ("success", json!("skipped"), Success, Success),
        ("none", json!("skipped"), Unknown, Success),
    ] {
        let server = MockServer::start().await;
        let checks_path = format!("/repos/alice/demo/commits/{OID_C}/checks");
        mount_get(
            &server,
            &checks_path,
            json!({
                "commitOid": OID_C, "items": [], "next": null,
                "unstarted": [{"id": "suite_1", "name": "CI", "status": "completed", "conclusion": conclusion}],
                "summary": {"state": summary, "total": 0, "pending": 0, "failing": 0, "successful": 0, "skipped": 0}
            }),
        )
        .await;
        let status = cafe_repo(&server).get_commit_status(OID_C).await.unwrap();
        assert_eq!(status.state, expected, "{summary} {conclusion}");
        assert_eq!(status.checks.len(), 1);
        assert_eq!(status.checks[0].context, "CI");
        assert_eq!(status.checks[0].state, entry, "{conclusion}");
    }
}

#[tokio::test]
async fn pull_request_diff_marks_files_that_are_left_out() {
    let server = MockServer::start().await;
    mount_get(
        &server,
        "/repos/alice/demo/pulls/5/changes",
        json!({
            "id": "pr_5", "version": 9, "headOid": OID_B, "baseOid": OID_A, "comparisonBaseOid": OID_A,
            "items": [
                {"path": "big.json", "status": "modified", "tooLarge": true},
                {"path": "late.txt", "status": "modified", "additions": 1, "deletions": 0},
                {"path": "gone.json", "status": "modified", "tooLarge": true}
            ],
            "next": null
        }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/5/diff-files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "pr_5", "version": 9, "headOid": OID_B, "baseOid": OID_A, "comparisonBaseOid": OID_A,
            "items": [
                {"path": "big.json", "status": "modified", "tooLarge": true},
                {"path": "late.txt", "status": "modified", "hunksOmitted": true}
            ]
        })))
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let mark = "# changes left out by GitCafe";
    assert_eq!(
        repo.get_pr_diff(5).await.unwrap(),
        format!(
            "diff --git a/big.json b/big.json\n{mark}\n\
             diff --git a/late.txt b/late.txt\n{mark}\n\
             diff --git a/gone.json b/gone.json\n{mark}\n"
        )
    );
    let files = repo.list_pr_files(5).await.unwrap();
    assert!(files.iter().all(|f| f.patch.is_none()));
}

#[tokio::test]
async fn pull_request_reactions() {
    let server = MockServer::start().await;
    mount_get(
        &server,
        "/repos/alice/demo/pulls/5",
        pull_json(5, "open", 1),
    )
    .await;
    mount_get(
        &server,
        "/repos/alice/demo/pulls/5/reactions/",
        json!({"items": [
            {"subject": {"kind": "pull_request", "id": "pr_5"}, "emoji": {"kind": "unicode", "value": "\u{1F440}"},
             "count": 1, "viewerReactionId": "reaction_eyes", "reactors": [author("alice")]},
            {"subject": {"kind": "pull_request_comment", "id": "prcomment_1"}, "emoji": {"kind": "custom", "id": "emoji_party"},
             "count": 1, "viewerReactionId": null, "reactors": [author("bob")]}
        ], "next": null}),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/5/reactions/"))
        .and(body_partial_json(json!({
            "subject": {"kind": "pull_request", "id": "pr_5"}, "emoji": {"value": "\u{1F44E}"}
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(reaction_receipt(
            "reaction_down",
            "pull_request",
            "pr_5",
            "\u{1F44E}",
        )))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/alice/demo/pulls/5/reactions/reaction_eyes"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/alice/demo/pulls/5/reactions/reaction_raw"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let reactions = repo.list_pr_reactions(5).await.unwrap();
    assert_eq!(reactions.len(), 1);
    assert_eq!(reactions[0].content, "eyes");
    let comment = repo
        .list_comment_reactions(5, "prcomment_1", true)
        .await
        .unwrap();
    assert_eq!(comment[0].content, "emoji_party");
    let added = repo.add_pr_reaction(5, "-1").await.unwrap();
    assert_eq!(added.content, "-1");
    repo.remove_pr_reaction(5, "eyes").await.unwrap();
    // Anything that is not a reaction present on the PR is treated as a reaction id.
    repo.remove_pr_reaction(5, "reaction_raw").await.unwrap();
}

fn release_json(tag: &str, draft: bool, pre: bool) -> Value {
    let published = if draft {
        Value::Null
    } else {
        json!("2026-11-05T00:00:00Z")
    };
    json!({
        "id": format!("release_{tag}"), "repoId": "repo_demo", "tagName": tag, "targetCommitish": "main",
        "tagOid": null, "name": format!("Release {tag}"), "body": "Notes", "draft": draft, "prerelease": pre,
        "authorActorId": "act_alice", "author": author("alice"), "publishedAt": published,
        "version": 1, "createdAt": "2026-11-04T00:00:00Z", "updatedAt": "2026-11-04T00:00:00Z",
        "assets": [{"id": "asset_1", "releaseId": format!("release_{tag}"), "name": "app.tar.gz", "label": null,
                    "contentType": "application/gzip", "size": 42, "sha256": "0".repeat(64), "state": "uploaded",
                    "downloadCount": 3, "uploaderActorId": "act_alice", "createdAt": "2026-11-04T00:00:00Z",
                    "updatedAt": "2026-11-04T00:00:00Z"}],
        "assetCount": 1, "githubAssets": [], "githubAssetCount": 0, "capabilities": {"write": true}
    })
}

fn asset_json(state: &str, digest: &str) -> Value {
    json!({
        "id": "asset_9", "releaseId": "release_v1", "name": "notes.txt", "label": "Notes",
        "contentType": "text/plain", "size": 11, "sha256": digest, "state": state, "downloadCount": 0,
        "uploaderActorId": "act_alice", "createdAt": "2026-11-04T00:00:00Z", "updatedAt": "2026-11-04T00:00:00Z"
    })
}

#[tokio::test]
async fn releases_and_asset_upload() {
    let server = MockServer::start().await;
    mount_get(
        &server,
        "/repos/alice/demo/releases",
        json!({
            "items": [release_json("v3", true, false), release_json("v2", false, true), release_json("v1", false, false)],
            "next": null, "capabilities": {"create": "allowed"}
        }),
    )
    .await;
    // The files of a release that is synced from GitHub stay there and are listed on their own.
    let mut synced = release_json("v1", false, false);
    synced["githubAssetCount"] = json!(1);
    synced["githubAssets"] = json!([{
        "name": "app.zip", "label": null, "contentType": "application/zip", "size": 7,
        "downloadUrl": "https://github.com/alice/demo/releases/download/v1/app.zip",
        "updatedAt": "2026-11-04T00:00:00Z"
    }]);
    mount_get(&server, "/repos/alice/demo/releases/latest", synced).await;
    mount_get(
        &server,
        "/repos/alice/demo/releases/tags/v1",
        release_json("v1", false, false),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/releases"))
        .and(body_partial_json(json!({
            "tagName": "v4", "targetCommitish": "main", "name": "Four", "body": "New",
            "draft": false, "prerelease": false
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_json("v4", false, false)))
        .expect(1)
        .mount(&server)
        .await;
    let bytes = b"hello asset".to_vec();
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/releases/release_v1/assets"))
        .and(body_partial_json(json!({
            "name": "notes.txt", "contentType": "text/plain", "size": 11, "sha256": digest, "label": "Notes"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(asset_json("pending", &digest)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/alice/demo/releases/release_v1/assets/asset_9"))
        .and(header("content-type", "application/octet-stream"))
        .and(body_bytes(bytes.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_json(asset_json("uploaded", &digest)))
        .expect(1)
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let stable = repo
        .list_releases(&ListReleasesOpts::default())
        .await
        .unwrap();
    assert_eq!(stable.len(), 1);
    assert_eq!(stable[0].tag_name, "v1");
    let all = repo
        .list_releases(&ListReleasesOpts {
            include_drafts: true,
            include_prereleases: true,
            limit: Some(2),
        })
        .await
        .unwrap();
    assert_eq!(
        all.iter().map(|r| r.tag_name.as_str()).collect::<Vec<_>>(),
        ["v3", "v2"]
    );

    let latest = repo.get_latest_release(&Default::default()).await.unwrap();
    assert_eq!(latest.tag_name, "v1");
    assert_eq!(latest.name, "Release v1");
    assert_eq!(latest.assets.len(), 2);
    assert_eq!(
        (latest.assets[1].name.as_str(), latest.assets[1].size),
        ("app.zip", 7)
    );
    assert_eq!(
        latest.assets[1].url,
        "https://github.com/alice/demo/releases/download/v1/app.zip"
    );
    assert_eq!(latest.assets[0].download_count, 3);
    assert_eq!(
        latest.assets[0].url,
        format!(
            "{}/repos/alice/demo/releases/release_v1/assets/asset_1/download",
            server.uri()
        )
    );
    let latest_pre = repo
        .get_latest_release(&GetLatestReleaseOpts {
            include_prereleases: true,
            include_drafts: false,
        })
        .await
        .unwrap();
    assert_eq!(latest_pre.tag_name, "v2");
    assert_eq!(repo.get_release("v1").await.unwrap().body, "Notes");

    let created = repo
        .create_release(&CreateRelease {
            tag_name: "v4".into(),
            name: Some("Four".into()),
            body: "New".into(),
            target_commitish: Some("main".into()),
            draft: false,
            prerelease: false,
        })
        .await
        .unwrap();
    assert_eq!(created.tag_name, "v4");

    let asset = repo
        .upload_release_asset(&UploadReleaseAsset {
            tag_name: "v1".into(),
            name: "notes.txt".into(),
            label: Some("Notes".into()),
            content_type: Some("text/plain".into()),
            bytes,
        })
        .await
        .unwrap();
    assert_eq!(asset.name, "notes.txt");
    assert_eq!(asset.size, 11);
}

fn run_json(id: &str, workflow: &str, conclusion: Option<&str>) -> Value {
    json!({
        "id": id, "runNumber": 7, "attempt": 1, "rerunOf": null, "workflowPath": workflow, "workflowName": "CI",
        "event": "push", "ref": "refs/heads/main", "headOid": OID_A, "status": "completed",
        "conclusion": conclusion, "cancelRequested": false, "actor": "alice", "diagnostics": [],
        "createdAt": "2026-12-04T17:08:42.031Z", "startedAt": "2026-12-04T17:08:43Z",
        "completedAt": "2026-12-04T17:09:42Z"
    })
}

#[tokio::test]
async fn workflow_runs_jobs_logs_and_controls() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/actions/runs"))
        .and(query_param("branch", "main"))
        .and(query_param_is_missing("status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [
                run_json("actwfrun_1", ".github/workflows/ci.yml", Some("success")),
                run_json("actwfrun_2", ".github/workflows/release.yml", Some("failure")),
                run_json("actwfrun_3", ".github/workflows/ci.yml", Some("failure"))
            ],
            "next": null
        })))
        .mount(&server)
        .await;
    mount_get(
        &server,
        "/repos/alice/demo/actions/runs/actwfrun_3",
        json!({
            "run": run_json("actwfrun_3", ".github/workflows/ci.yml", Some("failure")),
            "jobs": [{
                "id": "actjob_1", "key": "test", "name": "test", "labels": ["ubuntu"], "needs": [],
                "condition": "success", "timeoutMinutes": 30, "status": "completed", "conclusion": "failure",
                "waitingForRunner": false,
                "steps": [{"id": "checkout", "name": "Checkout", "kind": "checkout"},
                          {"id": "run1", "name": "cargo test", "kind": "run"}],
                "attemptCount": 1,
                "latestAttempt": {
                    "id": "att_1", "number": 1, "state": "completed", "conclusion": "failure",
                    "failureReason": "step_failed", "runnerName": "runner-1",
                    "steps": [
                        {"id": "checkout", "status": "completed", "conclusion": "success", "exitCode": 0,
                         "startedAt": null, "completedAt": null},
                        {"id": "run1", "status": "completed", "conclusion": "failure", "exitCode": 101,
                         "startedAt": null, "completedAt": null}
                    ],
                    "startedAt": "2026-12-04T17:08:43Z", "completedAt": "2026-12-04T17:09:42Z"
                },
                "queuedAt": null, "startedAt": "2026-12-04T17:08:43Z", "completedAt": "2026-12-04T17:09:42Z"
            }]
        }),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/actions/jobs/actjob_1/logs"))
        .and(query_param("limit", "500"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "latestSequence": 2, "truncation": null, "summary": null, "earlier": true, "more": false,
            "resumeFrom": null,
            "chunks": [{"sequence": 2, "stepId": "run1", "at": "2026-12-04T17:08:45Z", "stream": "stderr",
                        "startsLine": true, "text": "test b ... FAILED\n"}]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/actions/jobs/actjob_1/logs/page"))
        .and(query_param("before", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "latestSequence": 2, "truncation": null, "summary": null, "earlier": false, "more": true,
            "resumeFrom": 2,
            "chunks": [
                {"sequence": 0, "stepId": "run1", "at": "2026-12-04T17:08:44Z", "stream": "stdout",
                 "startsLine": true, "text": "running 2 tests"},
                {"sequence": 1, "stepId": "run1", "at": "2026-12-04T17:08:44Z", "stream": "stdout",
                 "startsLine": true, "text": "test a ... ok\n"}
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/actions/dispatch"))
        .and(body_partial_json(
            json!({"workflowPath": ".github/workflows/ci.yml", "ref": "main"}),
        ))
        .respond_with(
            ResponseTemplate::new(202)
                .set_body_json(json!({"triggerId": "trig_1", "replayed": false})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/actions/runs/actwfrun_3/rerun"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"run": run_json("actwfrun_4", "ci.yml", None), "jobs": []})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/actions/runs/actwfrun_3/cancel"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"run": run_json("actwfrun_3", "ci.yml", Some("cancelled")), "jobs": []}),
        ))
        .expect(1)
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let failed_ci = repo
        .list_workflow_runs(&ListWorkflowRunsOpts {
            workflow_id: Some(".github/workflows/ci.yml".into()),
            branch: Some("main".into()),
            status: Some("failure".into()),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(failed_ci.len(), 1);
    assert_eq!(failed_ci[0].id, "actwfrun_3");
    assert_eq!(failed_ci[0].branch.as_deref(), Some("main"));
    assert_eq!(
        failed_ci[0].url.as_deref(),
        Some("https://git.cafe/alice/demo/actions/runs/actwfrun_3")
    );

    let run = repo.get_workflow_run("actwfrun_3").await.unwrap();
    assert_eq!(run.conclusion.as_deref(), Some("failure"));
    assert_eq!(run.workflow_id, ".github/workflows/ci.yml");

    let jobs = repo.list_workflow_jobs("actwfrun_3").await.unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].runner_name.as_deref(), Some("runner-1"));
    assert_eq!(jobs[0].steps.len(), 2);
    assert_eq!(jobs[0].steps[1].name, "cargo test");
    assert_eq!(jobs[0].steps[1].conclusion.as_deref(), Some("failure"));

    let logs = repo.get_job_logs("actjob_1").await.unwrap();
    assert_eq!(logs, "running 2 tests\ntest a ... ok\ntest b ... FAILED\n");

    repo.dispatch_workflow(&DispatchWorkflow {
        workflow_id: ".github/workflows/ci.yml".into(),
        git_ref: "main".into(),
        inputs: Default::default(),
    })
    .await
    .unwrap();
    let with_inputs = repo
        .dispatch_workflow(&DispatchWorkflow {
            workflow_id: "ci.yml".into(),
            git_ref: "main".into(),
            inputs: [("debug".to_string(), "1".to_string())].into(),
        })
        .await;
    assert!(matches!(with_inputs, Err(Error::NotSupported { .. })));

    repo.rerun_workflow_run("actwfrun_3", false).await.unwrap();
    assert!(matches!(
        repo.rerun_workflow_run("actwfrun_3", true).await,
        Err(Error::NotSupported { .. })
    ));
    repo.cancel_workflow_run("actwfrun_3").await.unwrap();
}

#[tokio::test]
async fn labels_and_milestones() {
    let server = MockServer::start().await;
    let mut bug = label_json("label_bug", "bug", "#d73a4a", 3);
    bug["description"] = json!("Broken");
    mount_get(
        &server,
        "/repos/alice/demo/labels",
        json!({"items": [bug], "next": null}),
    )
    .await;
    let mut docs = label_json("label_docs", "docs", "#0075ca", 0);
    docs["description"] = json!("Docs");
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/labels"))
        .and(body_partial_json(
            json!({"name": "docs", "color": "#0075ca", "description": "Docs"}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(docs))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/alice/demo/labels/label_bug"))
        .and(body_partial_json(json!({"expectedVersion": 3})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"deleted": true})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/milestones"))
        .and(query_param("state", "closed"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [{
                "id": "milestone_1", "repoId": "repo_demo", "number": 1, "title": "M1", "description": null,
                "state": "closed", "dueDate": "2026-12-01T00:00:00Z", "createdByActorId": "act_alice",
                "closedAt": "2026-12-02T00:00:00Z", "version": 2, "createdAt": "2026-11-01T00:00:00Z",
                "updatedAt": "2026-11-01T00:00:00Z",
                "progress": {"openCount": 0, "closedCount": 4, "total": 4, "completion": 100}
            }],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/milestones"))
        .and(body_partial_json(
            json!({"title": "M2", "description": "Next", "dueDate": "2027-01-31T00:00:00Z"}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": "milestone_2", "repoId": "repo_demo", "number": 2, "title": "M2", "description": "Next",
            "state": "open", "dueDate": "2027-01-31T00:00:00Z", "createdByActorId": "act_alice",
            "closedAt": null, "version": 0, "createdAt": "2026-11-01T00:00:00Z",
            "updatedAt": "2026-11-01T00:00:00Z"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let repo = cafe_repo(&server);
    let labels = repo.list_labels().await.unwrap();
    assert_eq!(labels[0].color, "d73a4a");
    assert_eq!(labels[0].description, "Broken");
    let created = repo
        .create_label(&CreateLabel {
            name: "docs".into(),
            color: "0075ca".into(),
            description: Some("Docs".into()),
        })
        .await
        .unwrap();
    assert_eq!(created.name, "docs");
    repo.delete_label("BUG").await.unwrap();
    assert!(matches!(
        repo.delete_label("nope").await,
        Err(Error::NotFound(_))
    ));

    let closed = repo
        .list_milestones(IssueStateFilter::Closed)
        .await
        .unwrap();
    assert_eq!(closed[0].closed_issues, Some(4));
    assert!(closed[0].due_on.is_some());
    let m2 = repo
        .create_milestone(&CreateMilestone {
            title: "M2".into(),
            description: Some("Next".into()),
            due_on: Some(
                chrono::DateTime::parse_from_rfc3339("2027-01-31T00:00:00Z")
                    .unwrap()
                    .into(),
            ),
        })
        .await
        .unwrap();
    assert_eq!(m2.number, 2);
}

#[tokio::test]
async fn file_writes_commit_changesets() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/commit"))
        .and(query_param("ref", "refs/heads/feat"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(OID_B, "tip", "Alice", 1)),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/changesets/"))
        .and(body_partial_json(json!({
            "ref": "refs/heads/feat",
            "expectedOid": OID_B,
            "message": "Update notes",
            "author": {"name": "Alice Example", "email": "alice@example.com"},
            "edits": [{"op": "write", "path": "docs/notes.md", "content": "aGVsbG8K",
                       "encoding": "base64", "expected": {"oid": OID_C}}]
        })))
        .respond_with(
            ResponseTemplate::new(202).set_body_json(push_status("admitted", false, None)),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/changesets/"))
        .and(body_partial_json(
            json!({"edits": [{"op": "delete", "path": "old.txt"}]}),
        ))
        .respond_with(ResponseTemplate::new(202).set_body_json(push_status(
            "succeeded",
            true,
            Some(OID_C),
        )))
        .expect(1)
        .mount(&server)
        .await;
    mount_get(
        &server,
        &format!("/repos/alice/demo/changesets/{JOB}"),
        push_status("succeeded", true, Some(OID_C)),
    )
    .await;

    let provider = cafe_provider(&server, fast_poll())
        .with_commit_author("Alice Example", "alice@example.com");
    provider
        .upsert_file(
            "docs/notes.md",
            "feat",
            b"hello\n",
            "Update notes",
            Some(OID_C),
        )
        .await
        .unwrap();
    provider
        .delete_file("/old.txt", "feat", "Delete old", None)
        .await
        .unwrap();

    let requests = server.received_requests().await.unwrap();
    let delete_req = requests
        .iter()
        .filter(|r| r.url.path() == "/repos/alice/demo/changesets/")
        .nth(1)
        .unwrap();
    let body: Value = serde_json::from_slice(&delete_req.body).unwrap();
    assert!(body["edits"][0].get("expected").is_none());
}

#[cfg(feature = "diff")]
#[tokio::test]
async fn create_pull_request_from_diff_end_to_end() {
    let server = MockServer::start().await;
    mount_get(&server, "/repos/alice/demo/", repo_json()).await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/refs"))
        .and(query_param("search", "main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [{"name": "main", "oid": OID_A, "isHead": true, "annotated": false,
                       "targetCommit": null, "verification": null}],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/blob"))
        .and(query_param("path", "README.md"))
        .and(query_param("oid", OID_A))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "commit": OID_A, "oid": OID_C, "path": "README.md", "size": 6, "binary": false, "content": "hello\n"
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/refs/creations/"))
        .and(body_partial_json(
            json!({"ref": "refs/heads/cafe-diff", "oid": OID_A, "expectedVersion": 7}),
        ))
        .respond_with(ResponseTemplate::new(202).set_body_json(push_status(
            "succeeded",
            true,
            Some(OID_A),
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/demo/commit"))
        .and(query_param("ref", "refs/heads/cafe-diff"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(OID_A, "tip", "Alice", 1)),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/changesets/"))
        .and(body_partial_json(json!({
            "ref": "refs/heads/cafe-diff",
            "expectedOid": OID_A,
            "author": {"name": "alice", "email": "alice@example.com"},
            "edits": [{"op": "write", "path": "README.md", "content": "aGVsbG8gY2FmZQo=",
                       "expected": {"oid": OID_C}}]
        })))
        .respond_with(ResponseTemplate::new(202).set_body_json(push_status(
            "succeeded",
            true,
            Some(OID_B),
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/alice/demo/pulls/"))
        .and(body_partial_json(
            json!({"repo": "repo_demo", "source": "cafe-diff", "target": "main"}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull_json(11, "open", 1)))
        .expect(1)
        .mount(&server)
        .await;

    let repo = Repository::new(Arc::new(
        cafe_provider(&server, fast_poll()).with_commit_author("alice", "alice@example.com"),
    ));
    let pr = repo
        .create_pull_request_from_diff(&crate::CreatePullRequestFromDiff {
            title: "Greet the cafe".into(),
            body: "From a diff".into(),
            base_branch: "main".into(),
            diff: "--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-hello\n+hello cafe\n".into(),
            head_branch: Some("cafe-diff".into()),
            draft: false,
        })
        .await
        .unwrap();
    assert_eq!(pr.number, 11);
}

fn collection_item(id: &str, name: &str, visibility: &str) -> Value {
    json!({
        "id": id, "owner": "alice", "name": name, "description": null, "homepage": null, "topics": [],
        "visibility": visibility, "defaultBranch": "main", "archivedAt": null,
        "updatedAt": "2026-12-04T17:08:41.803599Z"
    })
}

fn admission_json(state: &str) -> Value {
    json!({
        "repoId": "repo_brew", "state": state, "owner": "alice", "name": "brew", "visibility": "private",
        "createdAt": "2026-12-09T00:00:00Z", "completedAt": null, "attemptCount": 0,
        "nextAttemptAt": "2026-12-09T00:00:00Z", "lastError": null
    })
}

#[tokio::test]
async fn owner_user_repos_create_and_delete() {
    let server = MockServer::start().await;
    mount_get(
        &server,
        "/explore/owners/alice",
        json!({"actorId": "act_alice", "handle": "alice", "displayName": "Alice", "bio": null,
               "location": null, "company": "Cafe Inc", "websiteUrl": null, "avatarUrl": null,
               "kind": "organization", "app": null}),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/repos"))
        .and(query_param("owner", "alice"))
        .and(header("authorization", "Bearer cafe-secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [collection_item("repo_secret", "secret", "private"),
                      collection_item("repo_demo", "demo", "public")],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/explore/repos"))
        .and(query_param("owner", "alice"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [collection_item("repo_demo", "demo", "public"),
                      collection_item("repo_tools", "tools", "public")],
            "next": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/orgs/alice/repos"))
        .and(body_partial_json(
            json!({"name": "brew", "visibility": "private", "description": "Coffee"}),
        ))
        .respond_with(ResponseTemplate::new(202).set_body_json(admission_json("pending")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/orgs/alice/admissions/repo_brew"))
        .respond_with(ResponseTemplate::new(200).set_body_json(admission_json("complete")))
        .expect(1)
        .mount(&server)
        .await;
    let mut brew = repo_json();
    brew["id"] = json!("repo_brew");
    brew["name"] = json!("brew");
    brew["visibility"] = json!("private");
    brew["version"] = json!(3);
    mount_get(&server, "/repos/alice/brew/", brew).await;
    Mock::given(method("DELETE"))
        .and(path("/repos/alice/brew/"))
        .and(body_partial_json(
            json!({"repoId": "repo_brew", "expectedVersion": 3}),
        ))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({
            "repoId": "repo_brew", "state": "retained", "reason": "owner-delete", "failureCode": null,
            "createdAt": "2026-12-09T00:00:00Z", "completedAt": null
        })))
        .expect(1)
        .mount(&server)
        .await;

    let owner = cafe_owner(&server, true);
    assert_eq!(owner.forge(), ForgeKind::GitCafe);
    let user = owner.get_user().await.unwrap();
    assert_eq!(user.company.as_deref(), Some("Cafe Inc"));

    let repos = owner
        .list_repositories(&ListOwnerReposOpts::default())
        .await
        .unwrap();
    assert_eq!(
        repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["secret", "demo", "tools"],
        "accessible repos first, public listing deduplicated"
    );
    assert!(repos[0].private);
    let limited = owner
        .list_repositories(&ListOwnerReposOpts { limit: Some(1) })
        .await
        .unwrap();
    assert_eq!(limited.len(), 1);

    let anon = cafe_owner(&server, false);
    let public = anon
        .list_repositories(&ListOwnerReposOpts::default())
        .await
        .unwrap();
    assert_eq!(
        public.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["demo", "tools"]
    );

    let created = owner
        .create_repository(&CreateRepoRequest {
            name: "brew".into(),
            description: "Coffee".into(),
            private: true,
        })
        .await
        .unwrap();
    assert_eq!(created.full_name, "alice/brew");
    assert!(created.private);

    owner.delete_repository("brew").await.unwrap();
}

#[tokio::test]
async fn blocked_repository_admission_is_an_error() {
    let server = MockServer::start().await;
    let mut blocked = admission_json("blocked");
    blocked["lastError"] = json!({
        "code": "QUOTA", "message": "repository quota reached", "at": "2026-12-09T00:00:00Z"
    });
    Mock::given(method("POST"))
        .and(path("/orgs/alice/repos"))
        .respond_with(ResponseTemplate::new(202).set_body_json(blocked))
        .mount(&server)
        .await;
    let owner = cafe_owner(&server, true);
    match owner
        .create_repository(&CreateRepoRequest {
            name: "x".into(),
            description: String::new(),
            private: false,
        })
        .await
    {
        Err(Error::Validation(msg)) => assert!(msg.contains("QUOTA"), "{msg}"),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn commit_author_prefers_env_then_git_config() {
    use super::resolve_commit_author;
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_string())
        }
    };
    let git = env(&[("user.name", "Git Name"), ("user.email", "git@example.com")]);

    let both = resolve_commit_author(
        env(&[
            ("GIT_AUTHOR_NAME", "Env Name"),
            ("GIT_AUTHOR_EMAIL", "env@example.com"),
        ]),
        git,
    )
    .unwrap();
    assert_eq!(both, ("Env Name".into(), "env@example.com".into()));

    // Blank env values fall back to git config, per field.
    let mixed = resolve_commit_author(
        env(&[
            ("GIT_AUTHOR_NAME", "  "),
            ("GIT_AUTHOR_EMAIL", "env@example.com"),
        ]),
        git,
    )
    .unwrap();
    assert_eq!(mixed, ("Git Name".into(), "env@example.com".into()));

    let err = resolve_commit_author(env(&[]), env(&[("user.name", "Only Name")])).unwrap_err();
    assert!(err.to_string().contains("GIT_AUTHOR_EMAIL"), "{err}");
}
