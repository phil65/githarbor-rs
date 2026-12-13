//! Response bodies come from the examples in Cursor's OpenAPI document (see AGENTS.md `## Specs`);
//! the 401 / 404 bodies were recorded live on 2026-12-13.

use std::sync::Arc;

use serde_json::{Value, json};
use wiremock::matchers::{
    body_json, body_partial_json, header, method, path, query_param, query_param_is_missing,
};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

use super::{CursorOriginOwner, CursorOriginRepository};
use crate::{
    ClientOptions, CommitStatusState, CreateIssue, CreateLabel, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRepoRequest, Error, FileKind, ForgeKind, IssueState,
    ListCommitsOpts, ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts,
    ListWorkflowRunsOpts, MergeMethod, MergePullRequest, Owner, PullRequestState,
    PullRequestStateFilter, Repository, ReviewEvent, SearchCodeOpts, SearchCommitsOpts,
    SubmitReview, UpdatePullRequest, parse_owner_url, parse_repo_url,
};

const TOKEN: &str = "origin-secret";
const HEAD: &str = "9a41f0c3d2b8e7f6a5c4d3e2f1b0a9c8d7e6f5a4";
const PARENT: &str = "3b1f9c2d8a7e6f5049c8b7a6d5e4f3a2b1c0d9e8";
const BASE_TIP: &str = "5e2d1c0b9a8f7e6d5c4b3a2918070605f4e3d2c1";
const TREE: &str = "a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e1f0a9b8";
const BLOB: &str = "c9d8e7f6a5b4c3d2e1f0a9b8c7d6e5f4a3b2c1d0";
const TAG_OBJECT: &str = "e1f0a9b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2";
const ROOT: &str = "/repos/acme/rocket";

fn opts(server: &MockServer) -> ClientOptions {
    ClientOptions::default()
        .with_base_url(server.uri())
        .with_token(TOKEN)
        .with_cli_credentials(false)
        .with_max_retries(0)
}

fn repo(server: &MockServer) -> Repository {
    let opts = opts(server);
    let repo_ref = parse_repo_url("https://origin.cursor.com/acme/rocket.git", &opts).unwrap();
    let provider = CursorOriginRepository::new(repo_ref, &opts)
        .unwrap()
        .with_commit_author("Jane Doe", "jane@acme.dev");
    Repository::new(Arc::new(provider))
}

fn owner(server: &MockServer) -> Owner {
    let opts = opts(server);
    let owner_ref = parse_owner_url("https://cursor.com/codebase/acme", &opts).unwrap();
    Owner::new(Arc::new(CursorOriginOwner::new(owner_ref, &opts).unwrap()))
}

