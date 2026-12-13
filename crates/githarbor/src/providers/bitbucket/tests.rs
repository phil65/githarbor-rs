//! Response bodies are shortened copies of live responses of `snakeyaml/snakeyaml` and
//! `atlassian/aui` (2026-12-12) or of the examples in the Bitbucket OpenAPI document.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::{
    body_json, body_partial_json, header, method, path, query_param, query_param_is_missing,
};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

use super::{BitbucketOwner, BitbucketRepository, PollConfig, repo_slug, split_patches};
use crate::traits::ForgeRepository;
use crate::{
    ClientOptions, CommitStatusState, CreatePullRequest, CreatePullRequestReviewComment,
    CreateRelease, CreateRepoRequest, DispatchWorkflow, Error, FileKind, ForgeKind,
    GetLatestReleaseOpts, IssueState, IssueStateFilter, ListCommitsOpts, ListContributorsOpts,
    ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts, ListReleasesOpts,
    ListWorkflowRunsOpts, MergeMethod, MergePullRequest, Owner, PullRequestState,
    PullRequestStateFilter, Repository, ReviewEvent, SearchCodeOpts, SearchCommitsOpts,
    SubmitReview, UpdatePullRequest, UploadReleaseAsset, parse_owner_url, parse_repo_url,
};

const R: &str = "/repositories/acme/demo";
const TOKEN: &str = "ATCTT-secret";
const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PIPE: &str = "434e558d-a2c5-4bee-9e0d-b1f3253d7a32";
const PIPE_SEG: &str = "%7B434e558d-a2c5-4bee-9e0d-b1f3253d7a32%7D";
const STEP: &str = "57c462bd-4727-40c3-b9f1-ede7d76de019";
const STEP_SEG: &str = "%7B57c462bd-4727-40c3-b9f1-ede7d76de019%7D";

/// Matches requests without the given header.
struct NoHeader(&'static str);

impl Match for NoHeader {
    fn matches(&self, request: &Request) -> bool {
        !request.headers.contains_key(self.0)
    }
}

fn opts(server: &MockServer, token: &str) -> ClientOptions {
    ClientOptions::default()
        .with_base_url(server.uri())
        .with_token(token)
        .with_cli_credentials(false)
        .with_max_retries(0)
}

fn provider(server: &MockServer, token: &str) -> BitbucketRepository {
    let opts = opts(server, token);
    let repo_ref = parse_repo_url("https://bitbucket.org/acme/demo", &opts).unwrap();
    BitbucketRepository::new(repo_ref, &opts)
        .unwrap()
        .with_poll_config(PollConfig {
            interval: Duration::from_millis(5),
            timeout: Duration::from_millis(200),
        })
}

fn repo_with_token(server: &MockServer, token: &str) -> Repository {
    Repository::new(Arc::new(provider(server, token)))
}

fn repo(server: &MockServer) -> Repository {
    repo_with_token(server, TOKEN)
}

fn owner(server: &MockServer) -> Owner {
    let opts = opts(server, TOKEN);
    let owner_ref = parse_owner_url("https://bitbucket.org/acme", &opts).unwrap();
    Owner::new(Arc::new(BitbucketOwner::new(owner_ref, &opts).unwrap()))
}

async fn mount(server: &MockServer, verb: &str, at: &str, status: u16, body: Value) {
    Mock::given(method(verb))
        .and(path(at))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

async fn get(server: &MockServer, at: &str, body: Value) {
    mount(server, "GET", at, 200, body).await;
}

async fn requests(server: &MockServer, verb: &str, at: &str) -> Vec<Request> {
    let all = server.received_requests().await.unwrap();
    all.into_iter()
        .filter(|r| r.method.as_str() == verb && r.url.path() == at)
        .collect()
}

fn user(nickname: &str, display: &str) -> Value {
    json!({
        "display_name": display,
        "links": {
            "avatar": { "href": format!("https://avatar.example/{nickname}.png") },
            "html": { "href": "https://bitbucket.org/%7B83d80ebf%7D/" }
        },
        "type": "user",
        "uuid": "{83d80ebf-642c-4e9b-a981-44fe4cec4f00}",
        "account_id": "557058:26b2b144",
        "nickname": nickname
    })
}

fn repo_json() -> Value {
    json!({
        "type": "repository",
        "full_name": "acme/demo",
        "slug": "demo",
        "name": "Demo Project",
        "links": {
            "html": { "href": "https://bitbucket.org/acme/demo" },
            "clone": [
                { "name": "https", "href": "https://bitbucket.org/acme/demo.git" },
                { "name": "ssh", "href": "git@ssh.bitbucket.org:acme/demo.git" }
            ]
        },
        "description": "a complete YAML 1.1 processor for JVM",
        "owner": { "display_name": "Acme Inc", "type": "team", "username": "acme", "uuid": "{05a2}" },
        "is_private": false,
        "created_on": "2021-10-22T10:12:15.725908+00:00",
        "updated_on": "2026-12-12T18:56:49.479163+00:00",
        "language": "java",
        "mainbranch": { "name": "main", "type": "branch" },
        "parent": null,
        "has_issues": true
    })
}

fn repo_ref_json(full_name: &str, uuid: &str) -> Value {
    json!({ "type": "repository", "full_name": full_name, "uuid": uuid })
}

fn pr_json(id: u64, state: &str) -> Value {
    json!({
        "type": "pullrequest",
        "id": id,
        "title": "Issue 1110",
        "description": "Parse JSON",
        "state": state,
        "draft": false,
        "queued": false,
        "comment_count": 4,
        "closed_by": null,
        "author": user("asomov", "Andrey Somov"),
        "created_on": "2026-02-22T12:28:33.197807+00:00",
        "updated_on": "2026-02-26T08:28:25.275452+00:00",
        "closed_on": null,
        "source": {
            "branch": { "name": "issue-1110", "links": {} },
            "commit": { "hash": "bbbbbbbbbbbb", "type": "commit" },
            "repository": repo_ref_json("acme/demo", "{f4f2}")
        },
        "destination": {
            "branch": { "name": "main" },
            "commit": { "hash": "aaaaaaaaaaaa", "type": "commit" },
            "repository": repo_ref_json("acme/demo", "{f4f2}")
        },
        "links": { "html": { "href": format!("https://bitbucket.org/acme/demo/pull-requests/{id}") } }
    })
}

fn commit_json(hash: &str, date: &str, message: &str) -> Value {
    json!({
        "type": "commit",
        "hash": hash,
        "date": date,
        "author": {
            "type": "author",
            "raw": "Andrey Somov <public.somov@example.com>",
            "user": user("asomov", "Andrey Somov")
        },
        "message": message,
        "parents": [{ "hash": SHA_A, "type": "commit" }],
        "links": { "html": { "href": format!("https://bitbucket.org/acme/demo/commits/{hash}") } }
    })
}

fn pipeline_json(number: u64, state: Value, selector: Value, created: &str) -> Value {
    json!({
        "type": "pipeline",
        "uuid": format!("{{{PIPE}}}"),
        "build_number": number,
        "state": state,
        "created_on": created,
        "completed_on": "2026-12-12T18:57:12.841514962Z",
        "target": {
            "type": "pipeline_ref_target",
            "ref_type": "branch",
            "ref_name": "main",
            "selector": selector,
            "commit": { "type": "commit", "hash": SHA_A }
        }
    })
}

fn completed(result: &str) -> Value {
    json!({ "name": "COMPLETED", "type": "pipeline_state_completed", "result": { "name": result } })
}

fn page(values: Value) -> Value {
    json!({ "values": values, "pagelen": 100, "page": 1 })
}

#[tokio::test]
async fn repository_info_and_owner() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(R))
        .and(header("authorization", format!("Bearer {TOKEN}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{R}/forks")))
        .and(query_param("fields", "size"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "size": 12 })))
        .mount(&server)
        .await;
    get(
        &server,
        "/workspaces/acme",
        json!({
            "type": "workspace", "slug": "acme", "name": "Acme Inc",
            "created_on": "2021-10-22T10:03:58.014886+00:00",
            "links": {
                "avatar": { "href": "https://bitbucket.org/workspaces/acme/avatar/" },
                "html": { "href": "https://bitbucket.org/acme/" }
            }
        }),
    )
    .await;

    let repo = repo(&server);
    assert_eq!(repo.forge(), ForgeKind::Bitbucket);
    let caps = repo.capabilities();
    assert!(caps.workflows && caps.review_comments && caps.commit_search && caps.code_search);
    assert!(!caps.releases && !caps.languages);

    let info = repo.get_info().await.unwrap();
    assert_eq!((info.owner.as_str(), info.name.as_str()), ("acme", "demo"));
    assert_eq!(info.default_branch, "main");
    assert_eq!(info.forks, 12);
    assert_eq!(info.language.as_deref(), Some("java"));
    assert!(!info.fork && !info.private);
    assert_eq!(
        info.clone_url.as_deref(),
        Some("https://bitbucket.org/acme/demo.git")
    );
    assert_eq!(info.edit_base_uri, "src/main/");

    let owner = repo.get_owner_user().await.unwrap();
    assert_eq!(owner.username, "acme");
    assert_eq!(owner.name.as_deref(), Some("Acme Inc"));
    assert_eq!(owner.url.as_deref(), Some("https://bitbucket.org/acme/"));
}