/// Matches the undecoded request path: wiremock's `path` hides whether `/` was encoded.
struct RawPath(&'static str);

impl Match for RawPath {
    fn matches(&self, request: &Request) -> bool {
        request.url.path() == self.0
    }
}

async fn get(server: &MockServer, at: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

fn rpc_error(status: u16, code: u8, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({
        "code": code,
        "message": message,
        "details": [{
            "@type": "type.googleapis.com/google.rpc.RequestInfo",
            "requestId": "7d91c710-4830-48eb-9eb2-0742a3ff2628"
        }]
    }))
}

fn repo_body() -> Value {
    json!({
        "id": "repo_01k2ja2000e0080000000000q4",
        "name": "rocket",
        "fullName": "acme/rocket",
        "webUrl": "https://cursor.com/codebase/acme/rocket",
        "owner": { "slug": "acme", "id": "ns_01k2ja2000e0080000000000p3", "type": "team" },
        "defaultBranch": "main",
        "createdAt": "2026-08-01T09:30:00Z",
        "updatedAt": "2026-08-02T14:45:00Z",
        "pushedAt": "2026-08-02T14:45:00Z",
        "cloneUrl": "https://origin.cursor.com/git/acme/rocket.git"
    })
}

fn mirror_body() -> Value {
    let mut body = repo_body();
    body["mirror"] = json!({
        "source": "github", "sourceId": "R_kgDOAbc123", "status": "inbound"
    });
    body
}

fn reference(sha: &str) -> Value {
    json!({ "ref": "refs/heads/main", "object": { "sha": sha, "type": "commit" } })
}

fn pull_body() -> Value {
    json!({
        "id": "pr_01k2ja2000e0080000000000d4",
        "number": "17",
        "state": "open",
        "draft": false,
        "merged": false,
        "title": "Add launch telemetry",
        "body": "Adds structured launch telemetry to the ignition path.",
        "head": { "ref": "add-telemetry", "sha": HEAD },
        "base": { "ref": "main", "sha": PARENT },
        "author": { "user": { "id": "user_01k2ja2000e0080000000000c3", "email": "jane@acme.dev" } },
        "createdAt": "2026-08-01T09:30:00Z",
        "updatedAt": "2026-08-02T14:45:00Z",
        "additions": 128,
        "deletions": 46,
        "changedFiles": 5,
        "webUrl": "https://cursor.com/codebase/acme/rocket/pull/17",
        "labels": [{
            "id": "lbl_01k2ja2000e0080000000000m1", "name": "bug", "color": "d73a4a",
            "description": "Something isn't working"
        }],
        "version": {
            "number": "3",
            "headSha": HEAD,
            "baseSha": PARENT,
            "createdAt": "2026-08-01T09:30:00Z",
            "potentialMergeCommit": {
                "state": "prepared",
                "sha": "c7b6a5948372615049f8e7d6c5b4a3928170605f",
                "baseSha": BASE_TIP
            }
        }
    })
}

fn commit_body(sha: &str, message: &str) -> Value {
    json!({
        "sha": sha,
        "commit": {
            "author": { "name": "Jane Doe", "email": "jane@acme.dev", "date": "2026-08-01T09:30:00Z" },
            "committer": { "name": "Jane Doe", "email": "jane@acme.dev", "date": "2026-08-01T09:30:00Z" },
            "message": message,
            "tree": { "sha": TREE }
        },
        "parents": [{ "sha": PARENT }],
        "stats": { "additions": 128, "deletions": 46, "total": 174 },
        "webUrl": format!("https://cursor.com/codebase/acme/rocket/commit/{sha}")
    })
}

fn file_body() -> Value {
    json!({
        "filename": "src/telemetry.ts",
        "status": "modified",
        "additions": 6,
        "deletions": 3,
        "changes": 9,
        "patch": "@@ -12,6 +12,9 @@\n import { ignite } from \"./ignition\";\n+import { emitLaunchTelemetry } from \"./telemetry\";\n"
    })
}

fn thread_body(resolved: bool) -> Value {
    let mut thread = json!({
        "id": "cth_01k2ja2000e0080000000000s6",
        "version": { "number": "3", "headSha": HEAD, "baseSha": PARENT },
        "path": "src/telemetry/retry.ts",
        "side": "right",
        "startLine": 42,
        "endLine": 45,
        "createdAt": "2026-08-01T09:30:00Z",
        "updatedAt": "2026-08-02T14:45:00Z"
    });
    if resolved {
        thread["resolvedAt"] = json!("2026-08-03T10:00:00Z");
    }
    thread
}

fn comment_body(id: &str, thread: Value, text: &str) -> Value {
    json!({
        "id": id,
        "thread": thread,
        "body": text,
        "author": { "user": { "id": "user_01k2ja2000e0080000000000c3", "email": "jane@acme.dev" } },
        "createdAt": "2026-08-01T09:30:00Z",
        "updatedAt": "2026-08-02T14:45:00Z",
        "reactions": []
    })
}

fn check_run(name: &str, status: &str, conclusion: Option<&str>) -> Value {
    let mut run = json!({
        "id": "cr_01k2ja2000e0080000000000g7",
        "checkSuite": { "id": "crg_01k2ja2000e0080000000000h8" },
        "sha": HEAD,
        "key": format!("ci-8842-{name}"),
        "name": name,
        "status": status,
        "detailsUrl": "https://ci.acme.dev/runs/8842",
        "externalUpdatedAt": "2026-08-02T14:44:30Z",
        "startedAt": "2026-08-02T14:40:00Z",
        "completedAt": "2026-08-02T14:44:30Z",
        "externalId": "run-8842"
    });
    if let Some(c) = conclusion {
        run["conclusion"] = json!(c);
    }
    run
}

fn assert_mirror_error<T: std::fmt::Debug>(result: Result<T, Error>) {
    match result {
        Err(Error::NotSupported { feature, forge }) => {
            assert_eq!(forge, ForgeKind::CursorOrigin);
            assert!(feature.contains("mirrored from GitHub"), "{feature}");
        }
        other => panic!("expected a mirror error, got {other:?}"),
    }
}

#[tokio::test]
async fn repository_info_and_owner() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(ROOT))
        .and(header("authorization", format!("Bearer {TOKEN}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_body()))
        .mount(&server)
        .await;
    let repo = repo(&server);
    assert_eq!(repo.forge(), ForgeKind::CursorOrigin);
    let caps = repo.capabilities();
    assert!(caps.code_search && caps.review_comments && caps.commit_search);
    assert!(!caps.workflows && !caps.releases && !caps.languages);

    let info = repo.get_info().await.unwrap();
    assert_eq!(info.full_name, "acme/rocket");
    assert_eq!(info.default_branch, "main");
    assert!(info.private);
    assert_eq!(info.html_url, "https://cursor.com/codebase/acme/rocket");
    assert_eq!(info.edit_base_uri, "blob/main/");
    assert_eq!(
        info.clone_url.as_deref(),
        Some("https://origin.cursor.com/git/acme/rocket.git")
    );
    assert!(info.pushed_at.is_some());
    assert_eq!(repo.get_owner_user().await.unwrap().username, "acme");
}

#[tokio::test]
async fn unsupported_features_name_the_forge() {
    let server = MockServer::start().await;
    let repo = repo(&server);
    macro_rules! unsupported {
        ($($call:expr),* $(,)?) => {$(
            assert!(matches!(
                $call.await,
                Err(Error::NotSupported { forge: ForgeKind::CursorOrigin, .. })
            ));
        )*};
    }
    unsupported!(
        repo.get_languages(),
        repo.get_issue(1),
        repo.list_issues(&ListIssuesOpts::default()),
        repo.create_issue(&CreateIssue::new("t", "b")),
        repo.list_releases(&ListReleasesOpts::default()),
        repo.list_workflow_runs(&ListWorkflowRunsOpts::default()),
        repo.list_milestones(crate::IssueStateFilter::All),
        repo.list_pr_reactions(1),
        repo.list_comment_reactions(1, "cmt_1", false),
        repo.create_pull_request(&CreatePullRequest {
            title: "t".into(),
            body: String::new(),
            head_branch: "jane:fix".into(),
            base_branch: "main".into(),
            draft: false,
        }),
        repo.merge_pull_request(
            17,
            &MergePullRequest {
                method: MergeMethod::Rebase,
                ..Default::default()
            }
        ),
        repo.merge_pull_request(
            17,
            &MergePullRequest {
                commit_title: Some("x".into()),
                ..Default::default()
            }
        ),
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn errors_and_rate_limits() {
    let server = MockServer::start().await;
    let message = "Request is missing valid authentication credentials. Provide a Bearer token in the Authorization header.";
    Mock::given(method("GET"))
        .and(path(ROOT))
        .respond_with(rpc_error(401, 16, message))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/labels")))
        .respond_with(
            rpc_error(
                429,
                8,
                "Rate limit exceeded: 3000 points per minute for this installation. Retry after 60s.",
            )
            .insert_header("retry-after", "60")
            .insert_header("x-ratelimit-limit", "3000")
            .insert_header("x-ratelimit-remaining", "0")
            .insert_header("x-ratelimit-reset", "1785682800"),
        )
        .mount(&server)
        .await;
    get(
        &server,
        "/rate_limit",
        json!({
            "resources": { "core": { "limit": 6000, "remaining": 5994, "reset": 1785682800, "used": 6 } },
            "rate": { "limit": 6000, "remaining": 5994, "reset": 1785682800, "used": 6 }
        }),
    )
    .await;
    let repo = repo(&server);
    match repo.get_info().await {
        Err(Error::Auth(m)) => {
            assert_eq!(m, message);
            assert!(!m.contains(TOKEN));
        }
        other => panic!("{other:?}"),
    }
    match repo.list_labels().await {
        Err(Error::RateLimited { reset_at, message }) => {
            assert_eq!(reset_at.unwrap().timestamp(), 1785682800);
            assert!(message.contains("3000 points"));
        }
        other => panic!("{other:?}"),
    }
    let limit = repo.get_rate_limit().await.unwrap().unwrap();
    assert_eq!((limit.limit, limit.remaining), (6000, 5994));
    assert_eq!(limit.reset_at.unwrap().timestamp(), 1785682800);
}

#[tokio::test]
async fn branches_page_to_the_end_and_mark_the_default() {
    let server = MockServer::start().await;
    get(&server, ROOT, repo_body()).await;
    let branches = format!("{ROOT}/branches");
    Mock::given(method("GET"))
        .and(path(&branches))
        .and(query_param("pageSize", "100"))
        .and(query_param_is_missing("pageToken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "branches": [{ "name": "feature/login", "commit": { "sha": PARENT } }],
            "nextPageToken": "tok/2+="
        })))
        .expect(1)
        .mount(&server)
        .await;
    // An empty page with a token is not the end.
    Mock::given(method("GET"))
        .and(path(&branches))
        .and(query_param("pageSize", "100"))
        .and(query_param("pageToken", "tok/2+="))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "nextPageToken": "3" })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&branches))
        .and(query_param("pageToken", "3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "branches": [{ "name": "main", "commit": { "sha": HEAD } }],
            "nextPageToken": ""
        })))
        .expect(1)
        .mount(&server)
        .await;
    let listed = repo(&server).list_branches().await.unwrap();
    let seen: Vec<_> = listed
        .iter()
        .map(|b| (b.name.as_str(), b.default))
        .collect();
    assert_eq!(seen, [("feature/login", false), ("main", true)]);
    assert_eq!(listed[1].sha, HEAD);
}

#[tokio::test]
async fn repeated_page_token_is_an_error() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{ROOT}/labels"),
        json!({ "labels": [], "nextPageToken": "same" }),
    )
    .await;
    assert!(matches!(
        repo(&server).list_labels().await,
        Err(Error::Validation(_))
    ));
}