#[tokio::test]
async fn empty_repository_and_private_workspace_decode() {
    let server = MockServer::start().await;
    let mut raw = repo_json();
    raw["mainbranch"] = Value::Null;
    raw["language"] = json!("");
    raw["description"] = json!("");
    raw["parent"] = repo_ref_json("upstream/demo", "{0000}");
    get(&server, R, raw).await;
    // The fork count is optional, and the workspace itself is private.
    mount(&server, "GET", "/workspaces/acme", 403, json!({})).await;

    let repo = repo(&server);
    let info = repo.get_info().await.unwrap();
    assert_eq!(info.default_branch, "");
    assert_eq!(info.language, None);
    assert_eq!(info.description, None);
    assert!(info.fork);
    assert_eq!(info.forks, 0);
    assert_eq!(repo.get_owner_user().await.unwrap().username, "acme");
}

#[tokio::test]
async fn email_and_api_token_use_basic_auth() {
    let server = MockServer::start().await;
    // base64("me@example.com:ATATT-secret")
    Mock::given(method("GET"))
        .and(path(format!("{R}/refs/tags/1.0")))
        .and(header(
            "authorization",
            "Basic bWVAZXhhbXBsZS5jb206QVRBVFQtc2VjcmV0",
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "name": "1.0", "target": null })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let repo = repo_with_token(&server, "me@example.com:ATATT-secret");
    let tag = repo.get_tag("1.0").await.unwrap();
    assert_eq!((tag.name.as_str(), tag.sha.as_str()), ("1.0", ""));
}

#[tokio::test]
async fn pagination_follows_body_next_and_stays_same_origin() {
    let server = MockServer::start().await;
    let tags = format!("{R}/refs/tags");
    Mock::given(method("GET"))
        .and(path(&tags))
        .and(query_param_is_missing("page"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "values": [{
                "name": "1.6rc2", "type": "tag", "message": null, "date": null, "tagger": null,
                "target": commit_json(SHA_A, "2010-02-24T21:08:56+00:00", "deploy")
            }],
            "next": format!("{}{tags}?pagelen=100&page=ByUK", server.uri())
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&tags))
        .and(query_param("page", "ByUK"))
        .and(header("authorization", format!("Bearer {TOKEN}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "values": [{
                "name": "3.8", "type": "tag", "message": "Added tag 3.8",
                "date": "2016-05-01T18:52:25+00:00",
                "tagger": { "type": "author", "raw": "Jane Doe <jane.doe@example.com>" },
                "target": { "hash": SHA_B, "type": "commit" },
                "links": { "html": { "href": "https://bitbucket.org/acme/demo/commits/tag/3.8" } }
            }]
        })))
        .mount(&server)
        .await;

    let list = repo(&server).list_tags().await.unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].sha, SHA_A);
    assert_eq!(list[0].author, None);
    assert_eq!(list[1].message.as_deref(), Some("Added tag 3.8"));
    let tagger = list[1].author.as_ref().unwrap();
    assert_eq!(tagger.username, "Jane Doe");
    assert_eq!(tagger.email.as_deref(), Some("jane.doe@example.com"));

    for next in [
        "https://evil.example/2.0/repositories".to_string(),
        format!("{}{R}/refs/tags?page=loop", server.uri()),
    ] {
        let bad = MockServer::start().await;
        let next = next.replace(&server.uri(), &bad.uri());
        get(&bad, &tags, json!({ "values": [], "next": next })).await;
        let err = repo(&bad).list_tags().await.unwrap_err();
        assert!(matches!(err, Error::Validation(_)), "{err:?}");
    }
}

#[tokio::test]
async fn branches_mark_the_default_and_resolve_the_base() {
    let server = MockServer::start().await;
    get(&server, R, repo_json()).await;
    let branch = |name: &str| {
        json!({
            "type": "branch", "name": name,
            "target": commit_json(SHA_B, "2026-11-01T09:15:56+00:00", "Apply review comment\n"),
            "merge_strategies": ["merge_commit", "squash"], "default_merge_strategy": "fast_forward"
        })
    };
    get(
        &server,
        &format!("{R}/refs/branches"),
        page(json!([branch("main"), branch("feature/x")])),
    )
    .await;
    get(
        &server,
        &format!("{R}/refs/branches/feature%2Fx"),
        branch("feature/x"),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(format!("{R}/refs/branches")))
        .and(body_json(
            json!({ "name": "topic", "target": { "hash": SHA_B } }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(branch("topic")))
        .expect(1)
        .mount(&server)
        .await;

    let repo = repo(&server);
    let all = repo.list_branches().await.unwrap();
    assert_eq!(all.len(), 2);
    assert!(all[0].default && !all[1].default);
    assert_eq!(all[0].sha, SHA_B);
    let author = all[0].last_commit_author.as_ref().unwrap();
    assert_eq!(author.username, "asomov");
    assert_eq!(author.name.as_deref(), Some("Andrey Somov"));
    assert!(!repo.get_branch("feature/x").await.unwrap().default);

    let created = repo.create_branch("topic", "feature/x").await.unwrap();
    assert_eq!((created.name.as_str(), created.default), ("topic", false));
}

#[tokio::test]
async fn commit_status_reads_all_pages_and_never_guesses_success() {
    let check = |state: &str, key: &str| {
        json!({
            "key": key, "type": "build", "state": state, "name": format!("Pipeline - {key}"),
            "refname": "main", "url": "https://bitbucket.org/acme/demo/pipelines/results/402",
            "description": "", "created_on": "2026-12-12T18:55:27.292938+00:00",
            "updated_on": "2026-12-12T18:57:13.218212+00:00"
        })
    };
    for (second, expected) in [
        ("SUCCESSFUL", CommitStatusState::Success),
        ("FAILED", CommitStatusState::Failure),
        ("STOPPED", CommitStatusState::Error),
        ("INPROGRESS", CommitStatusState::Pending),
        ("SOMETHING_NEW", CommitStatusState::Unknown),
    ] {
        let server = MockServer::start().await;
        get(
            &server,
            &format!("{R}/commit/main"),
            json!({ "type": "commit", "hash": SHA_A }),
        )
        .await;
        let at = format!("{R}/commit/{SHA_A}/statuses");
        Mock::given(method("GET"))
            .and(path(&at))
            .and(query_param_is_missing("page"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "values": [check("SUCCESSFUL", "default")],
                "next": format!("{}{at}?page=2", server.uri())
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(&at))
            .and(query_param("page", "2"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(page(json!([check(second, "lint")]))),
            )
            .mount(&server)
            .await;
        let status = repo(&server).get_commit_status("main").await.unwrap();
        assert_eq!(status.sha, SHA_A);
        assert_eq!(status.checks.len(), 2);
        assert_eq!(status.checks[1].context, "Pipeline - lint");
        assert_eq!(status.checks[1].description, None);
        assert_eq!(status.state, expected, "{second}");
    }

    let none = MockServer::start().await;
    get(
        &none,
        &format!("{R}/commit/{SHA_A}/statuses"),
        page(json!([])),
    )
    .await;
    let status = repo(&none).get_commit_status(SHA_A).await.unwrap();
    assert_eq!(status.state, CommitStatusState::Unknown);
}

#[tokio::test]
async fn refs_with_a_slash_are_resolved_before_use_in_paths() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{R}/refs/branches/feature%2Fx"),
        json!({ "name": "feature/x", "target": { "hash": SHA_B } }),
    )
    .await;
    let meta = json!({
        "path": "docs/read me.json", "type": "commit_file", "attributes": [], "size": 14,
        "commit": { "hash": SHA_B, "type": "commit" }, "mimetype": "application/json"
    });
    Mock::given(method("GET"))
        .and(path(format!("{R}/src/{SHA_B}/docs/read%20me.json")))
        .and(query_param("format", "meta"))
        .respond_with(ResponseTemplate::new(200).set_body_json(meta))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{R}/src/{SHA_B}/docs/read%20me.json")))
        .and(query_param_is_missing("format"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(r#"{"values": []}"#, "application/json"),
        )
        .mount(&server)
        .await;
    // Tags are tried when no branch has the name.
    get(
        &server,
        &format!("{R}/refs/tags/release%2F1"),
        json!({ "name": "release/1", "target": { "hash": SHA_A } }),
    )
    .await;
    get(
        &server,
        &format!("{R}/commit/{SHA_A}/statuses"),
        page(json!([])),
    )
    .await;

    let repo = repo(&server);
    let file = repo
        .get_file("docs/read me.json", Some("feature/x"))
        .await
        .unwrap();
    assert_eq!(file.path, "docs/read me.json");
    assert_eq!(file.text().unwrap(), r#"{"values": []}"#);
    assert_eq!((file.size, file.sha), (14, None));
    let status = repo.get_commit_status("release/1").await.unwrap();
    assert_eq!(status.sha, SHA_A);
}

#[tokio::test]
async fn refs_to_other_objects_are_not_commits() {
    let server = MockServer::start().await;
    for tag in ["1.0", "blobs%2Fkey"] {
        get(
            &server,
            &format!("{R}/refs/tags/{tag}"),
            json!({ "name": tag, "type": "tag", "target": null }),
        )
        .await;
    }
    let repo = repo(&server);
    let results = [
        repo.get_commit_status("refs/tags/1.0").await.map(|_| ()),
        repo.get_file("README.md", Some("blobs/key"))
            .await
            .map(|_| ()),
        repo.create_branch("topic", "refs/tags/1.0")
            .await
            .map(|_| ()),
    ];
    for result in results {
        let err = result.unwrap_err();
        assert!(
            err.to_string().contains("does not point to a commit"),
            "{err}"
        );
    }
}

#[tokio::test]
async fn directories_are_not_files() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{R}/src/HEAD/src"),
        json!({ "path": "src", "type": "commit_directory", "commit": { "hash": SHA_A } }),
    )
    .await;
    let err = repo(&server).get_file("src", None).await.unwrap_err();
    assert!(matches!(err, Error::Validation(_)), "{err:?}");
    let err = repo(&server).get_file("/", None).await.unwrap_err();
    assert!(matches!(err, Error::Validation(_)), "{err:?}");

    // Listing a file answers with its content, here a JSON document.
    get(
        &server,
        &format!("{R}/src/HEAD/package.json/"),
        json!({ "name": "demo" }),
    )
    .await;
    let err = repo(&server)
        .list_tree("package.json", None, false)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Decode { .. }), "{err:?}");
}

fn entry(path: &str, kind: &str, attributes: Value) -> Value {
    json!({
        "path": path, "type": kind, "attributes": attributes, "size": 7,
        "commit": { "hash": SHA_A, "type": "commit" },
        "links": { "self": { "href": format!("https://api.bitbucket.org/2.0{R}/src/{SHA_A}/{path}") } }
    })
}

#[tokio::test]
async fn tree_listing_maps_kinds_and_recurses_past_the_depth_limit() {
    let server = MockServer::start().await;
    let deep = "a/b/c/d/e/f/g/h/i/j";
    Mock::given(method("GET"))
        .and(path(format!("{R}/src/HEAD/")))
        .and(query_param("max_depth", "10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([
            entry("a", "commit_directory", Value::Null),
            entry(deep, "commit_directory", Value::Null),
            entry("link", "commit_file", json!(["link"])),
            entry("run.sh", "commit_file", json!(["executable"])),
            entry("vendor", "commit_file", json!(["subrepository"])),
        ]))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{R}/src/{SHA_A}/{deep}/")))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([entry(
            &format!("{deep}/k.txt"),
            "commit_file",
            json!([])
        )]))))
        .expect(1)
        .mount(&server)
        .await;

    let all = repo(&server).list_tree("", None, true).await.unwrap();
    let kinds: Vec<_> = all.iter().map(|e| (e.path.as_str(), e.kind)).collect();
    assert_eq!(
        kinds,
        [
            ("a", FileKind::Dir),
            (deep, FileKind::Dir),
            ("a/b/c/d/e/f/g/h/i/j/k.txt", FileKind::File),
            ("link", FileKind::Symlink),
            ("run.sh", FileKind::File),
            ("vendor", FileKind::Submodule),
        ]
    );
    assert_eq!(all[2].name, "k.txt");
    assert!(all[0].download_url.is_none() && all[2].download_url.is_some());
}