#[tokio::test]
async fn get_and_create_branch() {
    let server = MockServer::start().await;
    get(&server, ROOT, repo_body()).await;
    Mock::given(method("GET"))
        .and(RawPath("/repos/acme/rocket/git/ref/heads%2Fmain"))
        .respond_with(ResponseTemplate::new(200).set_body_json(reference(HEAD)))
        .mount(&server)
        .await;
    // Not a full SHA: resolved first, with the slash encoded.
    Mock::given(method("GET"))
        .and(RawPath("/repos/acme/rocket/git/commits/release%2F1.x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "sha": HEAD })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}/git/refs")))
        .and(body_json(
            json!({ "ref": "refs/heads/feature/login", "sha": HEAD }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ref": "refs/heads/feature/login", "object": { "sha": HEAD, "type": "commit" }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let repo = repo(&server);
    let main = repo.get_branch("main").await.unwrap();
    assert!(main.default);
    assert_eq!(main.sha, HEAD);
    let created = repo
        .create_branch("feature/login", "release/1.x")
        .await
        .unwrap();
    assert_eq!(
        (created.name.as_str(), created.default),
        ("feature/login", false)
    );
}

#[tokio::test]
async fn tags_resolve_to_commits() {
    let refs = json!([
        { "ref": "refs/tags/nightly", "object": { "sha": PARENT, "type": "commit" } },
        { "ref": "refs/tags/v1.2.0", "object": { "sha": TAG_OBJECT, "type": "tag" } }
    ]);
    // The reference says a bare array, the example shows `{ "refs": [...] }`.
    for body in [refs.clone(), json!({ "refs": refs })] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("{ROOT}/git/matching-refs")))
            .and(query_param("ref", "tags/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
        get(
            &server,
            &format!("{ROOT}/git/ref/tags%2Fv1.2.0"),
            json!({ "ref": "refs/tags/v1.2.0", "object": { "sha": TAG_OBJECT, "type": "tag" } }),
        )
        .await;
        get(
            &server,
            &format!("{ROOT}/git/tags/{TAG_OBJECT}"),
            json!({
                "sha": TAG_OBJECT,
                "tag": "v1.2.0",
                "message": "Release v1.2.0",
                "tagger": { "name": "Jane Doe", "email": "jane@acme.dev", "date": "2026-08-01T09:30:00Z" },
                "object": { "sha": HEAD, "type": "commit" }
            }),
        )
        .await;
        let repo = repo(&server);
        let tags = repo.list_tags().await.unwrap();
        assert_eq!(tags.len(), 2);
        assert_eq!(
            (tags[0].name.as_str(), tags[0].sha.as_str()),
            ("nightly", PARENT)
        );
        assert_eq!(tags[0].message, None);
        assert_eq!(tags[1].sha, HEAD);
        assert_eq!(tags[1].message.as_deref(), Some("Release v1.2.0"));
        assert_eq!(tags[1].author.as_ref().unwrap().username, "Jane Doe");
        assert_eq!(repo.get_tag("v1.2.0").await.unwrap(), tags[1]);
    }
}

#[tokio::test]
async fn commits() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{ROOT}/commits/main"),
        commit_body(HEAD, "Add launch telemetry"),
    )
    .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/commits/{HEAD}/files")))
        .and(query_param("excludePatch", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "files": [file_body()] })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/commits")))
        .and(query_param("sha", "main"))
        .and(query_param("path", "src"))
        .and(query_param("since", "2026-08-01T00:00:00Z"))
        .and(query_param("authorEmails", "jane@acme.dev"))
        .and(query_param("pageSize", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "commits": [commit_body(HEAD, "Add launch telemetry")]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/commits")))
        .and(query_param("pageSize", "100"))
        .and(query_param_is_missing("authorEmails"))
        .and(query_param_is_missing("pageToken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "commits": [commit_body(HEAD, "Add launch telemetry")], "nextPageToken": "p2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/commits")))
        .and(query_param("pageToken", "p2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "commits": [commit_body(PARENT, "Fix IGNITION race")]
        })))
        .mount(&server)
        .await;

    let repo = repo(&server);
    let commit = repo.get_commit("main").await.unwrap();
    assert_eq!(commit.sha, HEAD);
    assert_eq!(commit.parents, [PARENT]);
    assert_eq!(commit.stats.unwrap().total, 174);
    assert_eq!(commit.files_changed, ["src/telemetry.ts"]);
    assert_eq!(
        commit.author.unwrap().email.as_deref(),
        Some("jane@acme.dev")
    );

    let by_email = repo
        .list_commits(&ListCommitsOpts {
            branch: Some("main".into()),
            path: Some("src".into()),
            since: Some("2026-08-01T00:00:00Z".parse().unwrap()),
            author: Some("jane@acme.dev".into()),
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(by_email.len(), 1);

    // A name is matched here, over every page.
    let by_name = repo
        .list_commits(&ListCommitsOpts {
            author: Some("jane".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(by_name.len(), 2);
    let found = repo
        .search_commits("ignition", &SearchCommitsOpts::default())
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].sha, PARENT);
}

#[tokio::test]
async fn compare_resolves_refs_with_slashes_and_pins_the_files() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(RawPath("/repos/acme/rocket/git/commits/feature%2Flogin"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "sha": HEAD })))
        .mount(&server)
        .await;
    get(
        &server,
        &format!("{ROOT}/compare/main...{HEAD}"),
        json!({
            "status": "ahead", "aheadBy": 2, "behindBy": 0,
            "baseCommit": { "sha": PARENT }, "headCommit": { "sha": HEAD }
        }),
    )
    .await;
    // `main` may move meanwhile: the files are read at the compared commits, on every page.
    let files = format!("{ROOT}/compare/{PARENT}...{HEAD}/files");
    Mock::given(method("GET"))
        .and(path(&files))
        .and(query_param_is_missing("pageToken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "files": [file_body()], "nextPageToken": "p2"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&files))
        .and(query_param("pageToken", "p2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "files": [file_body()] })))
        .expect(1)
        .mount(&server)
        .await;
    let result = repo(&server)
        .compare_branches("main", "feature/login")
        .await
        .unwrap();
    assert_eq!((result.ahead_by, result.behind_by), (Some(2), Some(0)));
    assert_eq!(result.head, "feature/login");
    assert_eq!((result.total_additions, result.total_deletions), (12, 6));
}

#[tokio::test]
async fn compare_counts_left_out_as_zero() {
    for (body, expected) in [
        (
            json!({ "status": "ahead", "aheadBy": 2 }),
            (Some(2), Some(0)),
        ),
        (
            json!({ "status": "behind", "behindBy": 3 }),
            (Some(0), Some(3)),
        ),
        (json!({ "status": "identical" }), (Some(0), Some(0))),
        // Not a zero: the two disagree, or nothing is known.
        (
            json!({ "status": "diverged", "aheadBy": 2 }),
            (Some(2), None),
        ),
        (json!({ "behindBy": 1 }), (None, Some(1))),
    ] {
        let server = MockServer::start().await;
        get(&server, &format!("{ROOT}/compare/main...dev"), body).await;
        get(
            &server,
            &format!("{ROOT}/compare/main...dev/files"),
            json!({}),
        )
        .await;
        let result = repo(&server).compare_branches("main", "dev").await.unwrap();
        assert_eq!((result.ahead_by, result.behind_by), expected);
    }
}

#[tokio::test]
async fn files_small_empty_large_and_directories() {
    let server = MockServer::start().await;
    let contents = format!("{ROOT}/contents");
    let content = |p: &'static str, body: ResponseTemplate| {
        Mock::given(method("GET"))
            .and(path(contents.clone()))
            .and(query_param("path", p))
            .respond_with(body)
    };
    content(
        "src/telemetry.ts",
        ResponseTemplate::new(200).set_body_json(json!({
            "type": "file", "encoding": "base64", "size": "20", "name": "telemetry.ts",
            "path": "src/telemetry.ts", "sha": BLOB, "content": "Y29uc29sZS5s\nb2coImxhdW5jaCIpOwo=\n"
        })),
    )
    .mount(&server)
    .await;
    content(
        "empty",
        ResponseTemplate::new(200).set_body_json(json!({
            "type": "file", "encoding": "base64", "size": "0", "path": "empty", "sha": PARENT
        })),
    )
    .mount(&server)
    .await;
    content(
        "assets",
        ResponseTemplate::new(200).set_body_json(json!({
            "type": "dir", "path": "assets", "sha": TREE, "entries": []
        })),
    )
    .mount(&server)
    .await;
    for p in ["assets/big.bin", "assets/huge.bin", "assets/odd"] {
        content(p, rpc_error(400, 9, "file is too large"))
            .mount(&server)
            .await;
    }
    get(
        &server,
        &format!("{ROOT}/git/trees/{TREE}"),
        json!({ "sha": TREE, "tree": [
            { "path": "big.bin", "mode": "100644", "type": "blob", "sha": BLOB, "size": 2_000_000 },
            { "path": "huge.bin", "mode": "100644", "type": "blob", "sha": PARENT, "size": 9_000_000 },
            { "path": "odd", "mode": "100644", "type": "blob", "sha": PARENT, "size": 3 }
        ] }),
    )
    .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/git/blobs/{BLOB}")))
        .and(header("accept", "application/vnd.origin.raw"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8, 159, 146]))
        .mount(&server)
        .await;

    let repo = repo(&server);
    let file = repo.get_file("/src/telemetry.ts", None).await.unwrap();
    assert_eq!(file.text().unwrap(), "console.log(\"launch\");\n");
    assert_eq!(file.sha.as_deref(), Some(BLOB));
    assert!(repo.get_file("empty", None).await.unwrap().bytes.is_empty());
    assert!(matches!(
        repo.get_file("assets", None).await,
        Err(Error::Validation(m)) if m.contains("directory")
    ));
    let big = repo.get_file("assets/big.bin", Some("main")).await.unwrap();
    assert_eq!(big.bytes, [0u8, 159, 146]);
    assert_eq!(big.sha.as_deref(), Some(BLOB));
    assert!(matches!(
        repo.get_file("assets/huge.bin", None).await,
        Err(Error::Validation(m)) if m.contains("4 MiB")
    ));
    // Refused for another reason: the server's own message stays.
    assert!(matches!(
        repo.get_file("assets/odd", None).await,
        Err(Error::Validation(m)) if m == "file is too large"
    ));
}

#[tokio::test]
async fn trees_with_prefix_kinds_and_truncation() {
    let server = MockServer::start().await;
    let trees = format!("{ROOT}/git/trees");
    get(
        &server,
        &format!("{trees}/HEAD"),
        json!({ "sha": TREE, "tree": [
            { "path": "README.md", "mode": "100644", "type": "blob", "sha": BLOB, "size": 312 },
            { "path": "link", "mode": "120000", "type": "blob", "sha": BLOB, "size": 4 },
            { "path": "src", "mode": "040000", "type": "tree", "sha": "aaaa" },
            { "path": "vendor", "mode": "160000", "type": "commit", "sha": PARENT }
        ], "truncated": false }),
    )
    .await;
    // `src` is cut off when read recursively, its subtrees are not.
    Mock::given(method("GET"))
        .and(path(format!("{trees}/aaaa")))
        .and(query_param("recursive", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tree": [{ "path": "only-part", "type": "blob", "sha": BLOB }], "truncated": true
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{trees}/aaaa")))
        .and(query_param_is_missing("recursive"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "tree": [
            { "path": "deep", "mode": "040000", "type": "tree", "sha": "bbbb" },
            { "path": "main.ts", "mode": "100644", "type": "blob", "sha": BLOB, "size": 1 }
        ] })))
        .mount(&server)
        .await;
    get(
        &server,
        &format!("{trees}/bbbb"),
        json!({ "tree": [{ "path": "x/y.ts", "mode": "100755", "type": "blob", "sha": BLOB, "size": 2 }] }),
    )
    .await;
    let repo = repo(&server);
    let root = repo.list_tree("", None, false).await.unwrap();
    let kinds: Vec<_> = root.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [
            FileKind::File,
            FileKind::Symlink,
            FileKind::Dir,
            FileKind::Submodule
        ]
    );
    assert_eq!(root[0].size, Some(312));

    let src = repo.list_tree("/src/", None, true).await.unwrap();
    let paths: Vec<_> = src.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["src/deep", "src/main.ts", "src/deep/x/y.ts"]);
    assert_eq!(src[2].name, "y.ts");

    let file = repo.list_tree("README.md", None, false).await.unwrap();
    assert_eq!((file.len(), file[0].path.as_str()), (1, "README.md"));
    assert!(matches!(
        repo.list_tree("nope", None, false).await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn code_search() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}:grep")))
        .and(body_json(json!({
            "query": "emitLaunchTelemetry(",
            "literal": true,
            "caseInsensitive": true,
            "maxResults": 1000,
            "ref": "main",
            "filterPath": "src",
            "includes": ["*.ts"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "matches": [
                { "path": "src/z.ts", "lineNumber": 3, "line": "emitLaunchTelemetry();", "kind": "match",
                  "submatches": [{ "start": 0, "end": 20 }] },
                { "path": "src/telemetry.ts", "lineNumber": 11,
                  "line": "export function emitLaunchTelemetry(stage: string): void {", "kind": "match",
                  "submatches": [{ "start": 16, "end": 37 }] },
                { "path": "src/telemetry.ts", "lineNumber": 12, "line": "  console.log(\"launch\", stage);",
                  "kind": "context", "submatches": [] }
            ],
            "limitHit": false
        })))
        .expect(1)
        .mount(&server)
        .await;
    let hits = repo(&server)
        .search_code(
            "emitLaunchTelemetry(",
            &SearchCodeOpts {
                git_ref: Some("main".into()),
                path: Some("/src/".into()),
                extension: Some(".ts".into()),
                limit: Some(1),
            },
        )
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(
        (hits[0].path.as_str(), hits[0].line),
        ("src/telemetry.ts", Some(11))
    );
    assert_eq!(
        hits[0].url.as_deref(),
        Some("https://cursor.com/codebase/acme/rocket/blob/main/src/telemetry.ts")
    );
}

#[tokio::test]
async fn commit_status_reads_every_page_and_trusts_no_unknown_state() {
    let server = MockServer::start().await;
    let runs = format!("{ROOT}/commits/{HEAD}/check-runs");
    get(
        &server,
        &format!("{ROOT}/git/commits/main"),
        json!({ "sha": HEAD }),
    )
    .await;
    Mock::given(method("GET"))
        .and(path(&runs))
        .and(query_param_is_missing("pageToken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "checkRuns": [
                check_run("unit-tests", "completed", Some("success")),
                check_run("docs", "completed", Some("skipped")),
                check_run("lint", "rerequested", Some("success")),
                check_run("slow", "failing", None),
                check_run("novel", "completed", Some("brand_new"))
            ],
            "nextPageToken": "p2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&runs))
        .and(query_param("pageToken", "p2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "checkRuns": [check_run("deploy", "completed", Some("timed_out"))]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let status = repo(&server).get_commit_status("main").await.unwrap();
    assert_eq!(status.sha, HEAD);
    assert_eq!(status.state, CommitStatusState::Failure);
    let states: Vec<_> = status.checks.iter().map(|c| c.state).collect();
    assert_eq!(
        states,
        [
            CommitStatusState::Success,
            CommitStatusState::Success,
            CommitStatusState::Pending,
            CommitStatusState::Failure,
            CommitStatusState::Unknown,
            CommitStatusState::Failure
        ]
    );
    assert_eq!(status.checks[3].description.as_deref(), Some("failing"));
    assert_eq!(
        status.checks[0].target_url.as_deref(),
        Some("https://ci.acme.dev/runs/8842")
    );
}

#[tokio::test]
async fn unknown_conclusion_next_to_success_is_not_green() {
    for (extra, expected) in [
        (
            check_run("novel", "completed", Some("brand_new")),
            CommitStatusState::Unknown,
        ),
        (
            check_run("novel", "completed", None),
            CommitStatusState::Unknown,
        ),
        (
            check_run("novel", "dreaming", None),
            CommitStatusState::Unknown,
        ),
        (
            check_run("docs", "completed", Some("neutral")),
            CommitStatusState::Success,
        ),
        (
            check_run("docs", "completed", Some("cancelled")),
            CommitStatusState::Error,
        ),
    ] {
        let server = MockServer::start().await;
        get(
            &server,
            &format!("{ROOT}/commits/{HEAD}/check-runs"),
            json!({ "checkRuns": [check_run("unit-tests", "completed", Some("success")), extra] }),
        )
        .await;
        let status = repo(&server).get_commit_status(HEAD).await.unwrap();
        assert_eq!(status.state, expected);
    }
}

#[tokio::test]
async fn pull_request_fields_and_mergeability() {
    let server = MockServer::start().await;
    get(&server, &format!("{ROOT}/pulls/17"), pull_body()).await;
    let tip = Mock::given(method("GET"))
        .and(path(format!("{ROOT}/git/ref/heads%2Fmain")))
        .respond_with(ResponseTemplate::new(200).set_body_json(reference(BASE_TIP)))
        .mount_as_scoped(&server)
        .await;
    let repo = repo(&server);
    let pr = repo.get_pull_request(17).await.unwrap();
    assert_eq!((pr.number, pr.state), (17, PullRequestState::Open));
    assert_eq!(
        (pr.source_branch.as_str(), pr.target_branch.as_str()),
        ("add-telemetry", "main")
    );
    assert_eq!(pr.head_sha.as_deref(), Some(HEAD));
    assert_eq!(pr.head_repo.as_deref(), Some("acme/rocket"));
    assert_eq!(pr.from_fork, Some(false));
    assert_eq!(pr.mergeable, Some(true));
    assert_eq!(pr.labels[0].color, "d73a4a");
    assert_eq!((pr.additions, pr.changed_files), (Some(128), Some(5)));
    assert_eq!(pr.author.unwrap().username, "jane@acme.dev");
    assert_eq!(
        pr.url.as_deref(),
        Some("https://cursor.com/codebase/acme/rocket/pull/17")
    );
    drop(tip);

    // The base moved since the test merge: its answer no longer holds.
    get(
        &server,
        &format!("{ROOT}/git/ref/heads%2Fmain"),
        reference(HEAD),
    )
    .await;
    assert_eq!(repo.get_pull_request(17).await.unwrap().mergeable, None);
}

#[tokio::test]
async fn pull_requests_with_missing_fields_decode() {
    let server = MockServer::start().await;
    // Protobuf JSON leaves out empty fields; deleted authors are absent.
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/pulls")))
        .and(query_param("state", "all"))
        .and(query_param_is_missing("pageToken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "pullRequests": [
                { "number": "20", "state": "open", "draft": true, "title": "wip",
                  "head": { "ref": "refs/heads/wip" }, "base": { "ref": "refs/heads/main" },
                  "version": { "number": "1", "headSha": HEAD } },
                { "number": 19, "state": "closed", "body": null, "author": null, "labels": null,
                  "head": null, "base": null, "stack": null, "version": null }
            ],
            "nextPageToken": "p2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/pulls")))
        .and(query_param("pageToken", "p2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "pullRequests": [
                { "number": "18", "state": "closed", "merged": true,
                  "mergedAt": "2026-08-03T10:15:00Z", "closedAt": "2026-08-03T10:15:00Z",
                  "author": { "serviceAccount": { "id": "sa_1", "type": "grok_bot", "displayName": "Grok Bot" } } },
                { "number": "17", "state": "open",
                  "author": { "user": { "id": "user_1", "email": "", "displayName": "Jane Doe", "handle": "jane" } } }
            ]
        })))
        .mount(&server)
        .await;
    let prs = repo(&server)
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::All,
            ..Default::default()
        })
        .await
        .unwrap();
    let numbers: Vec<_> = prs.iter().map(|p| p.number).collect();
    assert_eq!(numbers, [20, 19, 18, 17]);
    assert!(prs[0].draft);
    assert_eq!(
        (prs[0].source_branch.as_str(), prs[0].head_sha.as_deref()),
        ("wip", Some(HEAD))
    );
    assert_eq!(prs[1].state, PullRequestState::Closed);
    assert_eq!((prs[1].body.as_str(), &prs[1].author), ("", &None));
    assert_eq!(prs[2].state, PullRequestState::Merged);
    assert_eq!(prs[2].author.as_ref().unwrap().username, "Grok Bot");
    let jane = prs[3].author.as_ref().unwrap();
    assert_eq!((jane.username.as_str(), &jane.email), ("jane", &None));
    assert_eq!(jane.url.as_deref(), Some("https://cursor.com/@jane"));
}