#[tokio::test]
async fn tree_listing_reduces_the_depth_after_a_server_timeout() {
    let server = MockServer::start().await;
    let at = format!("{R}/src/main/lib/");
    for depth in ["10", "5", "2"] {
        Mock::given(method("GET"))
            .and(path(&at))
            .and(query_param("max_depth", depth))
            .respond_with(ResponseTemplate::new(555).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path(&at))
        .and(query_param("max_depth", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([
            entry("lib/sub", "commit_directory", Value::Null),
            entry("lib/x.rs", "commit_file", json!([])),
        ]))))
        .mount(&server)
        .await;
    get(
        &server,
        &format!("{R}/src/{SHA_A}/lib/sub/"),
        page(json!([entry("lib/sub/y.rs", "commit_file", json!([]))])),
    )
    .await;
    let repo = repo(&server);
    let all = repo.list_tree("/lib/", Some("main"), true).await.unwrap();
    let paths: Vec<_> = all.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["lib/sub", "lib/sub/y.rs", "lib/x.rs"]);
    assert_eq!(
        repo.list_tree("lib", Some("main"), false)
            .await
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn tree_paths_are_normalized_before_counting_depths() {
    let server = MockServer::start().await;
    let at = format!("{R}/src/HEAD/src/lib/");
    for depth in ["10", "5", "2"] {
        Mock::given(method("GET"))
            .and(path(&at))
            .and(query_param("max_depth", depth))
            .respond_with(ResponseTemplate::new(555).set_body_json(json!({})))
            .mount(&server)
            .await;
    }
    get(
        &server,
        &at,
        page(json!([entry(
            "src/lib/sub",
            "commit_directory",
            Value::Null
        )])),
    )
    .await;
    get(
        &server,
        &format!("{R}/src/{SHA_A}/src/lib/sub/"),
        page(json!([entry("src/lib/sub/x.rs", "commit_file", json!([]))])),
    )
    .await;
    for dir in ["src/lib", "src//lib", "//src///lib/", "./src/./lib"] {
        let all = repo(&server).list_tree(dir, None, true).await.unwrap();
        let paths: Vec<_> = all.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["src/lib/sub", "src/lib/sub/x.rs"], "{dir}");
    }
}

#[tokio::test]
async fn commits_stay_on_one_branch_and_stop_after_since() {
    let server = MockServer::start().await;
    let at = format!("{R}/commits");
    let next = |n: u32| format!("{}{at}?ctx=abc&page={n}", server.uri());
    Mock::given(method("GET"))
        .and(path(&at))
        .and(query_param("include", "HEAD"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "values": [
                commit_json(SHA_A, "2026-11-03T00:00:00+00:00", "Fix parser"),
                commit_json(SHA_B, "2026-01-01T00:00:00+00:00", "Old but merged late"),
                commit_json("cccccccccccccccccccccccccccccccccccccccc", "2026-11-02T00:00:00+00:00", "Docs"),
            ],
            "next": next(2)
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&at))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "values": [commit_json("dddddddddddddddddddddddddddddddddddddddd", "2025-01-01T00:00:00+00:00", "fix: ancient")],
            "next": next(3)
        })))
        .mount(&server)
        .await;
    // Page 3 is not mounted: reading it would fail.

    let repo = repo(&server);
    let recent = repo
        .list_commits(&ListCommitsOpts {
            since: Some("2026-06-01T00:00:00Z".parse().unwrap()),
            author: Some("somov".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let messages: Vec<_> = recent.iter().map(|c| c.message.as_str()).collect();
    assert_eq!(messages, ["Fix parser", "Docs"]);
    let author = recent[0].author.as_ref().unwrap();
    assert_eq!(author.email.as_deref(), Some("public.somov@example.com"));
    assert_eq!(recent[0].parents, [SHA_A]);

    let hits = repo
        .search_commits(
            "FIX",
            &SearchCommitsOpts {
                limit: Some(2),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(hits.len(), 2);

    Mock::given(method("GET"))
        .and(path(&at))
        .and(query_param("include", "feature/x"))
        .and(query_param("path", "src/lib.rs"))
        .and(query_param("pagelen", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "values": [commit_json(SHA_A, "2026-11-03T00:00:00+00:00", "one")],
            "next": next(9)
        })))
        .mount(&server)
        .await;
    let one = repo
        .list_commits(&ListCommitsOpts {
            branch: Some("refs/heads/feature/x".into()),
            path: Some("/src/lib.rs".into()),
            limit: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(one.len(), 1);
}

#[tokio::test]
async fn commit_detail_has_stats() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{R}/commit/bbbbbbb"),
        commit_json(SHA_B, "2026-11-01T09:15:56+00:00", "Remove\n"),
    )
    .await;
    get(
        &server,
        &format!("{R}/diffstat/{SHA_B}"),
        page(json!([
            { "status": "modified", "lines_added": 3, "lines_removed": 1,
              "old": { "path": "a.rs" }, "new": { "path": "a.rs" } },
            { "status": "removed", "lines_added": 0, "lines_removed": 5,
              "old": { "path": "gone.rs" }, "new": null },
        ])),
    )
    .await;
    let commit = repo(&server).get_commit("bbbbbbb").await.unwrap();
    assert_eq!(commit.sha, SHA_B);
    let stats = commit.stats.unwrap();
    assert_eq!((stats.additions, stats.deletions, stats.total), (3, 6, 9));
    assert_eq!(commit.files_changed, ["a.rs", "gone.rs"]);
}

const DIFF: &str = "diff --git a/src/old.rs b/src/new.rs\n\
similarity index 90%\nrename from src/old.rs\nrename to src/new.rs\n\
index 12038cb..c2bb843 100644\n--- a/src/old.rs\n+++ b/src/new.rs\n\
@@ -1,2 +1,2 @@ fn main\n context\n--- looks like a header\n+++ also looks like one\n\
diff --git a/logo.png b/logo.png\nindex 1..2 100644\nBinary files a/logo.png and b/logo.png differ\n\
diff --git \"a/\\303\\244.txt\" \"b/\\303\\244.txt\"\nnew file mode 100644\n--- /dev/null\n\
+++ \"b/\\303\\244.txt\"\n@@ -0,0 +1 @@\n+hi\n\\ No newline at end of file\n\
diff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n--- a/gone.txt\n+++ /dev/null\n\
@@ -1 +0,0 @@\n-bye\n";

#[test]
fn splits_a_raw_diff_into_patches() {
    let patches = split_patches(DIFF);
    assert_eq!(patches.len(), 3);
    assert_eq!(
        patches["src/new.rs"],
        "@@ -1,2 +1,2 @@ fn main\n context\n--- looks like a header\n+++ also looks like one\n"
    );
    assert!(patches["\\303\\244.txt"].ends_with("\\ No newline at end of file\n"));
    assert_eq!(patches["gone.txt"], "@@ -1 +0,0 @@\n-bye\n");
    assert!(split_patches("").is_empty());
}

fn diffstat_json() -> Value {
    page(json!([
        { "status": "renamed", "lines_added": 1, "lines_removed": 1,
          "old": { "path": "src/old.rs", "escaped_path": "src/old.rs" },
          "new": { "path": "src/new.rs", "escaped_path": "src/new.rs" } },
        { "status": "modified", "lines_added": 0, "lines_removed": 0,
          "old": { "path": "logo.png" }, "new": { "path": "logo.png" } },
        { "status": "added", "lines_added": 1, "lines_removed": 0, "old": null,
          "new": { "path": "ä.txt", "escaped_path": "\"\\303\\244.txt\"" } },
        { "status": "removed", "lines_added": 0, "lines_removed": 1,
          "old": { "path": "gone.txt", "escaped_path": "gone.txt" }, "new": null },
    ]))
}

#[tokio::test]
async fn pull_request_files_combine_diffstat_and_diff() {
    let server = MockServer::start().await;
    // Both endpoints redirect to the repository diff of the two commits.
    for kind in ["diff", "diffstat"] {
        let target = format!("{R}/{kind}/fork/demo:bbbbbbbbbbbb%0Daaaaaaaaaaaa?topic=true");
        Mock::given(method("GET"))
            .and(path(format!("{R}/pullrequests/5/{kind}")))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}{target}", server.uri())),
            )
            .mount(&server)
            .await;
    }
    let spec = "fork/demo:bbbbbbbbbbbb%0Daaaaaaaaaaaa";
    Mock::given(method("GET"))
        .and(path(format!("{R}/diffstat/{spec}")))
        .and(header("authorization", format!("Bearer {TOKEN}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(diffstat_json()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{R}/diff/{spec}")))
        .and(header("authorization", format!("Bearer {TOKEN}")))
        .respond_with(ResponseTemplate::new(200).set_body_string(DIFF))
        .mount(&server)
        .await;

    let repo = repo(&server);
    assert_eq!(repo.get_pr_diff(5).await.unwrap(), DIFF);
    let files = repo.list_pr_files(5).await.unwrap();
    let seen: Vec<_> = files
        .iter()
        .map(|f| (f.path.as_str(), f.status.as_str(), f.patch.is_some()))
        .collect();
    assert_eq!(
        seen,
        [
            ("src/new.rs", "renamed", true),
            ("logo.png", "modified", false),
            ("ä.txt", "added", true),
            ("gone.txt", "removed", true),
        ]
    );
}

#[tokio::test]
async fn files_keep_their_stats_when_the_diff_times_out() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{R}/pullrequests/5/diffstat"),
        diffstat_json(),
    )
    .await;
    mount(
        &server,
        "GET",
        &format!("{R}/pullrequests/5/diff"),
        555,
        json!({}),
    )
    .await;
    let files = repo(&server).list_pr_files(5).await.unwrap();
    assert_eq!(files.len(), 4);
    assert!(files.iter().all(|f| f.patch.is_none()));

    // Any other failure is an error.
    let denied = MockServer::start().await;
    get(
        &denied,
        &format!("{R}/pullrequests/5/diffstat"),
        diffstat_json(),
    )
    .await;
    assert!(repo(&denied).list_pr_files(5).await.is_err());
}

#[tokio::test]
async fn compare_puts_the_changed_side_first() {
    let server = MockServer::start().await;
    for (name, sha) in [("main", SHA_A), ("topic", SHA_B)] {
        get(
            &server,
            &format!("{R}/commit/{name}"),
            json!({ "hash": sha }),
        )
        .await;
    }
    let spec = format!("{SHA_B}..{SHA_A}");
    for (kind, body) in [
        ("diffstat", diffstat_json().to_string()),
        ("diff", DIFF.to_string()),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("{R}/{kind}/{spec}")))
            .and(query_param("topic", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path(format!("{R}/commits")))
        .and(query_param("include", SHA_B))
        .and(query_param("exclude", SHA_A))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([
            commit_json(SHA_B, "2026-11-02T00:00:00+00:00", "second"),
            commit_json(
                "cccccccccccccccccccccccccccccccccccccccc",
                "2026-11-01T00:00:00+00:00",
                "first"
            ),
        ]))))
        .mount(&server)
        .await;
    let cmp = repo(&server)
        .compare_branches("main", "topic")
        .await
        .unwrap();
    assert_eq!((cmp.ahead_by, cmp.behind_by), (Some(2), None));
    assert_eq!(cmp.commits[0].message, "first");
    assert_eq!((cmp.total_additions, cmp.total_deletions), (2, 2));
    assert!(cmp.files[0].patch.is_some());
}

#[tokio::test]
async fn pull_request_detail_expands_the_head_and_checks_conflicts() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{R}/pullrequests/88")))
        .and(query_param("fields", "+closed_on,+source.commit.*"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(88, "OPEN")))
        .mount(&server)
        .await;
    get(
        &server,
        &format!("{R}/commit/bbbbbbbbbbbb"),
        json!({ "type": "commit", "hash": SHA_B }),
    )
    .await;
    get(
        &server,
        &format!("{R}/pullrequests/88/conflicts"),
        page(json!([{ "type": "conflict" }])),
    )
    .await;
    let pr = repo(&server).get_pull_request(88).await.unwrap();
    assert_eq!(pr.state, PullRequestState::Open);
    assert_eq!(pr.head_sha.as_deref(), Some(SHA_B));
    assert_eq!(pr.mergeable, Some(false));
    assert_eq!(pr.from_fork, Some(false));
    assert_eq!(pr.head_repo.as_deref(), Some("acme/demo"));
    assert_eq!(
        (pr.source_branch.as_str(), pr.target_branch.as_str()),
        ("issue-1110", "main")
    );
    assert_eq!(pr.review_comments_count, Some(4));
    assert_eq!(pr.merged_at, None);
}

#[tokio::test]
async fn pull_requests_with_missing_parts_decode() {
    let server = MockServer::start().await;
    // Shape of snakeyaml pull request 15: the fork was deleted.
    let mut gone = pr_json(15, "DECLINED");
    gone["source"] =
        json!({ "branch": { "name": "remove_velocity" }, "commit": null, "repository": null });
    gone["author"] = Value::Null;
    gone["description"] = Value::Null;
    gone["closed_on"] = json!("2022-07-20T12:40:15.699318+00:00");
    gone["closed_by"] = user("asomov", "Andrey Somov");
    let mut fork = pr_json(16, "OPEN");
    fork["source"]["repository"] = repo_ref_json("someone/demo", "{9999}");
    fork["draft"] = json!(true);
    fork["source"]["commit"]["hash"] = json!(SHA_B);
    fork["author"] = json!({ "display_name": "dc-core-bot", "type": "app_user" });
    let mut merged = pr_json(17, "MERGED");
    merged["closed_on"] = json!("2026-02-26T08:28:25.244488+00:00");
    merged["closed_by"] = user("maslovalex", "Alexander Maslov");
    let superseded = pr_json(18, "SUPERSEDED");
    Mock::given(method("GET"))
        .and(path(format!("{R}/pullrequests")))
        .and(query_param(
            "q",
            r#"(state = "OPEN" OR state = "MERGED" OR state = "DECLINED" OR state = "SUPERSEDED")"#,
        ))
        .and(query_param("pagelen", "50"))
        .and(query_param("sort", "-created_on"))
        .and(query_param(
            "fields",
            "+values.closed_on,+values.source.commit.*",
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(page(json!([gone, fork, merged, superseded]))),
        )
        .mount(&server)
        .await;
    let prs = repo(&server)
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::All,
            ..Default::default()
        })
        .await
        .unwrap();

    assert_eq!(prs[0].state, PullRequestState::Closed);
    assert_eq!(prs[0].from_fork, Some(true));
    assert_eq!((&prs[0].head_repo, &prs[0].head_sha), (&None, &None));
    assert_eq!((prs[0].author.as_ref(), prs[0].body.as_str()), (None, ""));
    assert!(prs[0].closed_at.is_some() && prs[0].merged_at.is_none());
    assert!(prs[0].merged_by.is_none());

    assert!(prs[1].draft);
    assert_eq!(prs[1].from_fork, Some(true));
    assert_eq!(prs[1].head_repo.as_deref(), Some("someone/demo"));
    assert_eq!(prs[1].author.as_ref().unwrap().username, "dc-core-bot");
    assert_eq!(prs[1].head_sha.as_deref(), Some(SHA_B));

    assert_eq!(prs[2].state, PullRequestState::Merged);
    assert!(prs[2].merged_at.is_some());
    // An abbreviated hash equals no commit, so it is not passed on.
    assert_eq!(prs[2].head_sha, None);
    assert_eq!(prs[2].merged_by.as_ref().unwrap().username, "maslovalex");
    assert_eq!(prs[3].state, PullRequestState::Closed);
}