#[tokio::test]
async fn pull_request_list_filters_and_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/pulls")))
        .and(query_param("state", "open"))
        .and(query_param("head", "add-telemetry"))
        .and(query_param("pageSize", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "pullRequests": [pull_body()], "nextPageToken": "more"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let prs = repo(&server)
        .list_pull_requests(&ListPullRequestsOpts {
            head_branch: Some("add-telemetry".into()),
            limit: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(prs.len(), 1);
}

#[tokio::test]
async fn mirrors_say_where_pull_requests_and_checks_are() {
    let server = MockServer::start().await;
    get(&server, ROOT, mirror_body()).await;
    // A user token gets an empty list, an installation token a 403.
    get(&server, &format!("{ROOT}/pulls"), json!({})).await;
    get(
        &server,
        &format!("{ROOT}/commits/{HEAD}/check-runs"),
        json!({ "checkRuns": [] }),
    )
    .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/pulls/17")))
        .respond_with(rpc_error(404, 5, "resource not found"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/pulls/17/comments")))
        .respond_with(rpc_error(403, 7, "permission denied"))
        .mount(&server)
        .await;
    for verb in ["POST", "PATCH", "DELETE"] {
        Mock::given(method(verb))
            .respond_with(rpc_error(400, 9, "repository is mirrored"))
            .mount(&server)
            .await;
    }
    get(&server, &format!("{ROOT}/labels"), json!({})).await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/pulls/comments/cmt_1")))
        .respond_with(rpc_error(404, 5, "resource not found"))
        .mount(&server)
        .await;
    let repo = repo(&server);
    assert_mirror_error(
        repo.list_pull_requests(&ListPullRequestsOpts::default())
            .await,
    );
    assert_mirror_error(repo.get_pull_request(17).await);
    assert_mirror_error(repo.list_pr_comments(17).await);
    assert_mirror_error(repo.list_pr_review_threads(17).await);
    assert_mirror_error(repo.add_pr_comment(17, "hi").await);
    assert_mirror_error(
        repo.merge_pull_request(17, &MergePullRequest::default())
            .await,
    );
    assert_mirror_error(repo.get_commit_status(HEAD).await);
    assert_mirror_error(repo.create_branch("x", HEAD).await);
    assert_mirror_error(repo.update_pr_comment(17, "cmt_1", "x").await);
    assert_mirror_error(repo.delete_pr_comment(17, "cmt_1").await);
    assert_mirror_error(repo.list_comment_reactions(17, "cmt_1", true).await);
    assert_mirror_error(repo.add_comment_reaction(17, "cmt_1", "heart", true).await);
    assert_mirror_error(
        repo.remove_comment_reaction(17, "cmt_1", "heart", true)
            .await,
    );
    assert_mirror_error(repo.resolve_pr_review_thread(17, "cth_1", true).await);
    assert_mirror_error(repo.delete_label("bug").await);
    assert!(repo.list_labels().await.unwrap().is_empty());
    // The code of a mirror stays readable.
    assert_eq!(repo.get_info().await.unwrap().name, "rocket");
}

#[tokio::test]
async fn native_repository_keeps_the_server_answers() {
    let server = MockServer::start().await;
    get(&server, ROOT, repo_body()).await;
    get(&server, &format!("{ROOT}/pulls"), json!({})).await;
    get(
        &server,
        &format!("{ROOT}/commits/{HEAD}/check-runs"),
        json!({}),
    )
    .await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/pulls/404")))
        .respond_with(rpc_error(404, 5, "resource not found"))
        .mount(&server)
        .await;
    let repo = repo(&server);
    assert!(
        repo.list_pull_requests(&ListPullRequestsOpts::default())
            .await
            .unwrap()
            .is_empty()
    );
    let status = repo.get_commit_status(HEAD).await.unwrap();
    assert_eq!(status.state, CommitStatusState::Unknown);
    assert!(matches!(
        repo.get_pull_request(404).await,
        Err(Error::NotFound(m)) if m == "resource not found"
    ));
}

#[tokio::test]
async fn create_pull_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}/pulls")))
        .and(body_json(json!({
            "title": "Add launch telemetry", "body": "", "head": "add-telemetry", "base": "main",
            "draft": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull_body()))
        .expect(1)
        .mount(&server)
        .await;
    let pr = repo(&server)
        .create_pull_request(&CreatePullRequest {
            title: "Add launch telemetry".into(),
            body: String::new(),
            head_branch: "add-telemetry".into(),
            base_branch: "main".into(),
            draft: true,
        })
        .await
        .unwrap();
    assert_eq!(pr.number, 17);
}

#[tokio::test]
async fn update_pull_request_never_publishes_a_draft() {
    // (current pull request, expected PATCH body)
    let mut draft = pull_body();
    draft["draft"] = json!(true);
    let mut closed_draft = draft.clone();
    closed_draft["state"] = json!("closed");
    let mut closed = pull_body();
    closed["state"] = json!("closed");
    for (current, expected) in [
        (draft, json!({ "title": "New" })),
        (
            closed_draft,
            json!({ "title": "New", "state": "open", "draft": true }),
        ),
        (closed, json!({ "title": "New", "state": "open" })),
    ] {
        let server = MockServer::start().await;
        get(&server, &format!("{ROOT}/pulls/17"), current).await;
        Mock::given(method("PATCH"))
            .and(path(format!("{ROOT}/pulls/17")))
            .and(body_json(expected))
            .respond_with(ResponseTemplate::new(200).set_body_json(pull_body()))
            .expect(1)
            .mount(&server)
            .await;
        repo(&server)
            .update_pull_request(
                17,
                &UpdatePullRequest {
                    title: Some("New".into()),
                    state: Some(IssueState::Open),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    }

    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path(format!("{ROOT}/pulls/17")))
        .and(body_json(
            json!({ "body": "", "base": "release", "state": "closed" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull_body()))
        .expect(1)
        .mount(&server)
        .await;
    repo(&server)
        .update_pull_request(
            17,
            &UpdatePullRequest {
                body: Some(String::new()),
                base_branch: Some("release".into()),
                state: Some(IssueState::Closed),
                ..Default::default()
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn pull_request_files_and_diff() {
    let server = MockServer::start().await;
    let files = format!("{ROOT}/pulls/17/files");
    Mock::given(method("GET"))
        .and(path(&files))
        .and(query_param_is_missing("pageToken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "files": [
                file_body(),
                { "filename": "new.txt", "status": "added", "additions": 1, "deletions": 0,
                  "patch": "@@ -0,0 +1 @@\n+hello" },
                { "filename": "gone.txt", "status": "removed", "additions": 0, "deletions": 1,
                  "patch": "@@ -1 +0,0 @@\n-bye\n" }
            ],
            "nextPageToken": "p2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&files))
        .and(query_param("pageToken", "p2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "files": [
                { "filename": "src/größe.ts", "status": "renamed", "previousFilename": "src/size.ts",
                  "additions": 0, "deletions": 0, "patch": "" },
                { "filename": "logo.png", "status": "modified" },
                { "filename": "lock.json", "status": "modified", "additions": 90000, "patchTooLarge": true }
            ]
        })))
        .mount(&server)
        .await;
    let repo = repo(&server);
    let listed = repo.list_pr_files(17).await.unwrap();
    assert_eq!(listed.len(), 6);
    assert_eq!((listed[0].additions, listed[0].deletions), (6, 3));
    assert!(listed[0].patch.as_ref().unwrap().starts_with("@@ -12,6"));
    assert_eq!(listed[4].patch, None);

    let diff = repo.get_pr_diff(17).await.unwrap();
    assert!(diff.starts_with(
        "diff --git a/src/telemetry.ts b/src/telemetry.ts\n--- a/src/telemetry.ts\n+++ b/src/telemetry.ts\n@@ -12,6"
    ));
    assert!(diff.contains(
        "diff --git a/new.txt b/new.txt\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+hello\ndiff"
    ));
    assert!(diff.contains("--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n"));
    assert!(diff.contains(
        "diff --git a/src/size.ts \"b/src/gr\\303\\266\\303\\237e.ts\"\nrename from src/size.ts\nrename to \"src/gr\\303\\266\\303\\237e.ts\"\n"
    ));
    assert!(diff.contains("diff --git a/lock.json b/lock.json\n# patch larger than 1 MiB"));
}

#[tokio::test]
async fn comments_and_threads_are_split_and_round_trip() {
    let server = MockServer::start().await;
    let general = json!({ "id": "cth_general", "path": "" });
    let mut old_file_thread = thread_body(true);
    old_file_thread["id"] = json!("cth_old");
    old_file_thread["version"]["headSha"] = json!(PARENT);
    old_file_thread["startLine"] = json!(0);
    old_file_thread["endLine"] = json!(0);
    let mut orphan = comment_body("cmt_4", general.clone(), "agreed");
    orphan.as_object_mut().unwrap().remove("author");
    let comments = format!("{ROOT}/pulls/17/comments");
    Mock::given(method("GET"))
        .and(path(&comments))
        .and(query_param_is_missing("pageToken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "comments": [
                comment_body("cmt_1", general, "Looks good"),
                comment_body("cmt_2", thread_body(false), "Should the retry budget be configurable?")
            ],
            "nextPageToken": "p2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&comments))
        .and(query_param("pageToken", "p2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "comments": [
                comment_body("cmt_3", thread_body(false), "Agreed"),
                orphan,
                comment_body("cmt_5", old_file_thread, "Whole file")
            ]
        })))
        .mount(&server)
        .await;
    get(&server, &format!("{ROOT}/pulls/17"), pull_body()).await;

    let repo = repo(&server);
    let general = repo.list_pr_comments(17).await.unwrap();
    let ids: Vec<_> = general.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["cmt_1", "cmt_4"]);
    assert_eq!(general[1].reply_to.as_deref(), Some("cmt_1"));
    assert_eq!(general[1].author.username, "ghost");

    let threads = repo.list_pr_review_threads(17).await.unwrap();
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].id, "cth_01k2ja2000e0080000000000s6");
    assert_eq!(threads[0].path.as_deref(), Some("src/telemetry/retry.ts"));
    assert_eq!(threads[0].line, Some(45));
    assert!(!threads[0].is_resolved && !threads[0].is_outdated);
    assert_eq!(threads[0].comments.len(), 2);
    assert_eq!(threads[0].comments[1].reply_to.as_deref(), Some("cmt_2"));
    assert_eq!(threads[1].line, None);
    assert!(threads[1].is_resolved && threads[1].is_outdated);

    // Listed ids work in every write.
    Mock::given(method("PATCH"))
        .and(path(format!("{ROOT}/pulls/comments/cmt_1")))
        .and(body_json(json!({ "body": "edited" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(comment_body(
            "cmt_1",
            json!({ "id": "cth_general" }),
            "edited",
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{ROOT}/pulls/comments/cmt_1")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(&comments))
        .and(body_json(json!({
            "body": "ok", "threadId": "cth_01k2ja2000e0080000000000s6"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(comment_body(
            "cmt_6",
            thread_body(false),
            "ok",
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(format!(
            "{ROOT}/pulls/threads/cth_01k2ja2000e0080000000000s6"
        )))
        .and(body_json(json!({ "resolved": true })))
        .respond_with(ResponseTemplate::new(200).set_body_json(thread_body(true)))
        .expect(1)
        .mount(&server)
        .await;
    let edited = repo
        .update_pr_comment(17, &general[0].id, "edited")
        .await
        .unwrap();
    assert_eq!(edited.body, "edited");
    repo.delete_pr_comment(17, &general[0].id).await.unwrap();
    let reply = repo
        .reply_pr_review_thread(17, &threads[0].id, "ok")
        .await
        .unwrap();
    assert_eq!(reply.id, "cmt_6");
    repo.resolve_pr_review_thread(17, &threads[0].id, true)
        .await
        .unwrap();
}

#[tokio::test]
async fn inline_comment_is_pinned_to_the_version_of_its_commit() {
    let server = MockServer::start().await;
    get(&server, &format!("{ROOT}/pulls/17"), pull_body()).await;
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}/pulls/17/comments")))
        .and(body_json(json!({
            "body": "Why?",
            "inline": { "path": "src/telemetry/retry.ts", "side": "right", "startLine": 42 },
            "versionNumber": "3"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(comment_body(
            "cmt_7",
            thread_body(false),
            "Why?",
        )))
        .expect(1)
        .mount(&server)
        .await;
    let repo = repo(&server);
    let mut req = CreatePullRequestReviewComment {
        number: 17,
        body: "Why?".into(),
        commit_id: HEAD.into(),
        path: "src/telemetry/retry.ts".into(),
        line: 42,
    };
    assert_eq!(repo.add_pr_review_comment(&req).await.unwrap().id, "cmt_7");
    req.commit_id = PARENT.into();
    assert!(matches!(
        repo.add_pr_review_comment(&req).await,
        Err(Error::Validation(_))
    ));
}

#[tokio::test]
async fn reactions_use_the_emoji_as_placed() {
    let server = MockServer::start().await;
    let mut comment = comment_body("cmt_1", json!({ "id": "cth_general" }), "hi");
    comment["reactions"] = json!([
        { "content": "heart", "reactor": { "user": { "id": "user_1", "email": "jane@acme.dev" } }, "emoji": "\u{2764}" },
        { "content": "heart", "reactor": { "app": { "id": "app_1", "displayName": "Acme CI" } }, "emoji": "\u{2764}\u{FE0F}" },
        { "content": "CONTENT_UNSPECIFIED", "emoji": "\u{2705}" }
    ]);
    let at = format!("{ROOT}/pulls/comments/cmt_1");
    get(&server, &at, comment).await;
    Mock::given(method("POST"))
        .and(path(format!("{at}/reactions")))
        .and(body_json(json!({ "emoji": "\u{1F44D}" })))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;
    for raw in [
        "/repos/acme/rocket/pulls/comments/cmt_1/reactions/%E2%9D%A4",
        "/repos/acme/rocket/pulls/comments/cmt_1/reactions/%E2%9D%A4%EF%B8%8F",
        "/repos/acme/rocket/pulls/comments/cmt_1/reactions/%E2%9C%85",
    ] {
        Mock::given(method("DELETE"))
            .and(RawPath(raw))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
    }
    let repo = repo(&server);
    let listed = repo
        .list_comment_reactions(17, "cmt_1", true)
        .await
        .unwrap();
    let contents: Vec<_> = listed.iter().map(|r| r.content.as_str()).collect();
    assert_eq!(contents, ["heart", "heart", "\u{2705}"]);
    assert_eq!(listed[1].user.as_ref().unwrap().username, "Acme CI");
    assert!(listed[2].user.is_none());

    for thumb in ["thumbsup", "\u{1F44D}"] {
        let added = repo
            .add_comment_reaction(17, "cmt_1", thumb, true)
            .await
            .unwrap();
        assert_eq!(added.content, "+1");
    }
    assert!(matches!(
        repo.add_comment_reaction(17, "cmt_1", "shipit", true).await,
        Err(Error::Validation(_))
    ));
    repo.remove_comment_reaction(17, "cmt_1", "heart", true)
        .await
        .unwrap();
    repo.remove_comment_reaction(17, "cmt_1", "\u{2705}", true)
        .await
        .unwrap();
    assert!(matches!(
        repo.remove_comment_reaction(17, "cmt_1", "eyes", true)
            .await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn submit_review() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}/pulls/17/reviews")))
        .and(body_json(
            json!({ "verdict": "request_changes", "body": "Two anchors need attention." }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "rev_01k2ja2000e0080000000000f6",
            "author": { "user": { "id": "user_01k2ja2000e0080000000000c3", "email": "jane@acme.dev" } },
            "verdict": "request_changes",
            "body": "Two anchors need attention.",
            "submittedAt": "2026-08-02T15:00:00Z",
            "pullRequestVersion": { "number": "3", "headSha": HEAD, "baseSha": PARENT }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let review = repo(&server)
        .submit_pr_review(
            17,
            &SubmitReview {
                event: ReviewEvent::RequestChanges,
                body: "Two anchors need attention.".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(review.id, "rev_01k2ja2000e0080000000000f6");
    assert_eq!(review.created_at.to_rfc3339(), "2026-08-02T15:00:00+00:00");
}

async fn mount_merge(server: &MockServer, merge_method: &str) {
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}/pulls/17/merge")))
        .and(body_json(
            json!({ "mergeMethod": merge_method, "expectedHeadSha": HEAD }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "mergeCommitSha": "5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b7c6d",
            "mergedPullNumbers": ["17"]
        })))
        .expect(1)
        .mount(server)
        .await;
}

fn squash_and_delete() -> MergePullRequest {
    MergePullRequest {
        method: MergeMethod::Squash,
        delete_branch: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn merge_pins_the_head_and_deletes_the_branch() {
    let server = MockServer::start().await;
    get(&server, &format!("{ROOT}/pulls/17"), pull_body()).await;
    mount_merge(&server, "squash").await;
    get(
        &server,
        &format!("{ROOT}/git/ref/heads%2Fadd-telemetry"),
        reference(HEAD),
    )
    .await;
    Mock::given(method("DELETE"))
        .and(RawPath("/repos/acme/rocket/git/refs/heads%2Fadd-telemetry"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    repo(&server)
        .merge_pull_request(17, &squash_and_delete())
        .await
        .unwrap();
}

#[tokio::test]
async fn merge_keeps_a_branch_that_moved_and_accepts_one_that_is_gone() {
    // Already removed by the repository's `deleteBranchOnMerge`.
    let server = MockServer::start().await;
    get(&server, &format!("{ROOT}/pulls/17"), pull_body()).await;
    mount_merge(&server, "squash").await;
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/git/ref/heads%2Fadd-telemetry")))
        .respond_with(rpc_error(404, 5, "resource not found"))
        .mount(&server)
        .await;
    repo(&server)
        .merge_pull_request(17, &squash_and_delete())
        .await
        .unwrap();

    // Someone pushed after the merge: no DELETE is mounted, and the error says it was merged.
    let server = MockServer::start().await;
    get(&server, &format!("{ROOT}/pulls/17"), pull_body()).await;
    mount_merge(&server, "squash").await;
    get(
        &server,
        &format!("{ROOT}/git/ref/heads%2Fadd-telemetry"),
        reference(PARENT),
    )
    .await;
    match repo(&server)
        .merge_pull_request(17, &squash_and_delete())
        .await
    {
        Err(Error::Validation(m)) => assert!(m.contains("was merged, but"), "{m}"),
        other => panic!("{other:?}"),
    }
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| r.method.as_str() != "DELETE"));
}

#[tokio::test]
async fn merge_reports_a_moved_head() {
    let server = MockServer::start().await;
    get(&server, ROOT, repo_body()).await;
    get(&server, &format!("{ROOT}/pulls/17"), pull_body()).await;
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}/pulls/17/merge")))
        .respond_with(rpc_error(409, 10, "pull request head has moved"))
        .mount(&server)
        .await;
    assert!(matches!(
        repo(&server).merge_pull_request(17, &squash_and_delete()).await,
        Err(Error::Validation(m)) if m == "pull request head has moved"
    ));
}

#[tokio::test]
async fn merge_refuses_to_land_an_open_stack_parent() {
    let mut stacked = pull_body();
    stacked["stack"] = json!({
        "id": "stk_01k2ja2000e0080000000000s1",
        "parentPullRequest": { "id": "pr_01k2ja2000e0080000000000d3", "number": "16" }
    });
    let mut parent = pull_body();
    parent["number"] = json!("16");

    let server = MockServer::start().await;
    get(&server, &format!("{ROOT}/pulls/17"), stacked.clone()).await;
    get(&server, &format!("{ROOT}/pulls/16"), parent.clone()).await;
    match repo(&server)
        .merge_pull_request(17, &MergePullRequest::default())
        .await
    {
        Err(Error::Validation(m)) => assert!(m.contains("merge #16 first"), "{m}"),
        other => panic!("{other:?}"),
    }

    parent["state"] = json!("closed");
    parent["merged"] = json!(true);
    let server = MockServer::start().await;
    get(&server, &format!("{ROOT}/pulls/17"), stacked).await;
    get(&server, &format!("{ROOT}/pulls/16"), parent).await;
    mount_merge(&server, "merge").await;
    repo(&server)
        .merge_pull_request(17, &MergePullRequest::default())
        .await
        .unwrap();
}

#[tokio::test]
async fn labels() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{ROOT}/labels"),
        json!({ "labels": [{
            "id": "lbl_01k2ja2000e0080000000000m1", "name": "bug", "color": "d73a4a",
            "description": "Something isn't working"
        }, { "id": "lbl_2", "name": "bare" }] }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}/labels")))
        .and(body_json(
            json!({ "name": "needs/review", "color": "d73a4a" }),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "name": "needs/review", "color": "d73a4a" })),
        )
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(RawPath("/repos/acme/rocket/labels/needs%2Freview"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let repo = repo(&server);
    let labels = repo.list_labels().await.unwrap();
    assert_eq!(labels[0].description, "Something isn't working");
    assert_eq!(labels[1].color, "");
    let created = repo
        .create_label(&CreateLabel {
            name: "needs/review".into(),
            color: "#d73a4a".into(),
            description: None,
        })
        .await
        .unwrap();
    repo.delete_label(&created.name).await.unwrap();
}

fn mount_tip(sha: &'static str) -> Mock {
    Mock::given(method("GET"))
        .and(path(format!("{ROOT}/git/ref/heads%2Ffix")))
        .respond_with(ResponseTemplate::new(200).set_body_json(reference(sha)))
}

#[tokio::test]
async fn file_commits_keep_the_mode_and_check_the_expected_blob() {
    use crate::traits::ForgeRepository;

    let server = MockServer::start().await;
    mount_tip(HEAD).mount(&server).await;
    get(
        &server,
        &format!("{ROOT}/git/trees/{HEAD}"),
        json!({ "tree": [{ "path": "run.sh", "mode": "100755", "type": "blob", "sha": BLOB, "size": 3 }] }),
    )
    .await;
    let created = json!({
        "sha": "5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b7c6d",
        "treeSha": TREE,
        "previousHeadSha": HEAD
    });
    let commits = format!("{ROOT}/git/commits:createFromFiles");
    Mock::given(method("POST"))
        .and(path(&commits))
        .and(body_json(json!({
            "targetBranch": "fix",
            "expectedHeadSha": HEAD,
            "message": "Update run.sh",
            "author": { "name": "Jane Doe", "email": "jane@acme.dev" },
            "files": [{ "path": "run.sh", "content": "aGkK", "encoding": "base64", "mode": "executable" }]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(created.clone()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(&commits))
        .and(body_partial_json(
            json!({ "files": [{ "path": "run.sh", "delete": true }] }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(created.clone()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(&commits))
        .and(body_partial_json(json!({
            "files": [{ "path": "new.txt", "content": "bmV3", "encoding": "base64" }]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(created))
        .expect(1)
        .mount(&server)
        .await;

    let opts = opts(&server);
    let repo_ref = parse_repo_url("https://origin.cursor.com/acme/rocket", &opts).unwrap();
    let provider = CursorOriginRepository::new(repo_ref, &opts)
        .unwrap()
        .with_commit_author("Jane Doe", "jane@acme.dev");
    provider
        .upsert_file("run.sh", "fix", b"hi\n", "Update run.sh", Some(BLOB))
        .await
        .unwrap();
    provider
        .upsert_file("new.txt", "fix", b"new", "Add new.txt", None)
        .await
        .unwrap();
    provider
        .delete_file("run.sh", "fix", "Delete run.sh", Some(BLOB))
        .await
        .unwrap();
    assert!(matches!(
        provider
            .upsert_file("run.sh", "fix", b"x", "m", Some(PARENT))
            .await,
        Err(Error::Validation(m)) if m.contains("no longer at")
    ));
}

#[cfg(feature = "diff")]
#[tokio::test]
async fn pull_request_from_diff() {
    let server = MockServer::start().await;
    get(&server, ROOT, repo_body()).await;
    get(
        &server,
        &format!("{ROOT}/git/ref/heads%2Fmain"),
        reference(HEAD),
    )
    .await;
    get(
        &server,
        &format!("{ROOT}/contents"),
        json!({ "type": "file", "encoding": "base64", "path": "hello.txt", "sha": BLOB, "content": "b2xkCg==" }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}/git/refs")))
        .respond_with(ResponseTemplate::new(200).set_body_json(reference(HEAD)))
        .expect(1)
        .mount(&server)
        .await;
    mount_tip(HEAD).mount(&server).await;
    get(
        &server,
        &format!("{ROOT}/git/trees/{HEAD}"),
        json!({ "tree": [{ "path": "hello.txt", "mode": "100644", "type": "blob", "sha": BLOB }] }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}/git/commits:createFromFiles")))
        .and(body_partial_json(json!({
            "files": [{ "path": "hello.txt", "content": "bmV3Cg==", "encoding": "base64" }]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "sha": PARENT })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{ROOT}/pulls")))
        .and(body_partial_json(json!({ "head": "fix", "base": "main" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull_body()))
        .expect(1)
        .mount(&server)
        .await;
    let pr = repo(&server)
        .create_pull_request_from_diff(&crate::CreatePullRequestFromDiff {
            title: "Fix".into(),
            body: String::new(),
            base_branch: "main".into(),
            diff: "--- a/hello.txt\n+++ b/hello.txt\n@@ -1 +1 @@\n-old\n+new\n".into(),
            head_branch: Some("fix".into()),
            draft: false,
        })
        .await
        .unwrap();
    assert_eq!(pr.number, 17);
}

#[tokio::test]
async fn owner_lists_repositories_with_user_and_installation_tokens() {
    let server = MockServer::start().await;
    get(
        &server,
        "/repos/acme",
        json!({ "repositories": [repo_body()] }),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/namespaces"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "namespaces": [
                { "namespace": { "slug": "jane", "id": "ns_2", "type": "user" }, "viewerCanCreateRepositories": false },
                { "namespace": { "slug": "Acme", "id": "ns_1", "type": "team" }, "viewerCanCreateRepositories": true }
            ]
        })))
        .mount(&server)
        .await;
    let acme = owner(&server);
    assert_eq!(acme.name(), "acme");
    assert_eq!(acme.get_user().await.unwrap().username, "Acme");
    let repos = acme
        .list_repositories(&ListOwnerReposOpts::default())
        .await
        .unwrap();
    assert_eq!(repos[0].full_name, "acme/rocket");

    // The handle shares the owner's client and token, and keeps the web base.
    Mock::given(method("GET"))
        .and(path(ROOT))
        .and(header("authorization", format!("Bearer {TOKEN}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "name": "rocket" })))
        .expect(1)
        .mount(&server)
        .await;
    let opened = acme.open_repository("rocket").unwrap();
    assert_eq!((opened.owner(), opened.name()), ("acme", "rocket"));
    assert_eq!(
        opened.get_info().await.unwrap().html_url,
        "https://cursor.com/codebase/acme/rocket"
    );

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme"))
        .respond_with(rpc_error(403, 7, "permission denied"))
        .mount(&server)
        .await;
    let mut foreign = repo_body();
    foreign["owner"]["slug"] = json!("other");
    get(
        &server,
        "/installation/repos",
        json!({ "repositories": [foreign, repo_body()] }),
    )
    .await;
    let repos = owner(&server)
        .list_repositories(&ListOwnerReposOpts::default())
        .await
        .unwrap();
    assert_eq!(repos.len(), 1);
    assert_eq!(repos[0].owner, "acme");
}

#[tokio::test]
async fn owner_listing_keeps_the_fallbacks_own_errors() {
    // (status of `/installation/repos`, whether the caller sees the first 403 instead)
    for (status, expect_denied) in [(429, false), (400, false), (403, true)] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/acme"))
            .respond_with(rpc_error(403, 7, "user credential required"))
            .mount(&server)
            .await;
        let mut answer = rpc_error(status, 8, "from the fallback");
        if status == 429 {
            answer = answer.insert_header("retry-after", "60");
        }
        Mock::given(method("GET"))
            .and(path("/installation/repos"))
            .respond_with(answer)
            .mount(&server)
            .await;
        let err = owner(&server)
            .list_repositories(&ListOwnerReposOpts::default())
            .await
            .unwrap_err();
        match (status, &err) {
            (429, Error::RateLimited { reset_at, .. }) => assert!(reset_at.is_some()),
            (400, Error::Validation(_)) | (403, _) => {}
            _ => panic!("{err:?}"),
        }
        assert_eq!(
            err.to_string().contains("user credential required"),
            expect_denied
        );
    }
}

#[tokio::test]
async fn owner_creates_and_deletes_repositories() {
    let server = MockServer::start().await;
    for (name, visibility) in [("secret", "private"), ("shared", "internal")] {
        let mut body = repo_body();
        body["visibility"] = json!(visibility);
        Mock::given(method("POST"))
            .and(path("/repos/acme"))
            .and(body_json(json!({ "name": name, "visibility": visibility })))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/rocket"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let acme = owner(&server);
    let mut req = CreateRepoRequest {
        name: "secret".into(),
        description: String::new(),
        private: true,
    };
    assert!(acme.create_repository(&req).await.unwrap().private);
    req.name = "shared".into();
    req.private = false;
    // `internal` is still not public.
    assert!(acme.create_repository(&req).await.unwrap().private);
    req.description = "text".into();
    assert!(matches!(
        acme.create_repository(&req).await,
        Err(Error::NotSupported { .. })
    ));
    acme.delete_repository("rocket").await.unwrap();
}