#[tokio::test]
async fn pull_request_list_filters_by_state_and_branch() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{R}/pullrequests")))
        .and(query_param(
            "q",
            r#"state = "OPEN" AND source.branch.name = "a\"b""#,
        ))
        .and(query_param("pagelen", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([pr_json(1, "OPEN")]))))
        .expect(1)
        .mount(&server)
        .await;
    let prs = repo(&server)
        .list_pull_requests(&ListPullRequestsOpts {
            head_branch: Some("a\"b".into()),
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(prs.len(), 1);
}

#[tokio::test]
async fn creates_pull_requests_also_from_forks() {
    let server = MockServer::start().await;
    let source = |repo: &str| json!({ "source": { "branch": { "name": "topic" }, "repository": { "full_name": repo } } });
    for (body, id) in [
        (source("someone/demo"), 2),
        (source("someone/renamed"), 3),
        (
            json!({
                "title": "T", "description": "B", "draft": true,
                "source": { "branch": { "name": "topic" } },
                "destination": { "branch": { "name": "main" } }
            }),
            1,
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(format!("{R}/pullrequests")))
            .and(body_partial_json(body))
            .respond_with(ResponseTemplate::new(201).set_body_json(pr_json(id, "OPEN")))
            .expect(1)
            .mount(&server)
            .await;
    }
    let repo = repo(&server);
    for (head, id) in [
        ("someone:topic", 2),
        ("someone/renamed:topic", 3),
        ("topic", 1),
    ] {
        let pr = repo
            .create_pull_request(&CreatePullRequest {
                title: "T".into(),
                body: "B".into(),
                head_branch: head.into(),
                base_branch: "main".into(),
                draft: true,
            })
            .await
            .unwrap();
        assert_eq!(pr.number, id);
    }
}

#[tokio::test]
async fn updates_declines_and_refuses_to_reopen() {
    let server = MockServer::start().await;
    let at = format!("{R}/pullrequests/5");
    Mock::given(method("PUT"))
        .and(path(&at))
        .and(body_json(json!({
            "title": "New", "destination": { "branch": { "name": "dev" } }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(5, "OPEN")))
        .expect(1)
        .mount(&server)
        .await;
    mount(
        &server,
        "POST",
        &format!("{at}/decline"),
        200,
        pr_json(5, "DECLINED"),
    )
    .await;
    let repo = repo(&server);
    let pr = repo
        .update_pull_request(
            5,
            &UpdatePullRequest {
                title: Some("New".into()),
                base_branch: Some("dev".into()),
                state: Some(IssueState::Closed),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(pr.state, PullRequestState::Closed);

    // Reopening: an error for a declined pull request, and nothing else is changed.
    get(&server, &at, pr_json(5, "DECLINED")).await;
    let err = repo
        .update_pull_request(
            5,
            &UpdatePullRequest {
                title: Some("Again".into()),
                state: Some(IssueState::Open),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, Error::NotSupported { .. }), "{err:?}");
    assert_eq!(requests(&server, "PUT", &at).await.len(), 1);
}

#[tokio::test]
async fn an_update_without_a_title_sends_the_current_one() {
    let server = MockServer::start().await;
    let at = format!("{R}/pullrequests/5");
    get(&server, &at, pr_json(5, "OPEN")).await;
    for body in [
        json!({ "title": "Issue 1110", "description": "Updated" }),
        json!({ "title": "Issue 1110", "destination": { "branch": { "name": "dev" } } }),
    ] {
        Mock::given(method("PUT"))
            .and(path(&at))
            .and(body_json(body))
            .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(5, "OPEN")))
            .expect(1)
            .mount(&server)
            .await;
    }
    let repo = repo(&server);
    for req in [
        UpdatePullRequest {
            body: Some("Updated".into()),
            state: Some(IssueState::Open),
            ..Default::default()
        },
        UpdatePullRequest {
            base_branch: Some("dev".into()),
            ..Default::default()
        },
    ] {
        repo.update_pull_request(5, &req).await.unwrap();
    }
}

fn comment_json(id: u64, parent: Option<u64>, body: &str, at: &str) -> Value {
    let mut c = json!({
        "type": "pullrequest_comment", "id": id,
        "created_on": at, "updated_on": at,
        "content": { "type": "rendered", "raw": body, "markup": "markdown", "html": "" },
        "user": user("asomov", "Andrey Somov"),
        "deleted": false, "pending": false,
        "links": { "html": { "href": format!("https://bitbucket.org/acme/demo/pull-requests/5/_/diff#comment-{id}") } }
    });
    if let Some(parent) = parent {
        c["parent"] = json!({ "id": parent });
    }
    c
}

fn inline(mut comment: Value, inline: Value) -> Value {
    comment["inline"] = inline;
    comment
}

#[tokio::test]
async fn comments_and_review_threads() {
    let server = MockServer::start().await;
    let at = format!("{R}/pullrequests/5/comments");
    let anchor = json!({ "path": "src/lib.rs", "from": null, "to": 12, "outdated": true });
    let mut resolved = inline(
        comment_json(20, None, "", "2026-01-02T00:00:00+00:00"),
        json!({ "path": "gone.rs", "from": 3, "to": null }),
    );
    resolved["deleted"] = json!(true);
    resolved["user"] = Value::Null;
    resolved["resolution"] =
        json!({ "type": "comment_resolution", "created_on": "2026-01-03T00:00:00+00:00" });
    let mut draft = comment_json(40, None, "draft", "2026-01-05T00:00:00+00:00");
    draft["pending"] = json!(true);
    let mut ghost = comment_json(1, None, "general", "2026-01-01T00:00:00+00:00");
    ghost["user"] = Value::Null;
    // Replies can come before their parents and on another page.
    Mock::given(method("GET"))
        .and(path(&at))
        .and(query_param_is_missing("page"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "values": [
                inline(comment_json(12, Some(11), "nested", "2026-01-04T00:00:00+00:00"), anchor.clone()),
                ghost, resolved, draft,
                inline(comment_json(10, None, "root", "2026-01-02T00:00:00+00:00"), anchor.clone()),
            ],
            "next": format!("{}{at}?page=2", server.uri())
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&at))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([
            inline(
                comment_json(11, Some(10), "reply", "2026-01-03T00:00:00+00:00"),
                anchor
            ),
            comment_json(
                21,
                Some(20),
                "answer to a deleted comment",
                "2026-01-03T00:00:00+00:00"
            ),
        ]))))
        .mount(&server)
        .await;

    let repo = repo(&server);
    let comments = repo.list_pr_comments(5).await.unwrap();
    let ids: Vec<_> = comments.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["1", "10", "11", "21", "12"]);
    assert_eq!(comments[0].author.username, "ghost");
    assert_eq!(comments[2].reply_to.as_deref(), Some("10"));

    let threads = repo.list_pr_review_threads(5).await.unwrap();
    assert_eq!(threads.len(), 2);
    let open = threads.iter().find(|t| t.id == "10").unwrap();
    assert_eq!(
        (open.path.as_deref(), open.line),
        (Some("src/lib.rs"), Some(12))
    );
    assert!(!open.is_resolved && open.is_outdated);
    let bodies: Vec<_> = open.comments.iter().map(|c| c.body.as_str()).collect();
    assert_eq!(bodies, ["root", "reply", "nested"]);
    let done = threads.iter().find(|t| t.id == "20").unwrap();
    assert_eq!((done.line, done.is_resolved), (Some(3), true));
    assert_eq!(done.comments.len(), 1);
}

#[tokio::test]
async fn comment_ids_round_trip_through_every_write() {
    let server = MockServer::start().await;
    let at = format!("{R}/pullrequests/5/comments");
    let reply = comment_json(99, Some(10), "done", "2026-01-03T00:00:00+00:00");
    for (body, answer) in [
        (
            json!({ "content": { "raw": "done" }, "parent": { "id": 10 } }),
            reply.clone(),
        ),
        (
            json!({ "content": { "raw": "nit" }, "inline": { "path": "src/lib.rs", "to": 7 } }),
            comment_json(50, None, "nit", "2026-01-03T00:00:00+00:00"),
        ),
        (
            json!({ "content": { "raw": "hello" } }),
            comment_json(51, None, "hello", "2026-01-03T00:00:00+00:00"),
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(&at))
            .and(body_json(body))
            .respond_with(ResponseTemplate::new(201).set_body_json(answer))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("PUT"))
        .and(path(format!("{at}/99")))
        .and(body_json(json!({ "content": { "raw": "edited" } })))
        .respond_with(ResponseTemplate::new(200).set_body_json(comment_json(
            99,
            Some(10),
            "edited",
            "2026-01-03T00:00:00+00:00",
        )))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{at}/99")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let repo = repo(&server);
    let posted = repo.reply_pr_review_thread(5, "10", "done").await.unwrap();
    assert_eq!(posted.reply_to.as_deref(), Some("10"));
    let edited = repo
        .update_pr_comment(5, &posted.id, "edited")
        .await
        .unwrap();
    assert_eq!(edited.body, "edited");
    repo.delete_pr_comment(5, &posted.id).await.unwrap();
    let inline = repo
        .add_pr_review_comment(&CreatePullRequestReviewComment {
            number: 5,
            body: "nit".into(),
            commit_id: SHA_B.into(),
            path: "src/lib.rs".into(),
            line: 7,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(inline.id, "50");
    assert_eq!(repo.add_pr_comment(5, "hello").await.unwrap().id, "51");

    // Anything but a number never reaches the server.
    for id in ["..", "", "10/resolve"] {
        assert!(matches!(
            repo.delete_pr_comment(5, id).await,
            Err(Error::Validation(_))
        ));
    }
}

#[tokio::test]
async fn resolving_a_thread_is_idempotent() {
    let server = MockServer::start().await;
    let at = |id: u64| format!("{R}/pullrequests/5/comments/{id}");
    Mock::given(method("POST"))
        .and(path(format!("{}/resolve", at(10))))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "type": "comment_resolution" })),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{}/resolve", at(10))))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let repo = repo(&server);
    repo.resolve_pr_review_thread(5, "10", true).await.unwrap();
    repo.resolve_pr_review_thread(5, "10", false).await.unwrap();

    // 11 is already resolved, 12 already open, 13 does not exist.
    let error = json!({ "type": "error", "error": { "message": "Conflict" } });
    let mut resolved = comment_json(11, None, "x", "2026-01-03T00:00:00+00:00");
    resolved["resolution"] = json!({ "type": "comment_resolution" });
    mount(
        &server,
        "POST",
        &format!("{}/resolve", at(11)),
        409,
        error.clone(),
    )
    .await;
    get(&server, &at(11), resolved).await;
    mount(
        &server,
        "DELETE",
        &format!("{}/resolve", at(12)),
        404,
        error,
    )
    .await;
    get(
        &server,
        &at(12),
        comment_json(12, None, "x", "2026-01-03T00:00:00+00:00"),
    )
    .await;
    repo.resolve_pr_review_thread(5, "11", true).await.unwrap();
    repo.resolve_pr_review_thread(5, "12", false).await.unwrap();
    for resolved in [true, false] {
        let err = repo
            .resolve_pr_review_thread(5, "13", resolved)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::NotFound(_)), "{err:?}");
    }
}

#[tokio::test]
async fn reviews_post_the_comment_before_the_vote() {
    let server = MockServer::start().await;
    let at = format!("{R}/pullrequests/5");
    let vote = json!({
        "type": "participant", "approved": true, "state": "approved", "role": "REVIEWER",
        "user": user("asomov", "Andrey Somov"), "participated_on": "2026-01-03T00:00:00+00:00"
    });
    mount(&server, "POST", &format!("{at}/approve"), 200, vote.clone()).await;
    mount(&server, "POST", &format!("{at}/request-changes"), 200, vote).await;
    Mock::given(method("POST"))
        .and(path(format!("{at}/comments")))
        .respond_with(ResponseTemplate::new(201).set_body_json(comment_json(
            7,
            None,
            "please fix",
            "2026-01-03T00:00:00+00:00",
        )))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let repo = repo(&server);
    let review = |event, body: &str| SubmitReview::new(event, body);
    let posted = repo
        .submit_pr_review(5, &review(ReviewEvent::RequestChanges, "please fix"))
        .await
        .unwrap();
    assert_eq!(posted.id, "7");

    let vote = repo
        .submit_pr_review(5, &review(ReviewEvent::Approve, ""))
        .await
        .unwrap();
    assert_eq!(
        (vote.id.as_str(), vote.author.username.as_str()),
        ("approve-5", "asomov")
    );
    // The comment endpoint now fails: no vote may be left behind.
    repo.submit_pr_review(5, &review(ReviewEvent::Approve, "lgtm"))
        .await
        .unwrap_err();
    assert_eq!(
        requests(&server, "POST", &format!("{at}/approve"))
            .await
            .len(),
        1
    );
    let err = repo
        .submit_pr_review(5, &review(ReviewEvent::Comment, " "))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Validation(_)));
}

async fn merge_body(source: Option<Value>, delete_branch: bool) -> Value {
    let server = MockServer::start().await;
    let mut pr = pr_json(5, "OPEN");
    if let Some(source) = source {
        pr["source"]["repository"] = source;
    }
    let at = format!("{R}/pullrequests/5");
    get(&server, &at, pr).await;
    mount(
        &server,
        "POST",
        &format!("{at}/merge"),
        200,
        pr_json(5, "MERGED"),
    )
    .await;
    repo(&server)
        .merge_pull_request(
            5,
            &MergePullRequest {
                method: MergeMethod::Squash,
                commit_title: Some("Title".into()),
                commit_message: Some("Text".into()),
                delete_branch,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let sent = requests(&server, "POST", &format!("{at}/merge")).await;
    serde_json::from_slice(&sent[0].body).unwrap()
}

#[tokio::test]
async fn merge_deletes_only_branches_of_the_same_repository() {
    let own = merge_body(None, true).await;
    assert_eq!(
        own,
        json!({
            "merge_strategy": "squash", "message": "Title\n\nText", "close_source_branch": true
        })
    );
    // Explicit, because the pull request may have been created with the option set.
    assert_eq!(merge_body(None, false).await["close_source_branch"], false);
    let fork = repo_ref_json("someone/demo", "{9999}");
    assert_eq!(
        merge_body(Some(fork), true).await["close_source_branch"],
        false
    );
    assert_eq!(
        merge_body(Some(Value::Null), true).await["close_source_branch"],
        false
    );
}

async fn merge_with_task(
    tasks: Vec<ResponseTemplate>,
    location: Option<&str>,
) -> crate::Result<()> {
    let server = MockServer::start().await;
    let at = format!("{R}/pullrequests/5/merge");
    let task = format!("{at}/task-status/t1");
    let mut accepted = ResponseTemplate::new(202);
    let default = format!("{}{task}", server.uri());
    accepted = accepted.insert_header("location", location.unwrap_or(&default));
    Mock::given(method("POST"))
        .and(path(&at))
        .respond_with(accepted)
        .mount(&server)
        .await;
    let last = tasks.len() - 1;
    for (i, answer) in tasks.into_iter().enumerate() {
        let mock = Mock::given(method("GET"))
            .and(path(&task))
            .respond_with(answer);
        if i < last {
            mock.up_to_n_times(1).mount(&server).await;
        } else {
            mock.mount(&server).await;
        }
    }
    repo(&server)
        .merge_pull_request(5, &MergePullRequest::default())
        .await
}

#[tokio::test]
async fn background_merges_are_polled() {
    let ok = |body: Value| ResponseTemplate::new(200).set_body_json(body);
    let pending = || ok(json!({ "task_status": "PENDING", "links": {} }));
    let success = ok(json!({ "task_status": "SUCCESS", "merge_result": pr_json(5, "MERGED") }));
    merge_with_task(vec![pending(), pending(), success], None)
        .await
        .unwrap();

    let failed = ResponseTemplate::new(400)
        .set_body_json(json!({ "type": "error", "error": { "message": "1 failed merge check" } }));
    let err = merge_with_task(vec![pending(), failed], None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("1 failed merge check"), "{err}");

    // Neither an endless task nor a merge queue may be reported as merged.
    let err = merge_with_task(vec![pending()], None).await.unwrap_err();
    assert!(err.to_string().contains("did not finish"), "{err}");
    let queued = ok(json!({ "task_status": "PENDING", "queued_pullrequest": { "id": 1 } }));
    let err = merge_with_task(vec![queued], None).await.unwrap_err();
    assert!(err.to_string().contains("merge queue"), "{err}");

    let err = merge_with_task(vec![pending()], Some("https://evil.example/task"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("cross-origin"), "{err}");
}

#[tokio::test]
async fn a_200_merge_response_must_say_merged() {
    let server = MockServer::start().await;
    let mut pr = pr_json(5, "OPEN");
    pr["queued"] = json!(true);
    mount(
        &server,
        "POST",
        &format!("{R}/pullrequests/5/merge"),
        200,
        pr,
    )
    .await;
    let err = repo(&server)
        .merge_pull_request(5, &MergePullRequest::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("merge queue"), "{err}");
}

#[tokio::test]
async fn pipelines_map_to_runs_and_jobs() {
    let server = MockServer::start().await;
    let at = format!("{R}/pipelines");
    Mock::given(method("GET"))
        .and(path(&at))
        .and(query_param("sort", "-created_on"))
        .and(query_param("target.branch", "main"))
        .and(query_param("pagelen", "1"))
        .and(query_param_is_missing("status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "values": [pipeline_json(
                402, completed("SUCCESSFUL"), json!({ "type": "default" }),
                "2026-12-12T18:55:07.1363049Z"
            )],
            "next": format!("{}{at}?page=2", server.uri())
        })))
        .mount(&server)
        .await;
    let repo = repo(&server);
    let runs = repo
        .list_workflow_runs(&ListWorkflowRunsOpts {
            branch: Some("main".into()),
            limit: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(
        (run.id.as_str(), run.workflow_id.as_str()),
        (PIPE, "default")
    );
    assert_eq!(
        (run.status.as_str(), run.conclusion.as_deref()),
        ("completed", Some("success"))
    );
    assert_eq!(run.commit_sha.as_deref(), Some(SHA_A));
    assert_eq!(
        run.url.as_deref(),
        Some("https://bitbucket.org/acme/demo/pipelines/results/402")
    );

    // Build numbers work wherever run ids do.
    let running = json!({ "name": "IN_PROGRESS", "stage": { "name": "PAUSED" } });
    let custom = json!({ "type": "custom", "pattern": "deploy" });
    for segment in ["402", PIPE_SEG] {
        get(
            &server,
            &format!("{at}/{segment}"),
            pipeline_json(
                402,
                running.clone(),
                custom.clone(),
                "2026-12-12T18:55:07.1363049Z",
            ),
        )
        .await;
    }
    for id in ["402", PIPE, &format!("{{{PIPE}}}")] {
        let run = repo.get_workflow_run(id).await.unwrap();
        assert_eq!((run.id.as_str(), run.status.as_str()), (PIPE, "waiting"));
        assert_eq!(run.workflow_id, "custom:deploy");
        assert_eq!(run.conclusion, None);
    }

    get(
        &server,
        &format!("{at}/{PIPE_SEG}/steps"),
        page(json!([
            {
                "uuid": format!("{{{STEP}}}"), "type": "pipeline_step",
                "state": { "name": "COMPLETED", "result": { "name": "ERROR" } },
                "started_on": "2026-12-12T18:55:26.903849383Z",
                "completed_on": "2026-12-12T18:57:12.777962474Z"
            },
            { "uuid": "{2}", "name": "Deploy",
              "state": { "name": "COMPLETED", "result": { "name": "NOT_RUN" } } },
        ])),
    )
    .await;
    let jobs = repo.list_workflow_jobs("402").await.unwrap();
    assert_eq!(jobs[0].id, format!("{PIPE}:{STEP}"));
    assert_eq!(
        (jobs[0].name.as_str(), jobs[0].conclusion.as_deref()),
        ("Step 1", Some("failure"))
    );
    assert_eq!(
        (jobs[1].name.as_str(), jobs[1].conclusion.as_deref()),
        ("Deploy", Some("skipped"))
    );
    assert!(jobs[0].completed_at.is_some());

    Mock::given(method("POST"))
        .and(path(format!("{at}/{PIPE_SEG}/stopPipeline")))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;
    repo.cancel_workflow_run("402").await.unwrap();
    repo.cancel_workflow_run(PIPE).await.unwrap();
}

#[tokio::test]
async fn step_logs_follow_the_storage_redirect_without_credentials() {
    for token in [TOKEN, "me@example.com:ATATT-secret"] {
        let storage = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/log"))
            .and(NoHeader("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_string("+ ./mvnw verify\nok\n"))
            .expect(1)
            .mount(&storage)
            .await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!(
                "{R}/pipelines/{PIPE_SEG}/steps/{STEP_SEG}/log"
            )))
            .respond_with(
                ResponseTemplate::new(307)
                    .insert_header("location", format!("{}/log?sig=1", storage.uri())),
            )
            .mount(&server)
            .await;
        let repo = repo_with_token(&server, token);
        let log = repo.get_job_logs(&format!("{PIPE}:{STEP}")).await.unwrap();
        assert!(log.starts_with("+ ./mvnw"));
        assert!(matches!(
            repo.get_job_logs(STEP).await,
            Err(Error::Validation(_))
        ));
    }
}

#[tokio::test]
async fn run_filters_use_bitbucket_names() {
    let server = MockServer::start().await;
    let at = format!("{R}/pipelines");
    for (status, result, created) in [
        ("FAILED", "FAILED", "2026-12-10T00:00:00Z"),
        ("ERROR", "ERROR", "2026-12-11T00:00:00Z"),
    ] {
        Mock::given(method("GET"))
            .and(path(&at))
            .and(query_param("status", status))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(page(json!([pipeline_json(
                    1,
                    completed(result),
                    json!({ "type": "default" }),
                    created
                )]))),
            )
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path(&at))
        .and(query_param("target.selector.type", "CUSTOM"))
        .and(query_param("target.selector.pattern", "deploy"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([
            pipeline_json(
                3,
                completed("EXPIRED"),
                json!({ "type": "custom", "pattern": "deploy" }),
                "2026-12-09T00:00:00Z"
            ),
            pipeline_json(
                2,
                completed("STOPPED"),
                json!({ "type": "custom", "pattern": "other" }),
                "2026-12-09T00:00:00Z"
            ),
        ]))))
        .mount(&server)
        .await;
    let repo = repo(&server);
    let list = |status: Option<&str>, workflow: Option<&str>, limit| ListWorkflowRunsOpts {
        status: status.map(Into::into),
        workflow_id: workflow.map(Into::into),
        limit,
        ..Default::default()
    };
    // Errors count as failures; both lists are merged by date.
    let failed = repo
        .list_workflow_runs(&list(Some("failed"), None, None))
        .await
        .unwrap();
    assert_eq!(failed.len(), 2);
    assert!(failed[0].created_at > failed[1].created_at);
    let latest = repo
        .list_workflow_runs(&list(Some("failure"), None, Some(1)))
        .await
        .unwrap();
    assert_eq!(latest.len(), 1);
    assert_eq!(latest[0].created_at, failed[0].created_at);

    for id in ["deploy", "custom:deploy"] {
        let runs = repo
            .list_workflow_runs(&list(Some("timed_out"), Some(id), None))
            .await
            .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].run_number, Some(3));
    }
}

#[tokio::test]
async fn dispatch_picks_the_target_type() {
    let server = MockServer::start().await;
    let named = |name: &str| json!({ "name": name, "target": { "hash": SHA_A } });
    get(&server, &format!("{R}/refs/branches/main"), named("main")).await;
    get(&server, &format!("{R}/refs/tags/v1"), named("v1")).await;
    let at = format!("{R}/pipelines");
    mount(&server, "POST", &at, 201, json!({})).await;
    let repo = repo(&server);
    let mut inputs = BTreeMap::new();
    for (workflow, git_ref) in [
        ("custom:Deploy to production", "main"),
        ("", "v1"),
        ("nightly", SHA_B),
    ] {
        repo.dispatch_workflow(&DispatchWorkflow {
            workflow_id: workflow.into(),
            git_ref: git_ref.into(),
            inputs: inputs.clone(),
        })
        .await
        .unwrap();
        inputs.insert("LEVEL".to_string(), "2".to_string());
    }
    let sent: Vec<Value> = requests(&server, "POST", &at)
        .await
        .iter()
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    let variables = json!([{ "key": "LEVEL", "value": "2" }]);
    assert_eq!(
        sent,
        [
            json!({ "target": {
                "type": "pipeline_ref_target", "ref_type": "branch", "ref_name": "main",
                "selector": { "type": "custom", "pattern": "Deploy to production" }
            }}),
            json!({ "target": {
                "type": "pipeline_ref_target", "ref_type": "tag", "ref_name": "v1"
            }, "variables": variables }),
            json!({ "target": {
                "type": "pipeline_commit_target",
                "commit": { "type": "commit", "hash": SHA_B },
                "selector": { "type": "custom", "pattern": "nightly" }
            }, "variables": variables }),
        ]
    );
}

#[tokio::test]
async fn code_search_pages_with_a_cursor() {
    let server = MockServer::start().await;
    get(&server, R, repo_json()).await;
    let at = "/workspaces/acme/codesearch";
    let file = |path: &str, chunks: Value| {
        json!({
            "path": path, "name": path.rsplit('/').next(), "language": "java",
            "url": format!("https://bitbucket.org/acme/demo/src/{SHA_A}/{path}"),
            "version": SHA_A, "branch_or_tag_name": "main", "is_default_branch": true,
            "matched_chunks": chunks
        })
    };
    let chunk = |start: u64, lines: Value| {
        json!({
            "source_code": "logr.Info()", "line_range": { "start": start, "end": start + 4 },
            "matched_line_numbers": lines, "matched_ranges": []
        })
    };
    let first = json!({
        "query": { "search_term": "logr", "filters": { "and": [
            { "attribute": "repository", "eq": "demo" },
            { "attribute": "path", "eq": "src/main" },
            { "attribute": "extension", "eq": "java" }
        ]}},
        "config": { "max_results": 100 }
    });
    let mut second = first.clone();
    second["request_id"] = json!("550e8400");
    second["pagination"] = json!({ "next_cursor": "c2" });
    for (body, answer) in [
        (
            first,
            json!({
                "id": "550e8400",
                "matched_files": [
                    file("src/main/App.java", json!([chunk(10, json!([12])), chunk(30, json!([]))])),
                    file("test/src/main/Other.java", json!([chunk(1, json!([1]))])),
                ],
                "pagination": { "next_cursor": "c2", "has_more": true }
            }),
        ),
        (
            second,
            json!({
                "id": "550e8401",
                "matched_files": [file("src/main/Named.java", json!([]))],
                "pagination": { "next_cursor": null, "has_more": false }
            }),
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(at))
            .and(body_json(body))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer))
            .mount(&server)
            .await;
    }
    let repo = repo(&server);
    let mut opts = SearchCodeOpts {
        path: Some("/src/main/".into()),
        extension: Some(".java".into()),
        git_ref: Some("main".into()),
        limit: None,
    };
    let hits = repo.search_code("logr", &opts).await.unwrap();
    let seen: Vec<_> = hits.iter().map(|h| (h.name.as_str(), h.line)).collect();
    assert_eq!(
        seen,
        [
            ("App.java", Some(12)),
            ("App.java", Some(30)),
            ("Named.java", None)
        ]
    );
    assert_eq!(hits[0].git_ref.as_deref(), Some("main"));
    assert_eq!(hits[0].snippet.as_deref(), Some("logr.Info()"));

    opts.git_ref = Some("topic".into());
    let err = repo.search_code("logr", &opts).await.unwrap_err();
    assert!(matches!(err, Error::NotSupported { .. }), "{err:?}");
}

#[tokio::test]
async fn file_commits_keep_attributes_and_delete_by_omission() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{R}/src/topic/bin/run.sh"),
        entry("bin/run.sh", "commit_file", json!(["executable"])),
    )
    .await;
    let at = format!("{R}/src");
    Mock::given(method("POST"))
        .and(path(&at))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;
    let repo = provider(&server, TOKEN);
    repo.upsert_file("bin/run.sh", "topic", b"#!/bin/sh\n\xff", "Update", None)
        .await
        .unwrap();
    repo.upsert_file("message", "topic", b"new", "Add", None)
        .await
        .unwrap();
    repo.delete_file("old dir/x.txt", "topic", "Delete", None)
        .await
        .unwrap();

    let sent = requests(&server, "POST", &at).await;
    let content_type = sent[0].headers["content-type"].to_str().unwrap();
    assert!(content_type.starts_with("multipart/form-data; boundary="));
    let first = String::from_utf8_lossy(&sent[0].body).into_owned();
    assert!(
        first.contains("name=\"message\"\r\n\r\nUpdate\r\n"),
        "{first}"
    );
    assert!(
        first.contains("name=\"branch\"\r\n\r\ntopic\r\n"),
        "{first}"
    );
    assert!(
        first
            .contains("name=\"/bin/run.sh\"; filename=\"run.sh\"; x-attributes=\"executable\"\r\n")
    );
    assert!(sent[0].body.windows(11).any(|w| w == b"#!/bin/sh\n\xff"));
    // A file called "message" stays apart from the commit message field.
    let second = String::from_utf8_lossy(&sent[1].body).into_owned();
    assert!(second.contains("name=\"/message\"; filename=\"message\"\r\n"));
    assert_eq!(
        sent[2].body,
        b"message=Delete&branch=topic&files=%2Fold+dir%2Fx.txt"
    );
}

#[cfg(feature = "diff")]
#[tokio::test]
async fn creates_a_pull_request_from_a_diff() {
    let server = MockServer::start().await;
    get(&server, R, repo_json()).await;
    let branch = |name: &str| json!({ "name": name, "target": { "hash": SHA_A } });
    get(&server, &format!("{R}/refs/branches/main"), branch("main")).await;
    get(
        &server,
        &format!("{R}/refs/branches/fix%2Fx"),
        branch("fix/x"),
    )
    .await;
    mount(
        &server,
        "POST",
        &format!("{R}/refs/branches"),
        201,
        branch("fix/x"),
    )
    .await;
    let file = format!("{R}/src/{SHA_A}/README.md");
    Mock::given(method("GET"))
        .and(path(&file))
        .and(query_param("format", "meta"))
        .respond_with(ResponseTemplate::new(200).set_body_json(entry(
            "README.md",
            "commit_file",
            json!([]),
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&file))
        .respond_with(ResponseTemplate::new(200).set_body_string("one\ntwo\n"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{R}/src")))
        .and(wiremock::matchers::body_string_contains("one\n2\n"))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&server)
        .await;
    mount(
        &server,
        "POST",
        &format!("{R}/pullrequests"),
        201,
        pr_json(9, "OPEN"),
    )
    .await;
    let pr = repo(&server)
        .create_pull_request_from_diff(&crate::CreatePullRequestFromDiff {
            title: "T".into(),
            body: String::new(),
            base_branch: "main".into(),
            diff: "--- a/README.md\n+++ b/README.md\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n".into(),
            head_branch: Some("fix/x".into()),
            draft: false,
        })
        .await
        .unwrap();
    assert_eq!(pr.number, 9);
}

#[tokio::test]
async fn missing_features_are_reported_as_such() {
    // Nothing is mounted: none of these may reach the server.
    let server = MockServer::start().await;
    let repo = repo(&server);
    macro_rules! unsupported {
        ($($call:expr),+ $(,)?) => {
            $(match $call.await {
                Err(Error::NotSupported { forge, .. }) => assert_eq!(forge, ForgeKind::Bitbucket),
                other => panic!("{}: {:?}", stringify!($call), other.map(|_| ())),
            })+
        };
    }
    unsupported!(
        repo.get_languages(),
        repo.get_contributors(&ListContributorsOpts::default()),
        repo.get_issue(1),
        repo.list_issues(&ListIssuesOpts::default()),
        repo.list_issue_comments(1),
        repo.add_issue_comment(1, "x"),
        repo.list_issue_reactions(1),
        repo.list_pr_reactions(1),
        repo.add_pr_reaction(1, "+1"),
        repo.list_comment_reactions(1, "2", true),
        repo.get_release("v1"),
        repo.get_latest_release(&GetLatestReleaseOpts::default()),
        repo.list_releases(&ListReleasesOpts::default()),
        repo.create_release(&CreateRelease {
            tag_name: "v1".into(),
            name: None,
            body: String::new(),
            target_commitish: None,
            draft: false,
            prerelease: false,
        }),
        repo.upload_release_asset(&UploadReleaseAsset {
            tag_name: "v1".into(),
            name: "a".into(),
            label: None,
            content_type: None,
            bytes: Vec::new(),
        }),
        repo.list_workflows(),
        repo.get_workflow("default"),
        repo.rerun_workflow_run(PIPE, true),
        repo.list_workflow_artifacts(PIPE),
        repo.download_workflow_artifact("1"),
        repo.list_labels(),
        repo.delete_label("bug"),
        repo.list_milestones(IssueStateFilter::All),
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn errors_carry_the_bitbucket_message_but_no_token() {
    let server = MockServer::start().await;
    mount(
        &server,
        "GET",
        &format!("{R}/refs/tags/x"),
        404,
        json!({ "type": "error", "error": {
            "message": "Not found", "detail": "The value provided is not a valid uuid."
        }}),
    )
    .await;
    mount(
        &server,
        "GET",
        &format!("{R}/refs/tags/y"),
        401,
        json!({ "type": "error", "error": { "message": "Token is invalid or expired" } }),
    )
    .await;
    let repo = repo_with_token(&server, "me@example.com:ATATT-secret");
    let err = repo.get_tag("x").await.unwrap_err();
    assert!(matches!(
        &err,
        Error::NotFound(m) if m == "Not found: The value provided is not a valid uuid."
    ));
    let err = repo.get_tag("y").await.unwrap_err();
    assert!(matches!(&err, Error::Auth(m) if m == "Token is invalid or expired"));
    assert!(!format!("{err:?} {err}").contains("secret"));
}

#[tokio::test]
async fn workspaces_list_create_and_delete_repositories() {
    let server = MockServer::start().await;
    let at = "/repositories/acme";
    Mock::given(method("GET"))
        .and(path(at))
        .and(query_param_is_missing("page"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "values": [repo_json()], "next": format!("{}{at}?page=2", server.uri())
        })))
        .mount(&server)
        .await;
    let mut other = repo_json();
    other["full_name"] = json!("acme/other");
    other["slug"] = json!("other");
    Mock::given(method("GET"))
        .and(path(at))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([other]))))
        .mount(&server)
        .await;
    get(
        &server,
        "/workspaces/acme",
        json!({ "slug": "acme", "name": "Acme Inc" }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repositories/acme/my-new-repo"))
        .and(body_json(json!({
            "scm": "git", "name": "My New Repo", "description": "d", "is_private": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repositories/acme/demo"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let owner = owner(&server);
    assert_eq!(owner.get_user().await.unwrap().username, "acme");
    let all = owner
        .list_repositories(&ListOwnerReposOpts::default())
        .await
        .unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].name, "other");
    owner
        .create_repository(&CreateRepoRequest {
            name: "My New Repo".into(),
            description: "d".into(),
            private: true,
        })
        .await
        .unwrap();
    for name in ["", ".", "..", " -..- ", "///"] {
        let err = owner
            .create_repository(&CreateRepoRequest {
                name: name.into(),
                description: String::new(),
                private: true,
            })
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Validation(_)), "{name}: {err:?}");
    }
    let opened = owner.open_repository("demo").unwrap();
    assert_eq!((opened.owner(), opened.name()), ("acme", "demo"));
    assert_eq!(opened.forge(), ForgeKind::Bitbucket);

    owner.delete_repository("demo").await.unwrap();
    for name in ["", "..", "a/b"] {
        assert!(matches!(
            owner.delete_repository(name).await,
            Err(Error::Validation(_))
        ));
    }
    assert_eq!(repo_slug(" Über Repo_1.0 "), "ber-repo_1.0");
}
