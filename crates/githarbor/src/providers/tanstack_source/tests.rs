//! Response bodies are cut down from answers of `source.tanstack.com` on 2026-12-13 (public
//! repositories, no token). Answers to writes, code and commit search, native fork and private
//! pull requests could not be seen live: those follow `/llms.txt`, `/docs/rest` and the `src` CLI.

use serde_json::{Value, json};
use wiremock::matchers::{
    body_bytes, body_json, header, method, path, query_param, query_param_is_missing,
};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::types::{GitRef, parse_ref_advertisement, rule_matches, split_patch};
use super::{EMPTY_PACK, EMPTY_PACK_SHA256};
use crate::traits::ForgeRepository;
use crate::{
    ClientOptions, CommitStatusState, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DispatchWorkflow, Error,
    FileKind, ForgeKind, GetLatestReleaseOpts, IssueState, IssueStateFilter, ListCommitsOpts,
    ListContributorsOpts, ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts,
    ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod, MergePullRequest, PullRequestState,
    PullRequestStateFilter, Repository, ReviewEvent, SearchCodeOpts, SearchCommitsOpts,
    SearchIssuesOpts, SubmitReview, UpdateIssue, UpdatePullRequest, UploadReleaseAsset, Visibility,
    open_owner, open_url,
};

const TOKEN: &str = "tsp_secret";
const SHA: &str = "3187da10faa360b9bf5af9a3d4b232c3a6adb6f8";
const OTHER_SHA: &str = "5a775bb874cd072195ab0b1c096a636df336cb3c";
const REPO: &str = "/api/v1/repos/TanStack/ai";

fn opts() -> ClientOptions {
    ClientOptions::default()
        .with_forge(ForgeKind::TanStackSource)
        .with_token(TOKEN)
        .with_cli_credentials(false)
        .with_max_retries(0)
}

/// The mock server plays the web, the Git and the API side, which share one origin.
fn repo(server: &MockServer) -> Repository {
    open_url(&format!("{}/@TanStack/ai", server.uri()), opts()).unwrap()
}

fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

async fn get(server: &MockServer, route: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(route))
        .and(header("authorization", "Bearer tsp_secret"))
        .respond_with(ok(body))
        .mount(server)
        .await;
}

async fn bodies(server: &MockServer, verb: &str, route: &str) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.method.as_str() == verb && r.url.path() == route)
        .map(|r| {
            if r.body.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&r.body).unwrap()
            }
        })
        .collect()
}

fn repo_json() -> Value {
    json!({
        "owner": "TanStack",
        "name": "ai",
        "description": "",
        "visibility": "public",
        "defaultBranch": "main",
        "cloneUrl": "https://source.tanstack.com/@TanStack/ai.git",
        "htmlUrl": "https://source.tanstack.com/@TanStack/ai",
        "blockCrawlers": false,
        "deleteBranchOnMerge": true,
        "lfsThreshold": null,
        "pushedAt": 1797111571857_i64,
        "createdAt": 1793908292377_i64,
        "parent": null,
        "topics": ["llm"],
        "archived": false,
        "seo": {},
        "branches": ["feat/x", "main"],
        "tags": ["v1"],
        "empty": false
    })
}

fn commit(sha: &str, seconds: i64, parents: &[&str]) -> Value {
    json!({
        "sha": sha,
        "title": "fix: a thing",
        "message": "fix: a thing\n\nCo-authored-by: Someone <s@example.com>",
        "author": {
            "name": "Alem",
            "email": "alem@example.com",
            "timestamp": seconds,
            "tz": "+0200"
        },
        "parents": parents,
        "tree": "d4752be6c68b0c7f061f7c29f18c56d64b0a3554"
    })
}

fn issue_row(number: u64) -> Value {
    json!({
        "number": number,
        "title": "Add password reset",
        "state": "open",
        "visibility": "public",
        "moderation": "visible",
        "author": "tombeckenham",
        "agent": null,
        "labels": ["bug", "via-triage"],
        "assignees": ["tombeckenham"],
        "comments": 3,
        "createdAt": 1797058374934_i64,
        "updatedAt": 1797077352902_i64,
        "closedAt": null,
        "new": false
    })
}

fn issue_detail(number: u64, timeline: Value, next: Value) -> Value {
    json!({
        "number": number,
        "kind": "issue",
        "title": "Add password reset",
        "state": "closed",
        "visibility": "public",
        "moderation": "visible",
        "author": null,
        "agent": null,
        "by": null,
        "labels": ["bug"],
        "assignees": [{ "username": "ana", "note": "please" }],
        "locked": false,
        "pinned": false,
        "createdAt": 1797058374934_i64,
        "updatedAt": 1797077352902_i64,
        "closedAt": 1797077352902_i64,
        "body": null,
        "timeline": timeline,
        "next": next,
        "htmlUrl": format!("https://source.tanstack.com/@TanStack/ai/issues/{number}")
    })
}

fn entry(id: u64, text: Value, extra: Value) -> Value {
    let mut entry = json!({
        "id": id,
        "comment": text,
        "author": "coderabbitai[bot]",
        "agent": null,
        "by": "coderabbitai[bot]",
        "moderation": "visible",
        "at": 1797117312000_i64,
        "updatedAt": 1797117312000_i64,
        "review": null
    });
    for (k, v) in extra.as_object().unwrap() {
        entry[k] = v.clone();
    }
    entry
}

fn labeled_event() -> Value {
    json!({
        "event": "labeled",
        "actor": "tanstack-source",
        "agent": null,
        "by": "tanstack-source",
        "at": 1797117069204_i64,
        "labels": ["bug"]
    })
}

fn pull(number: u64, extra: Value) -> Value {
    let mut pull = json!({
        "number": number,
        "title": "docs: show progress",
        "state": "open",
        "visibility": "public",
        "moderation": "visible",
        "author": "AlemTuzlak",
        "agent": null,
        "by": "AlemTuzlak",
        "labels": ["size:S"],
        "assignees": [],
        "draft": false,
        "autoMerge": null,
        "reviewRequests": [],
        "createdAt": 1794480005602_i64,
        "body": "The README example",
        "base": "main",
        "head": "docs/progress-example",
        "githubHeadLabel": null,
        "headRepo": "TanStack/ai",
        "headSha": SHA,
        "baseSha": OTHER_SHA,
        "mergeCommitSha": null,
        "mergedAt": null,
        "mergedBy": null,
        "mergeable": true,
        "changedFiles": 1,
        "changedLines": 4,
        "tooLarge": false,
        "htmlUrl": format!("https://source.tanstack.com/@TanStack/ai/pull/{number}")
    });
    for (k, v) in extra.as_object().unwrap() {
        pull[k] = v.clone();
    }
    pull
}

fn check_run(name: &str, extra: Value) -> Value {
    let mut run = json!({
        "view": "full",
        "jobId": "436957cd-3232-4d08-b46d-4a3596d1c4ae",
        "name": name,
        "status": "completed",
        "conclusion": "success",
        "startedAt": 1797053395622_i64,
        "completedAt": 1797053430792_i64,
        "summary": "Ended with success.",
        "artifacts": [],
        "contract": null
    });
    for (k, v) in extra.as_object().unwrap() {
        run[k] = v.clone();
    }
    run
}

fn ci_run(id: &str, workflow: &str, extra: Value) -> Value {
    let mut run = json!({
        "id": id,
        "workflow": workflow,
        "event": "pull_request",
        "ref": "refs/heads/refs/pull/2427/head",
        "headSha": SHA,
        "pullNumber": 2428,
        "trust": "untrusted",
        "status": "completed",
        "conclusion": "success",
        "visibility": "public",
        "startedBy": "github-actions[bot]",
        "createdAt": 1797114748484_i64,
        "finishedAt": 1797114948484_i64,
        "planErrors": null,
        "htmlUrl": format!("https://source.tanstack.com/@TanStack/ai/ci/{id}")
    });
    for (k, v) in extra.as_object().unwrap() {
        run[k] = v.clone();
    }
    run
}

// ---- repository, owner, refs, commits ----

#[tokio::test]
async fn repo_info_and_owner() {
    let server = MockServer::start().await;
    get(&server, REPO, repo_json()).await;
    Mock::given(method("GET"))
        .and(path("/api/v1/search/repos"))
        .and(query_param("owner", "TanStack"))
        .and(query_param("includeForks", "include"))
        .respond_with(ok(json!({
            "items": [
                { "owner": "TanStack", "name": "ai-demo", "forkCount": 9 },
                { "owner": "TanStack", "name": "ai", "forkCount": 4 }
            ],
            "next": null
        })))
        .mount(&server)
        .await;
    get(
        &server,
        "/api/v1/orgs/TanStack",
        json!({
            "name": "TanStack",
            "displayName": "TanStack",
            "description": "Open source software",
            "website": "https://tanstack.com",
            "publicEmail": "github@tanstack.com",
            "location": "",
            "avatarUrl": "https://source.tanstack.com/avatars/TanStack?v=1",
            "htmlUrl": "https://source.tanstack.com/@TanStack"
        }),
    )
    .await;

    let repo = repo(&server);
    assert_eq!(repo.owner(), "TanStack");
    let info = repo.get_info().await.unwrap();
    assert_eq!(info.full_name, "TanStack/ai");
    assert_eq!(info.default_branch, "main");
    assert_eq!(info.description, None);
    assert!(!info.private && !info.archived && !info.fork);
    assert_eq!(info.forks, 4);
    assert_eq!(info.topics, ["llm"]);
    assert_eq!(info.pushed_at.unwrap().timestamp_millis(), 1797111571857);

    let owner = repo.get_owner_user().await.unwrap();
    assert_eq!(owner.username, "TanStack");
    assert_eq!(owner.location, None);
    assert_eq!(owner.blog.as_deref(), Some("https://tanstack.com"));

    let opened = open_owner(&format!("{}/@TanStack", server.uri()), opts())
        .unwrap()
        .open_repository("ai")
        .unwrap();
    assert_eq!(opened.get_info().await.unwrap().full_name, "TanStack/ai");
}

#[tokio::test]
async fn owner_repositories_and_people_without_a_profile_route() {
    let server = MockServer::start().await;
    let mut private = repo_json();
    private["name"] = json!("secret");
    private["visibility"] = json!("private");
    private["parent"] = json!({ "owner": "x", "name": "y" });
    let mut unknown = repo_json();
    unknown["visibility"] = Value::Null;
    Mock::given(method("GET"))
        .and(path("/api/v1/repos"))
        .and(query_param("owner", "ana"))
        .respond_with(ok(json!([repo_json(), private, unknown])))
        .mount(&server)
        .await;
    Mock::given(path("/api/v1/orgs/ana"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(json!({ "error": "No organization named ana" })),
        )
        .mount(&server)
        .await;
    let owner = open_owner(&format!("{}/@ana", server.uri()), opts()).unwrap();
    assert_eq!(owner.name(), "ana");
    let person = owner.get_user().await.unwrap();
    assert_eq!(person.username, "ana");
    assert_eq!(person.url, Some(format!("{}/@ana", server.uri())));

    let repos = owner
        .list_repositories(&ListOwnerReposOpts { limit: None })
        .await
        .unwrap();
    // What is not known to be public is not reported as public.
    let private: Vec<bool> = repos.iter().map(|r| r.private).collect();
    assert_eq!(private, [false, true, true]);
    assert!(repos[1].fork);
    let first = owner
        .list_repositories(&ListOwnerReposOpts { limit: Some(1) })
        .await
        .unwrap();
    assert_eq!(first.len(), 1);

    // A name that nobody has is an error, not an invented profile.
    for route in ["/api/v1/orgs/nobody", "/api/v1/repos"] {
        Mock::given(path(route))
            .respond_with(
                ResponseTemplate::new(404)
                    .set_body_json(json!({ "error": "No user or organization named nobody" })),
            )
            .mount(&server)
            .await;
    }
    let nobody = open_owner(&format!("{}/nobody", server.uri()), opts()).unwrap();
    assert!(matches!(nobody.get_user().await, Err(Error::NotFound(_))));
}

#[tokio::test]
async fn creates_and_deletes_repositories() {
    let server = MockServer::start().await;
    let mut created = repo_json();
    created["visibility"] = json!("private");
    Mock::given(method("POST"))
        .and(path("/api/v1/repos"))
        .and(body_json(json!({
            "owner": "TanStack", "name": "ai", "description": "d", "visibility": "private"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(created))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(REPO))
        .respond_with(ok(json!({ "deleted": true })))
        .expect(1)
        .mount(&server)
        .await;
    let owner = open_owner(&format!("{}/@TanStack", server.uri()), opts()).unwrap();
    let repo = owner
        .create_repository(&CreateRepoRequest {
            name: "ai".into(),
            description: "d".into(),
            private: true,
        })
        .await
        .unwrap();
    assert!(repo.private);
    owner.delete_repository("ai").await.unwrap();
}

fn pkt(line: &str) -> String {
    format!("{:04x}{line}", line.len() + 4)
}

fn advertisement() -> Vec<u8> {
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    let c = "c".repeat(40);
    let mut out = pkt("# service=git-upload-pack\n");
    out.push_str("0000");
    out.push_str(&pkt(&format!(
        "{a} HEAD\0multi_ack symref=HEAD:refs/heads/main agent=git/2.47.3\n"
    )));
    out.push_str(&pkt(&format!("{a} refs/heads/main\n")));
    out.push_str(&pkt(&format!("{b} refs/heads/release/v1\n")));
    out.push_str(&pkt(&format!("{c} refs/pull/7/head\n")));
    out.push_str(&pkt(&format!("{c} refs/tags/@tanstack/ai@1.0.0\n")));
    out.push_str(&pkt(&format!("{b} refs/tags/@tanstack/ai@1.0.0^{{}}\n")));
    out.push_str(&pkt(&format!("{a} refs/tags/v1\n")));
    out.push_str("0000");
    out.into_bytes()
}

#[test]
fn ref_advertisement_is_parsed_and_must_be_complete() {
    let raw = advertisement();
    let tags = parse_ref_advertisement(&raw, "refs/tags/").unwrap();
    assert_eq!(
        tags,
        [
            // The peeled commit, not the tag object.
            GitRef {
                name: "@tanstack/ai@1.0.0".into(),
                sha: "b".repeat(40)
            },
            GitRef {
                name: "v1".into(),
                sha: "a".repeat(40)
            },
        ]
    );
    // A cut-off answer is an error, not a shorter list.
    assert!(parse_ref_advertisement(&raw[..raw.len() - 4], "refs/tags/").is_none());
    assert!(parse_ref_advertisement(&raw[..raw.len() - 20], "refs/tags/").is_none());
    assert!(parse_ref_advertisement(b"<html>", "refs/tags/").is_none());
    // An empty repository.
    let empty = format!(
        "{}0000{}0000",
        pkt("# service=git-upload-pack\n"),
        pkt(&format!(
            "{} capabilities^{{}}\0agent=git\n",
            "0".repeat(40)
        ))
    );
    assert_eq!(
        parse_ref_advertisement(empty.as_bytes(), "refs/heads/"),
        Some(Vec::new())
    );
}

#[test]
fn branch_rule_globs() {
    assert!(rule_matches("main", "main"));
    assert!(!rule_matches("main", "main2"));
    assert!(rule_matches("release/*", "release/v1"));
    assert!(!rule_matches("release/*", "release/v1/fix"));
    assert!(rule_matches("release/**", "release/v1/fix"));
    assert!(rule_matches("**/hotfix", "hotfix"));
    assert!(rule_matches("**/hotfix", "a/b/hotfix"));
    assert!(!rule_matches("*", "feat/x"));
    assert!(rule_matches("**", "feat/x"));
    assert!(rule_matches("v?", "v1"));
    assert!(!rule_matches("v?", "v/"));
    assert!(rule_matches("release/**/fix", "release/fix"));
    assert!(rule_matches("release/**/fix", "release/v1/x/fix"));
    assert!(!rule_matches("release/**/fix", "release/prefix"));
    // Not a whole segment: any characters.
    assert!(rule_matches("a**b", "a/x/b"));
    assert!(rule_matches("a**/b", "ax/y/b"));
    assert!(!rule_matches("a**/b", "ab"));
    // The forge refuses these.
    assert!(!rule_matches("", ""));
    assert!(!rule_matches("a***", "ab"));
    assert!(!rule_matches(&"a".repeat(257), &"a".repeat(257)));
}

/// Trying each length of each wildcard would not end within years.
#[test]
fn branch_rules_with_many_wildcards_are_matched_in_linear_time() {
    let name = "a/".repeat(100);
    assert!(!rule_matches(&format!("{}x", "**/".repeat(80)), &name));
    assert!(rule_matches(
        &format!("{}x", "**/".repeat(80)),
        &format!("{name}x")
    ));
    let name = "a".repeat(200);
    assert!(!rule_matches(&format!("{}b", "*a".repeat(100)), &name));
    assert!(rule_matches(&"*a".repeat(100), &name));
}

#[tokio::test]
async fn branches_and_tags_come_with_commits() {
    let server = MockServer::start().await;
    get(&server, REPO, repo_json()).await;
    get(
        &server,
        &format!("{REPO}/ci/rules"),
        json!([{ "pattern": "release/**", "requirePull": true, "requiredChecks": ["pr/test"] }]),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/@TanStack/ai.git/info/refs"))
        .and(query_param("service", "git-upload-pack"))
        .and(header("authorization", "Bearer tsp_secret"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(advertisement()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{REPO}/commits")))
        .and(query_param("ref", "refs/heads/release/v1"))
        .and(query_param("limit", "1"))
        .respond_with(ok(json!([commit(SHA, 1797117140, &[OTHER_SHA])])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{REPO}/commits")))
        .and(query_param("ref", "refs/tags/v1"))
        .respond_with(ok(json!([commit(SHA, 1797117140, &[])])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{REPO}/commits")))
        .and(query_param("ref", "refs/heads/nope"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(json!({ "error": "Unknown ref refs/heads/nope" })),
        )
        .mount(&server)
        .await;

    let repo = repo(&server);
    let branches = repo.list_branches().await.unwrap();
    let seen: Vec<_> = branches
        .iter()
        .map(|b| (b.name.as_str(), b.default, b.protected))
        .collect();
    assert_eq!(seen, [("main", true, false), ("release/v1", false, true)]);
    assert_eq!(branches[1].sha, "b".repeat(40));

    let branch = repo.get_branch("release/v1").await.unwrap();
    assert_eq!(branch.sha, SHA);
    assert!(branch.protected && !branch.default);
    assert_eq!(branch.last_commit_author.unwrap().username, "Alem");
    assert!(matches!(
        repo.get_branch("nope").await,
        Err(Error::NotFound(_))
    ));

    let tags = repo.list_tags().await.unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(tags[0].name, "@tanstack/ai@1.0.0");
    assert_eq!(repo.get_tag("v1").await.unwrap().sha, SHA);
}

#[tokio::test]
async fn branch_rules_that_the_caller_may_not_read_do_not_fail_a_branch() {
    let server = MockServer::start().await;
    get(&server, REPO, repo_json()).await;
    Mock::given(path(format!("{REPO}/ci/rules")))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "error": "CI of this repository is visible only to people with write access or more"
        })))
        .mount(&server)
        .await;
    get(
        &server,
        &format!("{REPO}/commits"),
        json!([commit(SHA, 1797117140, &[])]),
    )
    .await;
    assert!(repo(&server).get_branch("main").await.unwrap().default);
}

#[test]
fn empty_pack_is_what_git_writes() {
    use sha1::{Digest, Sha1};
    let (header, sum) = EMPTY_PACK.split_at(12);
    assert_eq!(header, b"PACK\0\0\0\x02\0\0\0\0");
    assert_eq!(sum, Sha1::digest(header).as_slice());
    let (header, sum) = EMPTY_PACK_SHA256.split_at(12);
    assert_eq!(header, b"PACK\0\0\0\x02\0\0\0\0");
    assert_eq!(sum, sha2::Sha256::digest(header).as_slice());
}

async fn mount_push(server: &MockServer, git_ref: &str, result: Value) {
    mount_push_of(server, git_ref, result, SHA, EMPTY_PACK).await;
}

async fn mount_push_of(
    server: &MockServer,
    git_ref: &str,
    result: Value,
    sha: &str,
    pack: &'static [u8],
) {
    Mock::given(method("POST"))
        .and(path(format!("{REPO}/git/uploads")))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": "up-1", "partBytes": 103809024, "maxObjects": 1000000,
            "expiresAt": 1797117312000_i64
        })))
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path(format!("{REPO}/git/uploads/up-1/parts/1")))
        .and(body_bytes(pack))
        .respond_with(ok(json!({ "n": 1, "bytes": pack.len() })))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{REPO}/git/uploads/up-1/finish")))
        .and(body_json(json!({
            "parts": 1,
            "updates": [{ "ref": git_ref, "old": null, "new": sha }]
        })))
        .respond_with(ok(json!({ "refs": [result], "messages": [] })))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn create_branch_pushes_an_empty_pack() {
    let server = MockServer::start().await;
    mount_push(
        &server,
        "refs/heads/feat/x",
        json!({ "ref": "refs/heads/feat/x", "ok": true }),
    )
    .await;
    get(&server, REPO, repo_json()).await;
    get(&server, &format!("{REPO}/ci/rules"), json!([])).await;
    get(
        &server,
        &format!("{REPO}/commits"),
        json!([commit(SHA, 1797117140, &[])]),
    )
    .await;
    let branch = repo(&server).create_branch("feat/x", SHA).await.unwrap();
    assert_eq!((branch.name.as_str(), branch.sha.as_str()), ("feat/x", SHA));
}

#[tokio::test]
async fn sha256_repositories_get_their_own_pack_and_blob_ids() {
    let server = MockServer::start().await;
    let sha = "ab".repeat(32);
    let git_ref = "refs/heads/feat/x";
    let result = json!({ "ref": git_ref, "ok": true });
    mount_push_of(&server, git_ref, result, &sha, EMPTY_PACK_SHA256).await;
    // The full id is taken as it is: nothing answers `GET /commits`.
    let branch = repo(&server).create_branch("feat/x", &sha).await.unwrap();
    assert_eq!(branch.sha, sha);

    get(
        &server,
        &format!("{REPO}/contents/a.txt"),
        json!({ "ref": "main", "sha": sha, "path": "a.txt", "size": 6, "content": "hello\n" }),
    )
    .await;
    let file = repo(&server).get_file("a.txt", None).await.unwrap();
    // `printf 'hello\n' | git hash-object --stdin` in a repository with SHA-256 ids.
    assert_eq!(
        file.sha.as_deref(),
        Some("2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4")
    );
}

#[tokio::test]
async fn a_pushed_branch_that_cannot_be_read_back_is_not_an_error() {
    let server = MockServer::start().await;
    let git_ref = "refs/heads/feat/x";
    mount_push(&server, git_ref, json!({ "ref": git_ref, "ok": true })).await;
    let branch = repo(&server).create_branch("feat/x", SHA).await.unwrap();
    assert_eq!((branch.name.as_str(), branch.sha.as_str()), ("feat/x", SHA));
}

#[tokio::test]
async fn a_refused_push_is_an_error() {
    let server = MockServer::start().await;
    mount_push(
        &server,
        "refs/heads/feat/x",
        json!({ "ref": "refs/heads/feat/x", "ok": false, "error": "protected" }),
    )
    .await;
    let err = repo(&server).create_branch("feat/x", SHA).await;
    assert!(matches!(err, Err(Error::Validation(m)) if m.contains("protected")));
}

#[tokio::test]
async fn commit_detail_and_filters() {
    let server = MockServer::start().await;
    let mut detail = commit(SHA, 1797117140, &[OTHER_SHA]);
    detail["files"] = json!([
        { "path": "a.ts", "status": "modified", "additions": 14, "deletions": 8 },
        { "path": "b.ts", "status": "added", "additions": null, "deletions": 0 }
    ]);
    detail["patch"] = json!("diff --git a/a.ts b/a.ts\n");
    get(&server, &format!("{REPO}/commits/{SHA}"), detail).await;
    let mut other = commit(OTHER_SHA, 1797000000, &[]);
    other["author"]["name"] = json!("Ana");
    other["author"]["email"] = json!("ana@example.com");
    get(
        &server,
        &format!("{REPO}/commits"),
        json!([commit(SHA, 1797117140, &[OTHER_SHA]), other]),
    )
    .await;

    let repo = repo(&server);
    let commit = repo.get_commit(SHA).await.unwrap();
    assert_eq!(commit.parents, [OTHER_SHA]);
    assert_eq!(commit.files_changed, ["a.ts", "b.ts"]);
    assert_eq!(commit.stats.unwrap().total, 22);
    assert_eq!(commit.created_at.unwrap().timestamp(), 1797117140);
    assert_eq!(
        commit.url,
        Some(format!("{}/@TanStack/ai/commit/{SHA}", server.uri()))
    );
    // A branch name is resolved first: the single route does not take one.
    assert_eq!(repo.get_commit("main").await.unwrap().sha, SHA);

    let by_ana = repo
        .list_commits(&ListCommitsOpts {
            author: Some("ANA@".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(by_ana.len(), 1);
    assert_eq!(by_ana[0].sha, OTHER_SHA);
    let recent = repo
        .list_commits(&ListCommitsOpts {
            since: chrono::DateTime::from_timestamp(1797100000, 0),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(recent.len(), 1);
}

/// `GET /commits` gives 100 commits and no cursor: the rest is walked over the parents.
#[tokio::test]
async fn commits_beyond_the_first_hundred_are_walked_once_each() {
    let id = |n: usize| format!("{n:040x}");
    let history = |from: usize, to: usize, tail: &[String]| -> Value {
        // Newest first, each the child of the next.
        (from..to)
            .map(|n| {
                let parents: Vec<String> = if n + 1 == to && !tail.is_empty() {
                    tail.to_vec()
                } else {
                    vec![id(n + 1)]
                };
                let parents: Vec<&str> = parents.iter().map(String::as_str).collect();
                commit(&id(n), 1_700_000_000 - n as i64, &parents)
            })
            .collect::<Vec<_>>()
            .into()
    };
    let server = MockServer::start().await;
    let page = |r: Option<String>, body: Value| {
        let mock = Mock::given(method("GET")).and(path(format!("{REPO}/commits")));
        match r {
            Some(r) => mock.and(query_param("ref", r)),
            None => mock.and(query_param_is_missing("ref")),
        }
        .respond_with(ok(body))
        .expect(1)
    };
    // The 100th commit merges a side branch (500..502) that joins the main line again at 150.
    page(None, history(0, 100, &[id(100), id(500)]))
        .mount(&server)
        .await;
    let mut main_line = history(100, 200, &[]);
    main_line[99]["parents"] = json!([]);
    page(Some(id(100)), main_line).mount(&server).await;
    page(Some(id(500)), {
        let mut side = history(500, 502, &[id(150)]);
        // Older than the main line by id, but not by date.
        side[0]["author"]["timestamp"] = json!(1_700_000_000_i64 - 120);
        side[1]["author"]["timestamp"] = json!(1_700_000_000_i64 - 130);
        side
    })
    .mount(&server)
    .await;

    let all = repo(&server)
        .list_commits(&ListCommitsOpts::default())
        .await
        .unwrap();
    let mut ids: Vec<&str> = all.iter().map(|c| c.sha.as_str()).collect();
    assert_eq!(ids.len(), 202);
    assert_eq!(ids[..100], (0..100).map(id).collect::<Vec<_>>()[..]);
    let at = |n: usize| ids.iter().position(|i| *i == id(n)).unwrap();
    assert!(at(119) < at(500) && at(500) < at(501) && at(501) < at(150));
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 202);
}

#[tokio::test]
async fn commits_of_a_path_never_end_silently_at_the_limit_of_the_forge() {
    let server = MockServer::start().await;
    let full: Vec<Value> = (0..100)
        .map(|n| commit(&format!("{n:040x}"), 1_700_000_000 - n, &[]))
        .collect();
    Mock::given(method("GET"))
        .and(path(format!("{REPO}/commits")))
        .and(query_param("path", "README.md"))
        .respond_with(ok(json!(full)))
        .mount(&server)
        .await;
    let list = |limit| {
        let repo = repo(&server);
        async move {
            repo.list_commits(&ListCommitsOpts {
                path: Some("/README.md".into()),
                limit,
                ..Default::default()
            })
            .await
        }
    };
    assert_eq!(list(Some(5)).await.unwrap().len(), 5);
    assert_eq!(list(Some(100)).await.unwrap().len(), 100);
    assert!(matches!(list(None).await, Err(Error::Validation(_))));
    assert!(matches!(list(Some(101)).await, Err(Error::Validation(_))));
}

#[tokio::test]
async fn searches_commits_and_code_in_githubs_shape() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/search/commits"))
        .and(query_param("q", "repo:TanStack/ai login"))
        .and(query_param("ref", "dev"))
        .respond_with(ok(json!({
            "total_count": 1,
            "incomplete_results": false,
            "items": [{
                "sha": SHA,
                "html_url": format!("https://source.tanstack.com/@TanStack/ai/commit/{SHA}"),
                "commit": {
                    "message": "fix login",
                    "author": { "name": "Ana", "email": "a@x.io", "date": "2026-12-01T10:00:00Z" },
                    "committer": { "name": "Bot", "email": "b@x.io", "date": "2026-12-01T10:00:00Z" }
                },
                "author": null,
                "parents": [{ "sha": OTHER_SHA }],
                "repository": { "full_name": "TanStack/ai" }
            }]
        })))
        .mount(&server)
        .await;
    let file = |n: usize| {
        json!({
            "path": format!("src/f{n}.ts"),
            "sha": "e".repeat(40),
            "html_url": "https://source.tanstack.com/@TanStack/ai/blob/x/src/f.ts",
            "repository": { "full_name": "TanStack/ai" },
            "text_matches": [
                { "fragment": "useState(1)", "line": 3, "matches": [],
                  "html_url": "https://source.tanstack.com/@TanStack/ai/blob/x/src/f.ts#L3" },
                { "fragment": "useState(2)", "line": 9, "matches": [], "html_url": "u" }
            ]
        })
    };
    for (page, range) in [("1", 0..100), ("2", 100..130)] {
        Mock::given(method("GET"))
            .and(path("/api/v1/search/code"))
            .and(query_param(
                "q",
                "repo:TanStack/ai path:src extension:ts useState(",
            ))
            .and(query_param("page", page))
            .respond_with(ok(json!({
                "total_count": 130,
                "items": range.map(file).collect::<Vec<_>>()
            })))
            .mount(&server)
            .await;
    }
    let repo = repo(&server);
    let commits = repo
        .search_commits(
            "login",
            &SearchCommitsOpts {
                branch: Some("dev".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(commits[0].message, "fix login");
    assert_eq!(commits[0].committer.as_ref().unwrap().username, "Bot");

    let search = |limit| SearchCodeOpts {
        path: Some("/src/".into()),
        extension: Some(".ts".into()),
        limit,
        ..Default::default()
    };
    let all = repo.search_code("useState(", &search(None)).await.unwrap();
    assert_eq!(all.len(), 260);
    assert_eq!((all[1].line, all[1].name.as_str()), (Some(9), "f0.ts"));
    let some = repo
        .search_code("useState(", &search(Some(3)))
        .await
        .unwrap();
    assert_eq!(some.len(), 3);
}

/// The forge may give shorter pages than asked for, and may leave the total out.
#[tokio::test]
async fn a_code_search_goes_on_until_all_is_read() {
    let hit = |n: usize| {
        json!({
            "path": format!("f{n}"),
            "text_matches": [{ "fragment": "x", "line": 1 }]
        })
    };
    for total in [json!({ "total_count": 80 }), json!({})] {
        let server = MockServer::start().await;
        for (page, range) in [("1", 0..50), ("2", 50..80), ("3", 80..80)] {
            let mut body = total.clone();
            body["items"] = range.map(hit).collect();
            Mock::given(method("GET"))
                .and(path("/api/v1/search/code"))
                .and(query_param("page", page))
                .respond_with(ok(body))
                .mount(&server)
                .await;
        }
        let hits = repo(&server)
            .search_code("x", &SearchCodeOpts::default())
            .await
            .unwrap();
        assert_eq!(hits.len(), 80, "{total}");
    }
}

#[tokio::test]
async fn a_code_search_quotes_a_path_with_spaces() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/search/code"))
        .and(query_param(
            "q",
            r#"repo:TanStack/ai path:"my docs/a b" useState("#,
        ))
        .respond_with(ok(json!({ "total_count": 0, "items": [] })))
        .expect(1)
        .mount(&server)
        .await;
    let opts = SearchCodeOpts {
        path: Some("my docs/a b".into()),
        ..Default::default()
    };
    let hits = repo(&server).search_code("useState(", &opts).await.unwrap();
    assert!(hits.is_empty());
}

// ---- files ----

#[tokio::test]
async fn reads_text_and_binary_files() {
    let server = MockServer::start().await;
    let file = |size: usize, binary: bool, content: Value| {
        json!({
            "ref": "main", "sha": SHA, "path": "x", "size": size,
            "binary": binary, "truncated": false, "content": content
        })
    };
    Mock::given(method("GET"))
        .and(path(format!("{REPO}/contents/docs/a%20b.md")))
        .and(query_param("ref", "main"))
        .respond_with(ok(file(6, false, json!("hello\n"))))
        .mount(&server)
        .await;
    get(
        &server,
        &format!("{REPO}/contents/logo.png"),
        file(4, true, Value::Null),
    )
    .await;
    // The bytes f0 90 80 are one U+FFFD, which is as long as they were.
    get(
        &server,
        &format!("{REPO}/contents/cut.txt"),
        file(4, false, json!("\u{fffd}a")),
    )
    .await;
    // Latin-1 text: the forge decoded the byte 0xe9 to U+FFFD.
    get(
        &server,
        &format!("{REPO}/contents/latin1.txt"),
        file(4, false, json!("caf\u{fffd}")),
    )
    .await;
    for (name, bytes) in [
        ("logo.png", b"\x89PNG"),
        ("latin1.txt", b"caf\xe9"),
        ("cut.txt", b"\xf0\x90\x80a"),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/@TanStack/ai/raw/{SHA}/{name}")))
            .and(header("authorization", "Bearer tsp_secret"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;
    }
    get(
        &server,
        &format!("{REPO}/contents/docs"),
        json!({ "ref": "main", "sha": SHA, "path": "docs", "entries": [], "truncated": false }),
    )
    .await;

    let repo = repo(&server);
    let text = repo.get_file("docs/a b.md", Some("main")).await.unwrap();
    assert_eq!(text.text().unwrap(), "hello\n");
    // `echo hello | git hash-object --stdin`
    assert_eq!(
        text.sha.as_deref(),
        Some("ce013625030ba8dba906f756967f9e9ca394464a")
    );
    assert_eq!(
        repo.get_file("logo.png", None).await.unwrap().bytes,
        b"\x89PNG"
    );
    assert_eq!(
        repo.get_file("/latin1.txt", None).await.unwrap().bytes,
        b"caf\xe9"
    );
    assert_eq!(
        repo.get_file("cut.txt", None).await.unwrap().bytes,
        b"\xf0\x90\x80a"
    );
    assert!(matches!(
        repo.get_file("docs", None).await,
        Err(Error::Validation(_))
    ));
}

#[tokio::test]
async fn lists_a_tree_at_one_commit_and_refuses_a_cut_off_folder() {
    let server = MockServer::start().await;
    let folder = |path: &str, entries: Value, truncated: bool| {
        json!({
            "ref": "main", "sha": SHA, "path": path, "entries": entries, "truncated": truncated
        })
    };
    let dir = |p: &str| json!({ "name": p.rsplit('/').next(), "path": p, "type": "dir" });
    let file = |p: &str| json!({ "name": p.rsplit('/').next(), "path": p, "type": "file" });
    Mock::given(path(format!("{REPO}/contents/")))
        .and(query_param("ref", "main"))
        .respond_with(ok(folder(
            "",
            json!([dir("src"), dir("docs"), file("README.md")]),
            false,
        )))
        .mount(&server)
        .await;
    for (p, entries) in [
        ("src", json!([dir("src/lib"), file("src/a.ts")])),
        ("docs", json!([])),
        ("src/lib", json!([file("src/lib/b.ts")])),
    ] {
        Mock::given(path(format!("{REPO}/contents/{p}")))
            .and(query_param("ref", SHA))
            .respond_with(ok(folder(p, entries, false)))
            .mount(&server)
            .await;
    }
    let repo = repo(&server);
    let flat = repo.list_tree("", Some("main"), false).await.unwrap();
    assert_eq!(flat.len(), 3);
    assert_eq!(flat[0].kind, FileKind::Dir);
    let all = repo.list_tree("", Some("main"), true).await.unwrap();
    let paths: Vec<&str> = all.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "src",
            "docs",
            "README.md",
            "src/lib",
            "src/a.ts",
            "src/lib/b.ts"
        ]
    );

    get(
        &server,
        &format!("{REPO}/contents/big"),
        folder("big", json!([file("big/1")]), true),
    )
    .await;
    assert!(matches!(
        repo.list_tree("big", None, false).await,
        Err(Error::Validation(_))
    ));
}

#[tokio::test]
async fn writes_and_deletes_files() {
    let server = MockServer::start().await;
    let route = format!("{REPO}/contents/docs/a.md");
    Mock::given(method("PUT"))
        .and(path(route.clone()))
        .respond_with(ok(json!({ "content": {}, "commit": {} })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(route.clone()))
        .respond_with(ok(json!({ "content": null, "commit": {} })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(route.clone()))
        .and(query_param("ref", "dev"))
        .respond_with(ok(json!({ "sha": SHA, "size": 1, "content": "x" })))
        .mount(&server)
        .await;
    let repo_ref =
        crate::parse_repo_url(&format!("{}/@TanStack/ai", server.uri()), &opts()).unwrap();
    let repo = super::TanStackSourceRepository::new(repo_ref, &opts()).unwrap();
    repo.upsert_file("docs/a.md", "dev", b"new", "Add", None)
        .await
        .unwrap();
    repo.upsert_file("docs/a.md", "dev", b"new", "Edit", Some("blob"))
        .await
        .unwrap();
    repo.delete_file("docs/a.md", "dev", "Drop", None)
        .await
        .unwrap();
    assert_eq!(
        bodies(&server, "PUT", &route).await,
        [
            json!({ "message": "Add", "content": "bmV3", "branch": "dev" }),
            json!({ "message": "Edit", "content": "bmV3", "branch": "dev", "sha": "blob" }),
        ]
    );
    assert_eq!(
        bodies(&server, "DELETE", &route).await,
        [json!({ "message": "Drop", "branch": "dev", "sha": SHA })]
    );
}

// ---- issues and comments ----

#[tokio::test]
async fn lists_issues_over_all_pages() {
    let server = MockServer::start().await;
    let route = format!("{REPO}/issues");
    let mut last = issue_row(3);
    last["author"] = Value::Null;
    last["labels"] = Value::Null;
    last["assignees"] = Value::Null;
    last["state"] = json!("closed");
    last["closedAt"] = json!(1797077352902_i64);
    last["milestone"] = Value::Null;
    let mut first = issue_row(5);
    first["milestone"] = json!({ "number": 2, "title": "v2.0" });
    Mock::given(method("GET"))
        .and(path(route.clone()))
        .and(query_param("state", "all"))
        .and(query_param_is_missing("cursor"))
        .respond_with(ok(json!({ "items": [first, issue_row(4)], "next": "4" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(route.clone()))
        .and(query_param("state", "all"))
        .and(query_param("cursor", "4"))
        .respond_with(ok(json!({ "items": [last], "next": null })))
        .mount(&server)
        .await;
    let repo = repo(&server);
    let all = |limit| ListIssuesOpts {
        state: IssueStateFilter::All,
        limit,
        ..Default::default()
    };
    let issues = repo.list_issues(&all(None)).await.unwrap();
    assert_eq!(issues.len(), 3);
    assert_eq!(issues[0].comments_count, 3);
    assert_eq!(issues[0].labels[1].name, "via-triage");
    assert_eq!(issues[0].assignees[0].username, "tombeckenham");
    assert_eq!(
        issues[0].url,
        Some(format!("{}/@TanStack/ai/issues/5", server.uri()))
    );
    assert_eq!(issues[0].milestone.as_deref(), Some("v2.0"));
    assert_eq!(issues[1].milestone, None);
    assert_eq!(issues[2].milestone, None);
    assert_eq!(issues[2].author, None);
    assert_eq!(issues[2].state, IssueState::Closed);
    assert_eq!(repo.list_issues(&all(Some(2))).await.unwrap().len(), 2);
}

#[tokio::test]
async fn the_route_takes_one_label_and_the_rest_is_matched_here() {
    let server = MockServer::start().await;
    let mut other = issue_row(2);
    other["labels"] = json!(["bug"]);
    Mock::given(method("GET"))
        .and(path(format!("{REPO}/issues")))
        .and(query_param("label", "bug"))
        .and(query_param("query", "reset"))
        .and(query_param("state", "all"))
        .respond_with(ok(json!({ "items": [issue_row(1), other], "next": null })))
        .mount(&server)
        .await;
    let found = repo(&server)
        .search_issues(
            "reset",
            &SearchIssuesOpts {
                labels: vec!["bug".into(), "Via-Triage".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
}

#[tokio::test]
async fn a_repeated_cursor_is_an_error() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{REPO}/issues"),
        json!({ "items": [issue_row(1)], "next": "1" }),
    )
    .await;
    let result = repo(&server).list_issues(&ListIssuesOpts::default()).await;
    assert!(matches!(result, Err(Error::Validation(m)) if m.contains("cursor")));
}

async fn mount_timeline(server: &MockServer, number: u64) {
    let route = format!("{REPO}/issues/{number}");
    Mock::given(method("GET"))
        .and(path(route.clone()))
        .and(query_param_is_missing("cursor"))
        .respond_with(ok(issue_detail(
            number,
            json!([
                labeled_event(),
                entry(10, json!("first"), json!({})),
                entry(11, json!(""), json!({ "review": "approved" })),
                entry(
                    12,
                    json!("changes please"),
                    json!({ "review": "changes_requested" })
                ),
                entry(
                    13,
                    json!("on a line"),
                    json!({ "path": "a.ts", "line": 3, "reviewId": 12 })
                ),
                entry(14, Value::Null, json!({ "moderation": "quarantined" })),
            ]),
            json!("c2"),
        )))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(route))
        .and(query_param("cursor", "c2"))
        .respond_with(ok(issue_detail(
            number,
            json!([
                entry(
                    15,
                    json!("edited"),
                    json!({ "author": null, "updatedAt": 1797117999000_i64 })
                ),
                entry(
                    16,
                    json!("a reply"),
                    json!({ "path": "a.ts", "replyTo": 13 })
                ),
            ]),
            Value::Null,
        )))
        .mount(server)
        .await;
}

#[tokio::test]
async fn reads_an_issue_and_its_whole_conversation() {
    let server = MockServer::start().await;
    mount_timeline(&server, 7).await;
    let repo = repo(&server);
    let issue = repo.get_issue(7).await.unwrap();
    assert_eq!(issue.state, IssueState::Closed);
    assert_eq!(issue.body, "");
    assert_eq!(issue.author, None);
    assert_eq!(issue.assignees[0].username, "ana");
    // Counted like the list rows do: comments, reviews and line comments of both pages.
    assert_eq!(issue.comments_count, 7);

    let comments = repo.list_issue_comments(7).await.unwrap();
    let ids: Vec<&str> = comments.iter().map(|c| c.id.as_str()).collect();
    // No event, bare approval, line comment or held placeholder.
    assert_eq!(ids, ["10", "12", "15"]);
    assert_eq!(comments[0].updated_at, None);
    assert_eq!(comments[0].author.url, None);
    assert_eq!(comments[2].author.username, "ghost");
    assert!(comments[2].updated_at.is_some());
    assert_eq!(
        repo.list_pr_comments(7).await.unwrap()[0].url,
        Some(format!("{}/@TanStack/ai/pull/7#comment-10", server.uri()))
    );
}

#[tokio::test]
async fn comment_ids_round_trip() {
    let server = MockServer::start().await;
    mount_timeline(&server, 7).await;
    Mock::given(method("POST"))
        .and(path(format!("{REPO}/issues/7/comments")))
        .and(body_json(json!({ "body": "edited" })))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(json!({ "id": 15, "moderation": "visible" })),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(format!("{REPO}/issues/comments/10")))
        .and(body_json(json!({ "body": "first" })))
        .respond_with(ok(json!({ "ok": true })))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{REPO}/issues/comments/10")))
        .respond_with(ok(json!({ "ok": true, "notice": null })))
        .expect(2)
        .mount(&server)
        .await;
    let repo = repo(&server);
    let added = repo.add_issue_comment(7, "edited").await.unwrap();
    assert_eq!(added.id, "15");
    assert_eq!(added.created_at.timestamp_millis(), 1797117312000);
    let id = repo.list_issue_comments(7).await.unwrap().remove(0).id;
    let edited = repo.update_issue_comment(7, &id, "first").await.unwrap();
    assert_eq!((edited.id.as_str(), edited.body.as_str()), ("10", "first"));
    repo.delete_issue_comment(7, &id).await.unwrap();
    repo.update_pr_comment(7, &id, "first").await.unwrap();
    repo.delete_pr_comment(7, &id).await.unwrap();
}

#[tokio::test]
async fn a_comment_held_by_screening_is_still_returned() {
    let server = MockServer::start().await;
    mount_timeline(&server, 7).await;
    Mock::given(method("POST"))
        .and(path(format!("{REPO}/issues/7/comments")))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(json!({ "id": 99, "moderation": "screening" })),
        )
        .mount(&server)
        .await;
    get(&server, "/api/v1/user", json!({ "username": "me" })).await;
    let comment = repo(&server).add_pr_comment(7, "hi").await.unwrap();
    assert_eq!((comment.id.as_str(), comment.body.as_str()), ("99", "hi"));
    assert_eq!(comment.author.username, "me");
}

#[tokio::test]
async fn creates_and_updates_issues() {
    let server = MockServer::start().await;
    mount_timeline(&server, 7).await;
    Mock::given(method("POST"))
        .and(path(format!("{REPO}/issues")))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(json!({ "number": 7, "notice": null })),
        )
        .mount(&server)
        .await;
    for route in ["labels", "assignees"] {
        Mock::given(method("PUT"))
            .and(path(format!("{REPO}/issues/7/{route}")))
            .respond_with(ok(json!({})))
            .mount(&server)
            .await;
    }
    Mock::given(method("PATCH"))
        .and(path(format!("{REPO}/issues/7")))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let repo = repo(&server);
    let mut req = CreateIssue::new("T", "B");
    req.labels = vec!["bug".into()];
    req.assignees = vec!["ana".into()];
    assert_eq!(repo.create_issue(&req).await.unwrap().number, 7);
    assert_eq!(
        bodies(&server, "POST", &format!("{REPO}/issues")).await,
        [json!({ "title": "T", "body": "B" })]
    );

    repo.update_issue(
        7,
        &UpdateIssue {
            state: Some(IssueState::Closed),
            labels: Some(vec![]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        bodies(&server, "PATCH", &format!("{REPO}/issues/7")).await,
        [json!({ "state": "closed" })]
    );
    assert_eq!(
        bodies(&server, "PUT", &format!("{REPO}/issues/7/labels")).await,
        [json!({ "labels": ["bug"] }), json!({ "labels": [] })]
    );
    assert_eq!(
        bodies(&server, "PUT", &format!("{REPO}/issues/7/assignees")).await,
        [json!({ "assignees": ["ana"] })]
    );
}

/// Every write succeeds and nothing can be read: each call still says what it did.
#[tokio::test]
async fn a_write_that_succeeded_is_never_an_error() {
    let server = MockServer::start().await;
    // Some answers are JSON of another shape, some are none at all.
    for (verb, route, answer) in [
        ("POST", "/issues", r#"{"number":41}"#),
        ("POST", "/issues/7/comments", r#"{"id":99}"#),
        ("POST", "/pulls", r#"{"number":42,"visibility":"public"}"#),
        ("POST", "/pulls/7/comments", r#"{"id":98}"#),
        ("POST", "/pulls/7/reviews", r#"{"id":97}"#),
        ("POST", "/labels", ""),
        ("POST", "/milestones", r#"{"number":5}"#),
        ("POST", "/releases", "<html>"),
        ("PUT", "/releases/tags/v1/files/a.bin", "[]"),
    ] {
        Mock::given(method(verb))
            .and(path(format!("{REPO}{route}")))
            .respond_with(ResponseTemplate::new(201).set_body_string(answer))
            .expect(1)
            .mount(&server)
            .await;
    }
    let repo = repo(&server);

    let issue = repo
        .create_issue(&CreateIssue::new("T", "B"))
        .await
        .unwrap();
    assert_eq!((issue.number, issue.title.as_str()), (41, "T"));
    assert_eq!((issue.state, issue.body.as_str()), (IssueState::Open, "B"));
    // The answer did not say.
    assert_eq!(issue.visibility, None);

    let comment = repo.add_issue_comment(7, "hi").await.unwrap();
    assert_eq!((comment.id.as_str(), comment.body.as_str()), ("99", "hi"));
    assert_eq!(comment.author.username, "");
    let reply = repo.reply_pr_review_thread(7, "13", "yes").await.unwrap();
    assert_eq!(
        (reply.id.as_str(), reply.reply_to.as_deref()),
        ("98", Some("13"))
    );
    let review = SubmitReview::new(ReviewEvent::Approve, "good");
    assert_eq!(repo.submit_pr_review(7, &review).await.unwrap().id, "97");

    let pull = repo
        .create_pull_request(&CreatePullRequest {
            title: "T".into(),
            body: "B".into(),
            head_branch: "feat/x".into(),
            base_branch: "main".into(),
            draft: true,
        })
        .await
        .unwrap();
    assert_eq!((pull.number, pull.title.as_str()), (42, "T"));
    assert_eq!(pull.source_branch, "feat/x");
    assert_eq!(pull.target_branch, "main");
    assert!(pull.draft && pull.state == PullRequestState::Open);
    assert_eq!(pull.visibility, Some(Visibility::Public));

    let label = CreateLabel {
        name: "bug".into(),
        color: "ff0000".into(),
        description: None,
    };
    assert_eq!(repo.create_label(&label).await.unwrap().name, "bug");
    let milestone = CreateMilestone {
        title: "v2".into(),
        description: Some("d".into()),
        due_on: Some("2027-03-01T00:00:00Z".parse().unwrap()),
    };
    let created = repo.create_milestone(&milestone).await.unwrap();
    assert_eq!((created.number, created.title.as_str()), (5, "v2"));
    assert_eq!(
        (created.description.as_str(), created.due_on),
        ("d", milestone.due_on)
    );
    let release = CreateRelease {
        tag_name: "v1".into(),
        name: None,
        body: String::new(),
        draft: false,
        prerelease: false,
        target_commitish: None,
    };
    assert_eq!(repo.create_release(&release).await.unwrap().tag_name, "v1");
    let file = UploadReleaseAsset {
        tag_name: "v1".into(),
        name: "a.bin".into(),
        label: None,
        content_type: None,
        bytes: b"hello".to_vec(),
    };
    let file = repo.upload_release_asset(&file).await.unwrap();
    assert_eq!((file.name.as_str(), file.size), ("a.bin", 5));
}

/// What is needed for the answer is read before the write, once.
#[tokio::test]
async fn an_update_that_cannot_be_read_back_is_not_an_error() {
    let server = MockServer::start().await;
    for (route, body) in [
        (
            "/issues/7",
            issue_detail(7, json!([entry(10, json!("old"), json!({}))]), Value::Null),
        ),
        ("/pulls/3", pull(3, json!({ "mergeable": true }))),
        ("/pulls/6", pull(6, json!({ "mergeable": true }))),
        // The issue route of a pull request has the time of its close.
        ("/pulls/4", pull(4, json!({ "state": "closed" }))),
        ("/issues/4", issue_detail(4, json!([]), Value::Null)),
        ("/pulls/5", pull(5, json!({ "state": "merged" }))),
        ("/issues/5", issue_detail(5, json!([]), Value::Null)),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("{REPO}{route}")))
            .respond_with(ok(body))
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let repo = repo(&server);
    let issue = repo
        .update_issue(
            7,
            &UpdateIssue {
                title: Some("New".into()),
                state: Some(IssueState::Open),
                labels: Some(vec!["bug".into()]),
                assignees: Some(vec![]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (issue.title.as_str(), issue.state),
        ("New", IssueState::Open)
    );
    assert_eq!(issue.closed_at, None);
    assert_eq!(issue.labels[0].name, "bug");
    assert!(issue.assignees.is_empty());

    let change = UpdatePullRequest {
        title: Some("New".into()),
        state: Some(IssueState::Closed),
        ..Default::default()
    };
    let pull = repo.update_pull_request(3, &change).await.unwrap();
    assert_eq!(pull.title, "New");
    assert_eq!(pull.state, PullRequestState::Closed);
    assert!(pull.closed_at.is_some());
    assert_eq!(pull.mergeable, None);

    // What is closed or merged already stays what it was.
    for (number, state) in [(4, PullRequestState::Closed), (5, PullRequestState::Merged)] {
        let pull = repo.update_pull_request(number, &change).await.unwrap();
        assert_eq!((pull.title.as_str(), pull.state), ("New", state));
        assert_eq!(pull.closed_at.unwrap().timestamp_millis(), 1797077352902);
    }

    let new_base = UpdatePullRequest {
        base_branch: Some("dev".into()),
        ..Default::default()
    };
    let pull = repo.update_pull_request(6, &new_base).await.unwrap();
    assert_eq!(
        (pull.target_branch.as_str(), pull.state),
        ("dev", PullRequestState::Open)
    );
    // Those were about the old base.
    assert_eq!((pull.mergeable, pull.changed_files), (None, None));

    // Nothing was written when the first read fails.
    assert!(repo.update_pull_request(3, &change).await.is_err());
    let route = format!("{REPO}/pulls/3");
    assert_eq!(bodies(&server, "PATCH", &route).await.len(), 1);
}

/// Screening can hide a comment from the timeline, and the timeline can be unreadable.
#[tokio::test]
async fn a_comment_that_the_timeline_does_not_show_can_be_edited() {
    let server = MockServer::start().await;
    mount_timeline(&server, 7).await;
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;
    let repo = repo(&server);
    for number in [7, 8] {
        let edited = repo
            .update_issue_comment(number, "99", "new")
            .await
            .unwrap();
        assert_eq!((edited.id.as_str(), edited.body.as_str()), ("99", "new"));
        // The caller may edit the comments of others, so it is not named as the author.
        assert_eq!(edited.author.username, "");
        assert!(edited.updated_at.is_some());
    }
}

/// The comments of all pages are counted, also when the issue cannot be read back.
#[tokio::test]
async fn an_update_that_cannot_be_read_back_counts_all_comments() {
    let server = MockServer::start().await;
    let route = format!("{REPO}/issues/7");
    for (cursor, next) in [(None, json!("c2")), (Some("c2"), Value::Null)] {
        let page = issue_detail(7, json!([entry(10, json!("x"), json!({}))]), next);
        let mock = Mock::given(method("GET")).and(path(route.clone()));
        match cursor {
            Some(cursor) => mock.and(query_param("cursor", cursor)),
            None => mock.and(query_param_is_missing("cursor")),
        }
        .respond_with(ok(page))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    }
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let change = UpdateIssue {
        title: Some("New".into()),
        ..Default::default()
    };
    let issue = repo(&server).update_issue(7, &change).await.unwrap();
    assert_eq!((issue.title.as_str(), issue.comments_count), ("New", 2));
}

/// Answer the labels and the assignees of issue 7 with these statuses.
async fn mount_labels_and_assignees(server: &MockServer, labels: u16, assignees: u16) {
    for (route, status) in [("labels", labels), ("assignees", assignees)] {
        Mock::given(method("PUT"))
            .and(path(format!("{REPO}/issues/7/{route}")))
            .respond_with(
                ResponseTemplate::new(status)
                    .set_body_json(json!({ "error": format!("bad {route}") })),
            )
            .expect(1)
            .mount(server)
            .await;
    }
}

#[tokio::test]
async fn labels_and_assignees_are_set_independently() {
    // (labels, assignees, parts of the error)
    for (labels, assignees, expected) in [
        (200, 422, vec!["was updated, but", "bad assignees"]),
        (422, 200, vec!["was updated, but", "bad labels"]),
        (
            422,
            422,
            vec!["was not updated", "bad labels", "bad assignees"],
        ),
    ] {
        let server = MockServer::start().await;
        mount_timeline(&server, 7).await;
        mount_labels_and_assignees(&server, labels, assignees).await;
        let change = UpdateIssue {
            labels: Some(vec!["bug".into()]),
            assignees: Some(vec!["ana".into()]),
            ..Default::default()
        };
        let error = repo(&server).update_issue(7, &change).await.unwrap_err();
        let error = error.to_string();
        for part in expected {
            assert!(error.contains(part), "{error}");
        }
    }
}

/// The new issue has what was applied, also when it cannot be read back.
#[tokio::test]
async fn a_new_issue_shows_the_labels_and_assignees_that_were_set() {
    for (labels, assignees) in [(200, 200), (404, 200), (200, 404)] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "number": 7 })))
            .mount(&server)
            .await;
        mount_labels_and_assignees(&server, labels, assignees).await;
        let mut req = CreateIssue::new("T", "B");
        req.labels = vec!["bug".into()];
        req.assignees = vec!["ana".into()];
        let issue = repo(&server).create_issue(&req).await.unwrap();
        assert_eq!(issue.labels.len(), usize::from(labels == 200));
        assert_eq!(issue.assignees.len(), usize::from(assignees == 200));
    }
}

#[tokio::test]
async fn a_comment_whose_text_is_held_has_the_text_that_was_sent() {
    let server = MockServer::start().await;
    mount_timeline(&server, 7).await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 14 })))
        .mount(&server)
        .await;
    let comment = repo(&server).add_issue_comment(7, "hi").await.unwrap();
    assert_eq!((comment.id.as_str(), comment.body.as_str()), ("14", "hi"));
}

/// An error would hide that the issue exists, and a second try would open another one.
#[tokio::test]
async fn an_issue_whose_labels_are_refused_is_returned() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "number": 41 })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({ "error": "no" })))
        .mount(&server)
        .await;
    let mut req = CreateIssue::new("T", "B");
    req.labels = vec!["bug".into()];
    let issue = repo(&server).create_issue(&req).await.unwrap();
    assert_eq!(issue.number, 41);
    assert!(issue.labels.is_empty());
}

/// A refusal is an error status; `merged: false` is the only other one.
#[tokio::test]
async fn only_an_explicit_no_fails_a_merge() {
    let server = MockServer::start().await;
    for (n, answer) in [(1, ""), (2, r#"{"sha":"x"}"#), (3, r#"{"merged":false}"#)] {
        get(&server, &format!("{REPO}/pulls/{n}"), pull(n, json!({}))).await;
        Mock::given(method("PUT"))
            .and(path(format!("{REPO}/pulls/{n}/merge")))
            .respond_with(ResponseTemplate::new(200).set_body_string(answer))
            .mount(&server)
            .await;
    }
    let repo = repo(&server);
    let opts = MergePullRequest::default();
    repo.merge_pull_request(1, &opts).await.unwrap();
    repo.merge_pull_request(2, &opts).await.unwrap();
    assert!(repo.merge_pull_request(3, &opts).await.is_err());
}

#[tokio::test]
async fn reactions_of_items_and_comments() {
    let server = MockServer::start().await;
    for subject in ["issues/7", "issues/comments/10"] {
        get(
            &server,
            &format!("{REPO}/{subject}/reactions"),
            json!([
                { "content": "+1", "count": 3, "users": ["ana", "ben"] },
                { "content": "eyes", "count": 1, "users": ["ana"] }
            ]),
        )
        .await;
        Mock::given(method("POST"))
            .and(path(format!("{REPO}/{subject}/reactions")))
            .and(body_json(json!({ "content": "+1" })))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(json!({ "number": 7, "reactions": [] })),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path(format!("{REPO}/{subject}/reactions/%2B1")))
            .respond_with(ok(json!({ "number": 7, "reactions": [] })))
            .expect(1)
            .mount(&server)
            .await;
    }
    let repo = repo(&server);
    let listed = repo.list_issue_reactions(7).await.unwrap();
    // Every reaction counts, also the ones whose person the forge does not name.
    assert_eq!(listed.len(), 4);
    assert_eq!(listed[1].user.as_ref().unwrap().username, "ben");
    assert_eq!(listed[2].user, None);
    let added = repo.add_issue_reaction(7, "thumbsup").await.unwrap();
    assert_eq!(added.content, "+1");
    repo.remove_issue_reaction(7, "+1").await.unwrap();
    assert_eq!(
        repo.list_comment_reactions(7, "10", true)
            .await
            .unwrap()
            .len(),
        4
    );
    repo.add_comment_reaction(7, "10", "+1", true)
        .await
        .unwrap();
    repo.remove_comment_reaction(7, "10", "+1", false)
        .await
        .unwrap();
}

#[tokio::test]
async fn labels() {
    let server = MockServer::start().await;
    let route = format!("{REPO}/labels");
    get(
        &server,
        &route,
        json!([
            { "name": "bug", "color": "d9ef52", "description": "Broken", "items": 1 },
            { "name": "feature", "color": null, "description": null, "items": 0 }
        ]),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(route.clone()))
        .and(body_json(
            json!({ "name": "a/b", "color": "ff0000", "description": "d" }),
        ))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(json!({ "name": "a/b", "color": "ff0000", "description": "d" })),
        )
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{route}/a%2Fb")))
        .respond_with(ok(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    let repo = repo(&server);
    let labels = repo.list_labels().await.unwrap();
    assert_eq!(labels[0].color, "d9ef52");
    assert_eq!(labels[1].color, "");
    let label = repo
        .create_label(&CreateLabel {
            name: "a/b".into(),
            color: "#ff0000".into(),
            description: Some("d".into()),
        })
        .await
        .unwrap();
    repo.delete_label(&label.name).await.unwrap();
}

/// As `GET /repos/TanStack/source/milestones` answered on 2026-12-27.
fn milestone(number: u64, extra: Value) -> Value {
    let mut row = json!({
        "number": number,
        "title": "Merge only on Source",
        "description": "A GitHub sync setting.",
        "dueOn": null,
        "state": "open",
        "revision": 1,
        "createdAt": 1798270273069_i64,
        "updatedAt": 1798270273069_i64,
        "progress": {
            "closedIssues": 1,
            "totalIssues": 7,
            "openPulls": 0,
            "mergedPulls": 0,
            "closedPulls": 0
        },
        "htmlUrl": format!("https://source.tanstack.com/@TanStack/ai/milestones/{number}")
    });
    for (key, value) in extra.as_object().unwrap() {
        row[key] = value.clone();
    }
    row
}

#[tokio::test]
async fn lists_milestones_over_all_pages() {
    let server = MockServer::start().await;
    let route = format!("{REPO}/milestones");
    let last = milestone(
        2,
        json!({
            "state": "closed", "dueOn": "2027-03-01", "description": null, "progress": null,
            "htmlUrl": null
        }),
    );
    for (cursor, rows, next) in [
        (None, json!([milestone(1, json!({}))]), json!("c2")),
        (Some("c2"), json!([last]), Value::Null),
    ] {
        let mock = Mock::given(method("GET"))
            .and(path(route.clone()))
            .and(query_param("state", "all"));
        match cursor {
            Some(cursor) => mock.and(query_param("cursor", cursor)),
            None => mock.and(query_param_is_missing("cursor")),
        }
        .respond_with(ok(json!({ "items": rows, "totalCount": 2, "next": next })))
        .expect(1)
        .mount(&server)
        .await;
    }
    let all = repo(&server)
        .list_milestones(IssueStateFilter::All)
        .await
        .unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(
        (all[0].number, all[0].title.as_str(), all[0].state.as_str()),
        (1, "Merge only on Source", "open")
    );
    assert_eq!(
        (all[0].open_issues, all[0].closed_issues),
        (Some(6), Some(1))
    );
    assert_eq!(all[0].due_on, None);
    assert_eq!(
        all[0].url.as_deref(),
        Some("https://source.tanstack.com/@TanStack/ai/milestones/1")
    );
    assert_eq!(
        (all[1].state.as_str(), all[1].description.as_str()),
        ("closed", "")
    );
    assert_eq!((all[1].open_issues, all[1].closed_issues), (None, None));
    assert_eq!(
        all[1].due_on.unwrap().to_rfc3339(),
        "2027-03-01T00:00:00+00:00"
    );
    assert_eq!(
        all[1].url,
        Some(format!("{}/@TanStack/ai/milestones/2", server.uri()))
    );
}

#[tokio::test]
async fn creates_milestones() {
    let server = MockServer::start().await;
    let route = format!("{REPO}/milestones");
    Mock::given(method("POST"))
        .and(path(route.clone()))
        .respond_with(ResponseTemplate::new(201).set_body_json(milestone(
            3,
            json!({ "title": "v2", "dueOn": "2027-03-01" }),
        )))
        .mount(&server)
        .await;
    let repo = repo(&server);
    let due = "2027-03-01T17:30:00Z".parse().unwrap();
    let mut wanted = CreateMilestone {
        title: "v2".into(),
        description: Some("d".into()),
        due_on: Some(due),
    };
    let created = repo.create_milestone(&wanted).await.unwrap();
    assert_eq!((created.number, created.title.as_str()), (3, "v2"));
    wanted.description = None;
    wanted.due_on = None;
    repo.create_milestone(&wanted).await.unwrap();
    assert_eq!(
        bodies(&server, "POST", &route).await,
        [
            json!({ "title": "v2", "description": "d", "dueOn": "2027-03-01" }),
            json!({ "title": "v2" }),
        ]
    );
}

// ---- pull requests ----

#[tokio::test]
async fn a_pull_request_names_its_source_only_where_the_forge_does() {
    let server = MockServer::start().await;
    let cases = [
        // (number, fields, branch, head_repo, from_fork)
        (
            1,
            json!({}),
            "docs/progress-example",
            Some("TanStack/ai"),
            Some(false),
        ),
        // Synced from a GitHub fork: `headRepo` names this repository all the same.
        (
            2,
            json!({ "head": "refs/pull/2/head", "githubHeadLabel": "dante01yoon:fix/y" }),
            "fix/y",
            None,
            Some(true),
        ),
        // Imported without a label: nobody knows.
        (
            3,
            json!({ "head": "refs/pull/3/head" }),
            "refs/pull/3/head",
            None,
            None,
        ),
        // A fork on this forge.
        (
            4,
            json!({ "head": "ana:fix/z", "headRepo": "ana/ai" }),
            "fix/z",
            Some("ana/ai"),
            Some(true),
        ),
        // A fork that was deleted.
        (
            5,
            json!({ "head": "ana:fix/z", "headRepo": null }),
            "fix/z",
            None,
            Some(true),
        ),
        // A fork that is private now.
        (
            6,
            json!({ "head": null, "headRepo": null, "headSha": null }),
            "",
            None,
            Some(true),
        ),
        // A private pull request has its branch in the companion repository.
        (
            7,
            json!({ "visibility": "private", "headRepo": "TanStack/ai.private" }),
            "docs/progress-example",
            Some("TanStack/ai.private"),
            Some(true),
        ),
    ];
    for (number, fields, ..) in &cases {
        get(
            &server,
            &format!("{REPO}/pulls/{number}"),
            pull(*number, fields.clone()),
        )
        .await;
    }
    let repo = repo(&server);
    for (number, _, branch, head_repo, from_fork) in cases {
        let pr = repo.get_pull_request(number).await.unwrap();
        assert_eq!(pr.source_branch, branch, "#{number}");
        assert_eq!(pr.head_repo.as_deref(), head_repo, "#{number}");
        assert_eq!(pr.from_fork, from_fork, "#{number}");
    }
}

#[tokio::test]
async fn pull_request_detail_takes_its_times_from_the_issue_route() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{REPO}/pulls/25"),
        pull(
            25,
            json!({
                "state": "merged", "draft": true, "author": null, "body": null, "labels": null,
                "mergedAt": 1796629984432_i64, "mergedBy": "AlemTuzlak"
            }),
        ),
    )
    .await;
    get(
        &server,
        &format!("{REPO}/issues/25"),
        issue_detail(25, json!([]), Value::Null),
    )
    .await;
    let pr = repo(&server).get_pull_request(25).await.unwrap();
    assert_eq!(pr.state, PullRequestState::Merged);
    assert!(pr.draft);
    assert_eq!((pr.author, pr.body.as_str()), (None, ""));
    assert_eq!(pr.merged_by.unwrap().username, "AlemTuzlak");
    assert_eq!(pr.head_sha.as_deref(), Some(SHA));
    // The forge keeps `mergeable: true` after the merge.
    assert_eq!(pr.mergeable, None);
    assert_eq!(pr.updated_at.unwrap().timestamp_millis(), 1797077352902);
    assert_eq!(pr.closed_at.unwrap().timestamp_millis(), 1797077352902);
    assert_eq!((pr.additions, pr.changed_files), (None, Some(1)));
}

/// List rows have no `headRepo` and no `body`.
fn pull_row(number: u64, extra: Value) -> Value {
    let mut row = pull(number, extra);
    for key in ["body", "headRepo", "mergeable", "htmlUrl", "by"] {
        row.as_object_mut().unwrap().remove(key);
    }
    row["updatedAt"] = json!(1797117586000_i64);
    row["closedAt"] = Value::Null;
    row
}

#[tokio::test]
async fn lists_pull_requests_over_all_pages() {
    let server = MockServer::start().await;
    let route = format!("{REPO}/pulls");
    Mock::given(method("GET"))
        .and(path(route.clone()))
        .and(query_param("state", "closed"))
        .and(query_param_is_missing("cursor"))
        .respond_with(ok(json!({
            "items": [
                pull_row(9, json!({ "state": "merged" })),
                pull_row(8, json!({ "visibility": "private" })),
            ],
            "next": "8"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(route.clone()))
        .and(query_param("cursor", "8"))
        .respond_with(ok(json!({
            "items": [pull_row(
                7,
                json!({ "state": "closed", "head": "refs/pull/7/head", "githubHeadLabel": "a:b" })
            )],
            "next": null
        })))
        .mount(&server)
        .await;
    let prs = repo(&server)
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::Closed,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(prs.len(), 3);
    assert_eq!(prs[0].state, PullRequestState::Merged);
    assert_eq!(prs[0].target_branch, "main");
    assert_eq!(prs[0].head_sha.as_deref(), Some(SHA));
    assert_eq!(prs[0].from_fork, Some(false));
    // The row of a private one does not say where its branch is, so neither do we.
    assert_eq!(
        (prs[1].from_fork, prs[1].head_repo.as_deref()),
        (None, None)
    );
    assert_eq!(prs[2].from_fork, Some(true));
}

/// Single reads and list rows both say who may read an item. What they do not say, or say in an
/// unknown way, is never reported as public.
#[tokio::test]
async fn private_issues_and_pull_requests_are_marked() {
    let server = MockServer::start().await;
    let cases = [
        (1, json!("public"), Some(Visibility::Public)),
        (2, json!("private"), Some(Visibility::Private)),
        (3, json!("internal"), None),
        (4, Value::Null, None),
    ];
    let mut issues = Vec::new();
    let mut pulls = Vec::new();
    for (number, visibility, _) in &cases {
        let mut detail = issue_detail(*number, json!([]), Value::Null);
        detail["visibility"] = visibility.clone();
        get(&server, &format!("{REPO}/issues/{number}"), detail).await;
        let detail = pull(*number, json!({ "visibility": visibility }));
        get(&server, &format!("{REPO}/pulls/{number}"), detail).await;
        let mut row = issue_row(*number);
        row["visibility"] = visibility.clone();
        issues.push(row);
        pulls.push(pull_row(*number, json!({ "visibility": visibility })));
    }
    // A row without the field.
    issues[3].as_object_mut().unwrap().remove("visibility");
    pulls[3].as_object_mut().unwrap().remove("visibility");
    for (route, items) in [("issues", issues), ("pulls", pulls)] {
        let page = json!({ "items": items, "next": null });
        get(&server, &format!("{REPO}/{route}"), page).await;
    }

    let repo = repo(&server);
    let issues = repo.list_issues(&ListIssuesOpts::default()).await.unwrap();
    let pulls = repo
        .list_pull_requests(&ListPullRequestsOpts::default())
        .await
        .unwrap();
    assert_eq!((issues.len(), pulls.len()), (4, 4));
    for (n, (number, _, expected)) in cases.iter().enumerate() {
        assert_eq!(issues[n].visibility, *expected, "issue row {number}");
        assert_eq!(pulls[n].visibility, *expected, "pull row {number}");
        let issue = repo.get_issue(*number).await.unwrap();
        assert_eq!(issue.visibility, *expected, "issue {number}");
        let pull = repo.get_pull_request(*number).await.unwrap();
        assert_eq!(pull.visibility, *expected, "pull {number}");
    }
}

#[tokio::test]
async fn a_head_filter_keeps_only_that_branch_of_this_repository() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{REPO}/pulls")))
        .and(query_param("head", "main"))
        .respond_with(ok(json!({
            "items": [
                pull_row(1, json!({ "head": "main" })),
                pull_row(2, json!({ "head": "ana:main" })),
            ],
            "next": null
        })))
        .mount(&server)
        .await;
    let prs = repo(&server)
        .list_pull_requests(&ListPullRequestsOpts {
            head_branch: Some("main".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(prs.iter().map(|p| p.number).collect::<Vec<_>>(), [1]);
}

#[tokio::test]
async fn creates_public_pull_requests_and_updates_them() {
    let server = MockServer::start().await;
    get(&server, &format!("{REPO}/pulls/3"), pull(3, json!({}))).await;
    Mock::given(method("POST"))
        .and(path(format!("{REPO}/pulls")))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "number": 3, "moderation": "visible", "visibility": "public", "htmlUrl": "u"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(format!("{REPO}/pulls/3")))
        .respond_with(ok(json!({})))
        .mount(&server)
        .await;
    let repo = repo(&server);
    for head in ["feat/x", "ana:feat/x", "@ana/ai-fork:feat/x"] {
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
        assert_eq!(pr.number, 3);
    }
    let sent = bodies(&server, "POST", &format!("{REPO}/pulls")).await;
    assert_eq!(
        sent[0],
        json!({ "title": "T", "body": "B", "head": "feat/x", "base": "main", "draft": true })
    );
    assert_eq!(sent[1]["head"], "ana:feat/x");
    assert_eq!(sent[2]["head"], "ana:feat/x");

    repo.update_pull_request(
        3,
        &UpdatePullRequest {
            title: Some("New".into()),
            state: Some(IssueState::Closed),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let new_base = UpdatePullRequest {
        base_branch: Some("dev".into()),
        ..Default::default()
    };
    repo.update_pull_request(3, &new_base).await.unwrap();
    let both = UpdatePullRequest {
        title: Some("New".into()),
        ..new_base
    };
    repo.update_pull_request(3, &both).await.unwrap();
    repo.update_pull_request(3, &UpdatePullRequest::default())
        .await
        .unwrap();
    assert_eq!(
        bodies(&server, "PATCH", &format!("{REPO}/pulls/3")).await,
        [
            json!({ "title": "New", "state": "closed" }),
            json!({ "base": "dev" }),
            json!({ "title": "New", "base": "dev" }),
        ]
    );
}

/// Such as a base that is the head branch itself, or a pull request whose base is on GitHub.
#[tokio::test]
async fn a_refused_base_branch_is_an_error() {
    let server = MockServer::start().await;
    get(&server, &format!("{REPO}/pulls/3"), pull(3, json!({}))).await;
    Mock::given(method("PATCH"))
        .and(path(format!("{REPO}/pulls/3")))
        .and(body_json(json!({ "base": "gone" })))
        .respond_with(
            ResponseTemplate::new(422).set_body_json(json!({ "error": "no branch gone" })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let change = UpdatePullRequest {
        base_branch: Some("gone".into()),
        ..Default::default()
    };
    let error = repo(&server)
        .update_pull_request(3, &change)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no branch gone"), "{error}");
}

const PATCH: &str = "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -11,2 +11,2 @@\n-old\n+diff --git is only text here\n ctx\ndiff --git a/new.ts b/new.ts\n--- /dev/null\n+++ b/new.ts\n@@ -0,0 +1 @@\n+x\ndiff --git a/gone.ts b/gone.ts\n--- a/gone.ts\n+++ /dev/null\n@@ -1 +0,0 @@\n--- a/not-a-header\ndiff --git a/l.png b/l.png\n--- a/l.png\n+++ b/l.png\nBinary file\ndiff --git a/de.json b/de.json\n--- a/de.json\n+++ b/de.json\n(diff too large to show)\n";

#[test]
fn splits_a_patch_by_file() {
    let parts = split_patch(PATCH);
    let paths: Vec<&str> = parts.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(paths, ["README.md", "new.ts", "gone.ts"]);
    assert_eq!(
        parts[0].1,
        "@@ -11,2 +11,2 @@\n-old\n+diff --git is only text here\n ctx\n"
    );
    assert_eq!(parts[2].1, "@@ -1 +0,0 @@\n--- a/not-a-header\n");

    // Unlike `git diff`, the forge does not quote or escape a path (seen live).
    let parts = split_patch(
        "diff --git a/Les 1/caf\u{e9}.py b/Les 1/caf\u{e9}.py\n--- a/Les 1/caf\u{e9}.py\n+++ b/Les 1/caf\u{e9}.py\n@@ -1 +1 @@\n-a\n+b\n",
    );
    assert_eq!(
        parts,
        [("Les 1/caf\u{e9}.py".into(), "@@ -1 +1 @@\n-a\n+b\n".into())]
    );
}

#[tokio::test]
async fn pull_request_files_and_diff() {
    let server = MockServer::start().await;
    let file = |path: &str, status: &str, truncated: bool| {
        json!({
            "path": path, "status": status, "binary": false,
            "additions": 3, "deletions": null, "truncated": truncated
        })
    };
    let details = |extra: Value| {
        let mut d = json!({
            "baseSha": OTHER_SHA, "headSha": SHA, "mergeBaseSha": OTHER_SHA,
            "available": true, "unavailable": null, "tooLarge": null, "truncated": false
        });
        for (k, v) in extra.as_object().unwrap() {
            d[k] = v.clone();
        }
        d
    };
    let files = json!([
        file("README.md", "modified", false),
        file("gone.ts", "deleted", false),
        file("de.json", "modified", true)
    ]);
    for (n, files, diff) in [
        (
            1,
            details(json!({ "files": files })),
            details(json!({ "patch": PATCH })),
        ),
        (
            2,
            details(json!({ "files": files, "truncated": true })),
            details(json!({ "patch": PATCH, "truncated": true })),
        ),
        (
            3,
            details(json!({ "files": null, "available": false, "unavailable": "missing head" })),
            details(json!({ "patch": null, "available": false, "tooLarge": "too many files" })),
        ),
    ] {
        get(&server, &format!("{REPO}/pulls/{n}"), pull(n, json!({}))).await;
        get(&server, &format!("{REPO}/pulls/{n}/files"), files).await;
        get(&server, &format!("{REPO}/pulls/{n}/diff"), diff).await;
    }
    let repo = repo(&server);
    let files = repo.list_pr_files(1).await.unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!((files[0].additions, files[0].deletions), (3, 0));
    assert!(files[0].patch.as_ref().unwrap().starts_with("@@ -11,2"));
    assert!(files[1].patch.is_some());
    assert_eq!(files[2].patch, None);
    assert_eq!(repo.get_pr_diff(1).await.unwrap(), PATCH);

    // A cut-off diff is not passed off as the whole one; the file list is still complete.
    assert!(matches!(
        repo.get_pr_diff(2).await,
        Err(Error::Validation(_))
    ));
    assert_eq!(repo.list_pr_files(2).await.unwrap().len(), 3);

    // Unavailable data is an error, not an empty diff.
    assert!(
        matches!(repo.get_pr_diff(3).await, Err(Error::Validation(m)) if m.contains("too many files"))
    );
    assert!(
        matches!(repo.list_pr_files(3).await, Err(Error::Validation(m)) if m.contains("missing head"))
    );
}

#[tokio::test]
async fn review_threads_round_trip() {
    let server = MockServer::start().await;
    mount_timeline(&server, 7).await;
    get(&server, &format!("{REPO}/pulls/7"), pull(7, json!({}))).await;
    get(
        &server,
        &format!("{REPO}/pulls/7/comments"),
        json!([{
            "id": 13,
            "htmlUrl": "https://source.tanstack.com/@TanStack/ai/pull/7#comment-13",
            "path": "a.ts", "side": "new", "line": 3, "startLine": null, "commitId": SHA,
            "diffHunk": "@@", "outdated": true, "resolved": false, "resolvedBy": null,
            "reviewId": 12,
            "comments": [
                entry(13, json!("on a line"), json!({})),
                entry(16, json!("a reply"), json!({ "author": null }))
            ]
        }]),
    )
    .await;
    for (body, id) in [
        (json!({ "replyTo": 13, "body": "a reply" }), 16),
        (
            json!({
                "path": "a.ts", "side": "new", "line": 3, "commitId": SHA, "body": "on a line"
            }),
            13,
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(format!("{REPO}/pulls/7/comments")))
            .and(body_json(body))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(json!({ "id": id, "moderation": "visible" })),
            )
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("PUT"))
        .and(path(format!("{REPO}/pulls/7/threads/13")))
        .and(body_json(json!({ "resolved": true })))
        .respond_with(ok(json!({})))
        .expect(1)
        .mount(&server)
        .await;

    let repo = repo(&server);
    let threads = repo.list_pr_review_threads(7).await.unwrap();
    let thread = &threads[0];
    assert_eq!((thread.id.as_str(), thread.line), ("13", Some(3)));
    assert!(thread.is_outdated && !thread.is_resolved);
    assert_eq!(thread.comments[0].reply_to, None);
    assert_eq!(thread.comments[1].reply_to.as_deref(), Some("13"));

    let reply = repo
        .reply_pr_review_thread(7, &thread.id, "a reply")
        .await
        .unwrap();
    assert_eq!(
        (reply.id.as_str(), reply.reply_to.as_deref()),
        ("16", Some("13"))
    );
    repo.resolve_pr_review_thread(7, &thread.id, true)
        .await
        .unwrap();
    assert!(matches!(
        repo.reply_pr_review_thread(7, "abc", "x").await,
        Err(Error::Validation(_))
    ));
    // Without a commit, the comment goes to the head of the pull request.
    let comment = repo
        .add_pr_review_comment(&CreatePullRequestReviewComment {
            number: 7,
            body: "on a line".into(),
            commit_id: String::new(),
            path: "a.ts".into(),
            line: 3,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(comment.id, "13");
}

#[tokio::test]
async fn submits_reviews() {
    let server = MockServer::start().await;
    mount_timeline(&server, 7).await;
    Mock::given(method("POST"))
        .and(path(format!("{REPO}/pulls/7/reviews")))
        .and(body_json(
            json!({ "verdict": "changes_requested", "body": "changes please" }),
        ))
        .respond_with(ok(json!({
            "id": 12, "moderation": "visible", "state": "CHANGES_REQUESTED", "htmlUrl": "u"
        })))
        .mount(&server)
        .await;
    let review = repo(&server)
        .submit_pr_review(
            7,
            &SubmitReview::new(ReviewEvent::RequestChanges, "changes please"),
        )
        .await
        .unwrap();
    assert_eq!(review.id, "12");
    assert_eq!(review.author.username, "coderabbitai[bot]");
}

#[tokio::test]
async fn merge_names_the_head_and_deletes_only_a_branch_of_this_repository() {
    let server = MockServer::start().await;
    let cases = [
        (1, json!({}), true),
        (2, json!({ "head": "ana:x", "headRepo": "ana/ai" }), false),
        // The fork is gone, or nobody knows where the branch is.
        (3, json!({ "head": null, "headRepo": null }), false),
        (4, json!({ "head": "refs/pull/4/head" }), false),
        (
            5,
            json!({ "headRepo": null, "visibility": "private" }),
            false,
        ),
    ];
    for (n, fields, _) in &cases {
        get(
            &server,
            &format!("{REPO}/pulls/{n}"),
            pull(*n, fields.clone()),
        )
        .await;
        Mock::given(method("PUT"))
            .and(path(format!("{REPO}/pulls/{n}/merge")))
            .respond_with(ok(json!({
                "merged": true, "sha": OTHER_SHA, "message": "Merged", "landed": [n],
                "deletedBranch": null
            })))
            .mount(&server)
            .await;
    }
    let repo = repo(&server);
    for (n, _, deletes) in &cases {
        repo.merge_pull_request(
            *n,
            &MergePullRequest {
                method: MergeMethod::Squash,
                commit_title: Some("T (#1)".into()),
                commit_message: None,
                delete_branch: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let sent = bodies(&server, "PUT", &format!("{REPO}/pulls/{n}/merge")).await;
        let mut expected =
            json!({ "merge_method": "squash", "sha": SHA, "commit_title": "T (#1)" });
        if *deletes {
            expected["delete_branch"] = json!(true);
        }
        assert_eq!(sent, [expected], "#{n}");
    }

    // Not asked for: the repository's own setting decides.
    repo.merge_pull_request(1, &MergePullRequest::default())
        .await
        .unwrap();
    let sent = bodies(&server, "PUT", &format!("{REPO}/pulls/1/merge")).await;
    assert_eq!(sent[1], json!({ "merge_method": "merge", "sha": SHA }));
}

#[tokio::test]
async fn a_refused_merge_is_an_error() {
    let server = MockServer::start().await;
    get(&server, &format!("{REPO}/pulls/1"), pull(1, json!({}))).await;
    get(
        &server,
        &format!("{REPO}/pulls/2"),
        pull(2, json!({ "headSha": null })),
    )
    .await;
    Mock::given(method("PUT"))
        .respond_with(
            ResponseTemplate::new(405)
                .set_body_json(json!({ "error": "Required check pr/test is pending." })),
        )
        .mount(&server)
        .await;
    let repo = repo(&server);
    let err = repo
        .merge_pull_request(1, &MergePullRequest::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("pr/test is pending"), "{err}");
    assert!(
        repo.merge_pull_request(2, &MergePullRequest::default())
            .await
            .is_err()
    );
    assert_eq!(
        bodies(&server, "PUT", &format!("{REPO}/pulls/2/merge"))
            .await
            .len(),
        0
    );
}

// ---- commit status ----

/// 2026-12-12, a day after which the runs of [`SHA`] were made.
const WRITTEN: i64 = 1_797_050_000;

async fn status_of(
    check_runs: Value,
    pages: Vec<(Option<&str>, Value)>,
) -> (crate::CommitStatus, usize) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{REPO}/check-runs")))
        .and(query_param("sha", SHA))
        .respond_with(ok(check_runs))
        .mount(&server)
        .await;
    get(
        &server,
        &format!("{REPO}/commits/{SHA}"),
        commit(SHA, WRITTEN, &[]),
    )
    .await;
    for (cursor, body) in pages {
        let mock = Mock::given(method("GET")).and(path(format!("{REPO}/ci/runs")));
        match cursor {
            Some(c) => mock.and(query_param("cursor", c)),
            None => mock.and(query_param_is_missing("cursor")),
        }
        .respond_with(ok(body))
        .mount(&server)
        .await;
    }
    let status = repo(&server).get_commit_status(SHA).await.unwrap();
    let pages = bodies(&server, "GET", &format!("{REPO}/ci/runs"))
        .await
        .len();
    (status, pages)
}

fn no_runs() -> Vec<(Option<&'static str>, Value)> {
    vec![(None, json!({ "items": [], "next": null }))]
}

#[tokio::test]
async fn status_reads_jobs_and_github_checks() {
    let green = || check_run("test", json!({}));
    let github = check_run(
        "CodeRabbit",
        json!({
            "jobId": "", "startedAt": null, "summary": "", "source": "github",
            "url": "https://app.coderabbit.ai/x"
        }),
    );
    let (status, _) = status_of(json!([green(), github]), no_runs()).await;
    assert_eq!(status.state, CommitStatusState::Success);
    assert_eq!(status.sha, SHA);
    assert!(
        status.checks[0]
            .target_url
            .as_ref()
            .unwrap()
            .ends_with("/@TanStack/ai/jobs/436957cd-3232-4d08-b46d-4a3596d1c4ae")
    );
    assert_eq!(
        status.checks[1].target_url.as_deref(),
        Some("https://app.coderabbit.ai/x")
    );

    for (extra, expected) in [
        (
            json!({ "conclusion": "failure" }),
            CommitStatusState::Failure,
        ),
        (
            json!({ "conclusion": "cancelled" }),
            CommitStatusState::Error,
        ),
        (
            json!({ "status": "in_progress", "conclusion": null }),
            CommitStatusState::Pending,
        ),
        (
            json!({ "status": "waiting", "conclusion": null }),
            CommitStatusState::Pending,
        ),
        // A conclusion from the future must not count as passed.
        (
            json!({ "conclusion": "brand_new" }),
            CommitStatusState::Unknown,
        ),
        (json!({ "conclusion": null }), CommitStatusState::Unknown),
        (
            json!({ "conclusion": "skipped" }),
            CommitStatusState::Success,
        ),
        // A re-run replaced it.
        (
            json!({ "conclusion": "failure", "superseded": true }),
            CommitStatusState::Success,
        ),
    ] {
        let runs = json!([green(), check_run("other", extra.clone())]);
        let (status, _) = status_of(runs, no_runs()).await;
        assert_eq!(status.state, expected, "{extra}");
    }
    let (none, _) = status_of(json!([]), no_runs()).await;
    assert_eq!(none.state, CommitStatusState::Unknown);
}

#[tokio::test]
async fn status_sees_ci_runs_that_have_no_check_run_yet() {
    let green = json!([check_run("CodeRabbit", json!({}))]);
    for (extra, expected, says) in [
        (
            json!({ "status": "waiting_approval", "conclusion": null }),
            CommitStatusState::Pending,
            "waiting_approval",
        ),
        (
            json!({ "conclusion": "failure", "planErrors": ["pr.ts: Syntax error"] }),
            CommitStatusState::Failure,
            "pr.ts: Syntax error",
        ),
        (
            json!({ "status": "cancelled", "conclusion": "cancelled" }),
            CommitStatusState::Error,
            "cancelled",
        ),
    ] {
        // It is on the second page, behind the runs of other commits.
        let other = ci_run(
            "r0",
            "pr",
            json!({ "headSha": OTHER_SHA, "conclusion": "failure" }),
        );
        let pages = vec![
            (None, json!({ "items": [other], "next": "2" })),
            (
                Some("2"),
                json!({ "items": [ci_run("r1", "pr", extra)], "next": null }),
            ),
        ];
        let (status, _) = status_of(green.clone(), pages).await;
        assert_eq!(status.state, expected);
        assert_eq!(status.checks.len(), 2);
        assert_eq!(status.checks[1].context, "pr");
        assert_eq!(status.checks[1].description.as_deref(), Some(says));
    }
}

#[tokio::test]
async fn status_takes_the_newest_run_and_stops_at_the_age_of_the_commit() {
    let cancelled = json!({ "status": "cancelled", "conclusion": "cancelled" });
    let old = json!({
        "headSha": OTHER_SHA, "createdAt": (WRITTEN - 3 * 86_400) * 1000
    });
    let pages = vec![
        (
            None,
            json!({
                "items": [
                    ci_run("r3", "pr", json!({})),
                    // The run that r3 replaced.
                    ci_run("r2", "pr", cancelled),
                    ci_run("r1", "pr", old),
                ],
                "next": "older"
            }),
        ),
        (
            Some("older"),
            json!({ "items": [ci_run("r0", "pr", json!({}))], "next": "oldest" }),
        ),
    ];
    let (status, read) = status_of(json!([check_run("test", json!({}))]), pages).await;
    assert_eq!(status.state, CommitStatusState::Success);
    assert_eq!(status.checks.len(), 1);
    assert_eq!(read, 1);
}

#[tokio::test]
async fn status_of_a_commit_whose_runs_were_not_all_seen_is_not_green() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{REPO}/check-runs"),
        json!([check_run("test", json!({}))]),
    )
    .await;
    Mock::given(path(format!("{REPO}/commits/{SHA}")))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({ "error": "Commit not found" })),
        )
        .mount(&server)
        .await;
    Mock::given(path(format!("{REPO}/ci/runs")))
        .respond_with(|request: &Request| {
            let page: usize = request
                .url
                .query_pairs()
                .find(|(k, _)| k == "cursor")
                .map_or(0, |(_, v)| v.parse().unwrap());
            ok(json!({ "items": [], "next": (page + 1).to_string() }))
        })
        .expect(super::MAX_RUN_PAGES as u64)
        .mount(&server)
        .await;
    let status = repo(&server).get_commit_status(SHA).await.unwrap();
    assert_eq!(status.state, CommitStatusState::Unknown);
}

#[tokio::test]
async fn status_resolves_a_branch_name() {
    let server = MockServer::start().await;
    Mock::given(path(format!("{REPO}/commits")))
        .and(query_param("ref", "main"))
        .respond_with(ok(json!([commit(SHA, WRITTEN, &[])])))
        .mount(&server)
        .await;
    get(
        &server,
        &format!("{REPO}/commits/{SHA}"),
        commit(SHA, WRITTEN, &[]),
    )
    .await;
    Mock::given(path(format!("{REPO}/check-runs")))
        .and(query_param("sha", SHA))
        .respond_with(ok(json!([check_run("test", json!({}))])))
        .mount(&server)
        .await;
    get(
        &server,
        &format!("{REPO}/ci/runs"),
        json!({ "items": [], "next": null }),
    )
    .await;
    let status = repo(&server).get_commit_status("main").await.unwrap();
    assert_eq!(
        (status.sha.as_str(), status.state),
        (SHA, CommitStatusState::Success)
    );
}

// ---- CI ----

#[tokio::test]
async fn workflows_and_runs() {
    let server = MockServer::start().await;
    let workflow = json!({
        "name": "pr", "file": ".source/workflows/pr.ts", "state": "active",
        "triggers": ["pull_request"], "hidden": false
    });
    get(
        &server,
        &format!("{REPO}/ci/workflows"),
        json!([workflow.clone()]),
    )
    .await;
    get(
        &server,
        &format!("{REPO}/ci/workflows/.source%2Fworkflows%2Fpr.ts"),
        workflow,
    )
    .await;
    Mock::given(method("GET"))
        .and(path(format!("{REPO}/ci/runs")))
        .and(query_param("workflow", "pr"))
        .and(query_param("ref", "main"))
        .and(query_param("status", "completed"))
        .respond_with(ok(json!({
            "items": [
                ci_run("r1", "pr", json!({ "ref": "refs/heads/main" })),
                ci_run("r2", "pr", json!({ "conclusion": "failure" })),
            ],
            "next": null
        })))
        .mount(&server)
        .await;
    let repo = repo(&server);
    let workflows = repo.list_workflows().await.unwrap();
    assert_eq!(workflows[0].id, "pr");
    assert_eq!(workflows[0].path, ".source/workflows/pr.ts");
    let runs = repo
        .list_workflow_runs(&ListWorkflowRunsOpts {
            // The run route knows names only, so a file is looked up.
            workflow_id: Some(workflows[0].path.clone()),
            branch: Some("main".into()),
            status: Some("failure".into()),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].id, "r2");
    assert_eq!(runs[0].commit_sha.as_deref(), Some(SHA));
    assert_eq!(runs[0].branch.as_deref(), Some("refs/pull/2427/head"));
    assert_eq!(runs[0].completed_at, runs[0].updated_at);
}

#[tokio::test]
async fn job_ids_lead_to_their_logs() {
    let server = MockServer::start().await;
    let run_id = "9e66aebb-4425-735d-ece6-cf85348c36ab";
    let run_path = format!("{REPO}/ci/runs/{run_id}");
    let job = |key: &str, status: &str, conclusion: Value| {
        json!({
            "key": key, "name": "test", "cell": {}, "needs": [], "status": status,
            "conclusion": conclusion, "jobId": null, "attempt": 2, "outputs": {},
            "startedAt": 1796998256979_i64, "finishedAt": null, "endReason": null
        })
    };
    let mut run = ci_run(run_id, "pr", json!({ "conclusion": "failure" }));
    run["jobs"] = json!([
        job("test (shard: 1)", "completed", json!("failure")),
        job("preview", "pending", Value::Null)
    ]);
    get(&server, &run_path, run).await;
    get(
        &server,
        &format!("{run_path}/timing"),
        json!({ "run": {}, "jobs": [
            { "key": "test (shard: 1)", "spans": [
                { "name": "Start the job", "kind": "wait", "startedAt": 1, "durationMs": 2 },
                { "name": "Set up Node", "kind": "step", "durationMs": 1412, "conclusion": "success" },
                { "name": "Run Checks", "kind": "step", "durationMs": 61463, "conclusion": "failure" }
            ] },
            { "key": "preview", "spans": null }
        ] }),
    )
    .await;
    let logs = format!("{run_path}/jobs/test%20%28shard%3A%201%29/logs");
    for (from, text) in [("1", "one\ntwo\n"), ("3", "three"), ("4", "")] {
        Mock::given(method("GET"))
            .and(path(logs.clone()))
            .and(query_param("from", from))
            .respond_with(ResponseTemplate::new(200).set_body_string(text))
            .expect(1)
            .mount(&server)
            .await;
    }
    let repo = repo(&server);
    let jobs = repo.list_workflow_jobs(run_id).await.unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].name, "test (shard: 1)");
    assert_eq!(jobs[0].steps.len(), 2);
    assert_eq!(jobs[0].steps[1].conclusion.as_deref(), Some("failure"));
    assert!(jobs[1].steps.is_empty());
    // The forge decides how many lines an answer has; reading goes on until none is left.
    assert_eq!(
        repo.get_job_logs(&jobs[0].id).await.unwrap(),
        "one\ntwo\nthree"
    );
    assert!(matches!(
        repo.get_job_logs("436957cd").await,
        Err(Error::Validation(_))
    ));
}

#[tokio::test]
async fn jobs_come_without_steps_when_the_timing_fails() {
    let server = MockServer::start().await;
    let mut run = ci_run("r1", "pr", json!({}));
    run["jobs"] = json!([{ "key": "test" }]);
    get(&server, &format!("{REPO}/ci/runs/r1"), run).await;
    let jobs = repo(&server).list_workflow_jobs("r1").await.unwrap();
    assert_eq!(jobs[0].id, "r1/test");
}

#[tokio::test]
async fn starts_reruns_and_cancels_runs() {
    let server = MockServer::start().await;
    for (route, body) in [
        (
            "ci/workflows/deploy/runs",
            json!({ "ref": "main", "inputs": { "env": "prod" } }),
        ),
        ("ci/runs/r1/rerun", json!({ "failedOnly": true })),
    ] {
        Mock::given(method("POST"))
            .and(path(format!("{REPO}/{route}")))
            .and(body_json(body))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path(format!("{REPO}/ci/runs/r1/cancel")))
        .respond_with(ok(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    let repo = repo(&server);
    repo.dispatch_workflow(&DispatchWorkflow {
        workflow_id: "deploy".into(),
        git_ref: "main".into(),
        inputs: [("env".to_string(), "prod".to_string())].into(),
    })
    .await
    .unwrap();
    repo.rerun_workflow_run("r1", true).await.unwrap();
    repo.cancel_workflow_run("r1").await.unwrap();
}

#[tokio::test]
async fn ci_artifacts() {
    let server = MockServer::start().await;
    let id = "00ada2d1-bf7c-422d-8ef3-554fec3ad9bc";
    get(
        &server,
        &format!("{REPO}/ci/runs/r1/artifacts"),
        json!([{
            "id": id, "name": "e2e-report-4", "size": 474889,
            "contentType": "application/octet-stream", "createdAt": 1797116056742_i64,
            "downloadUrl": format!("https://source.tanstack.com/@TanStack/ai/artifacts/{id}"),
            "job": "e2e (shard: 4)"
        }]),
    )
    .await;
    Mock::given(method("GET"))
        .and(path(format!("{REPO}/artifacts/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"zip"))
        .mount(&server)
        .await;
    let repo = repo(&server);
    let artifacts = repo.list_workflow_artifacts("r1").await.unwrap();
    assert_eq!(artifacts[0].size_in_bytes, Some(474889));
    assert_eq!(
        repo.download_workflow_artifact(&artifacts[0].id)
            .await
            .unwrap(),
        b"zip"
    );
}

// ---- releases ----

fn release(tag: &str, extra: Value) -> Value {
    let mut release = json!({
        "id": "3fd66ca2-421a-440c-9489-ff8c662c086b",
        "tag": tag,
        "name": null,
        "body": null,
        "draft": false,
        "prerelease": false,
        "latest": true,
        "targetOid": SHA,
        "author": "AlemTuzlak",
        "createdAt": 1796334513140_i64,
        "updatedAt": 1796334513873_i64,
        "publishedAt": 1796334513873_i64,
        "url": format!("https://source.tanstack.com/@TanStack/ai/releases/tag/{tag}")
    });
    for (k, v) in extra.as_object().unwrap() {
        release[k] = v.clone();
    }
    release
}

fn release_file() -> Value {
    json!({
        "id": "2ada9618-2734-416c-89bb-643b9b672048",
        "name": "tasks 1.tar.gz",
        "size": 18739,
        "contentType": "application/gzip",
        "sha256": "bfc0",
        "uploader": "AlemTuzlak",
        "createdAt": 1796334513396_i64,
        "url": "https://source.tanstack.com/@TanStack/ai/releases/download/v1/tasks.tar.gz"
    })
}

#[tokio::test]
async fn releases_come_with_their_files_over_all_pages() {
    let server = MockServer::start().await;
    let route = format!("{REPO}/releases");
    Mock::given(method("GET"))
        .and(path(route.clone()))
        .and(query_param_is_missing("cursor"))
        .respond_with(ok(json!({
            "releases": [
                release("draft", json!({ "draft": true, "publishedAt": null, "fileCount": 0 })),
                release("release/v2", json!({ "prerelease": true, "fileCount": 1 })),
            ],
            "next": "2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(route.clone()))
        .and(query_param("cursor", "2"))
        .respond_with(ok(
            json!({ "releases": [release("v1", json!({ "fileCount": 0 }))], "next": null }),
        ))
        .mount(&server)
        .await;
    get(
        &server,
        &format!("{route}/tags/release%2Fv2"),
        release(
            "release/v2",
            json!({ "prerelease": true, "files": [release_file()] }),
        ),
    )
    .await;
    get(
        &server,
        &format!("{route}/latest"),
        release("v1", json!({ "name": "One", "files": [] })),
    )
    .await;
    let repo = repo(&server);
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
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].published_at, None);
    assert_eq!(
        (all[1].name.as_str(), all[1].body.as_str()),
        ("release/v2", "")
    );
    assert_eq!(all[1].assets[0].size, 18739);
    let latest = repo
        .get_latest_release(&GetLatestReleaseOpts::default())
        .await
        .unwrap();
    assert_eq!(latest.name, "One");
    let latest = repo
        .get_latest_release(&GetLatestReleaseOpts {
            include_drafts: false,
            include_prereleases: true,
        })
        .await
        .unwrap();
    assert_eq!(latest.tag_name, "release/v2");
    assert_eq!(
        repo.get_release("release/v2").await.unwrap().assets.len(),
        1
    );
}

#[tokio::test]
async fn a_release_with_a_target_pushes_its_missing_tag() {
    let server = MockServer::start().await;
    mount_push(
        &server,
        "refs/tags/v2",
        json!({ "ref": "refs/tags/v2", "ok": true }),
    )
    .await;
    Mock::given(path(format!("{REPO}/commits")))
        .and(query_param("ref", "refs/tags/v2"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "error": "Unknown ref" })))
        .mount(&server)
        .await;
    Mock::given(path(format!("{REPO}/commits")))
        .and(query_param("ref", "refs/tags/v1"))
        .respond_with(ok(json!([commit(OTHER_SHA, 1, &[])])))
        .mount(&server)
        .await;
    Mock::given(path(format!("{REPO}/commits")))
        .and(query_param("ref", "main"))
        .respond_with(ok(json!([commit(SHA, 1, &[])])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{REPO}/releases")))
        .respond_with(ResponseTemplate::new(201).set_body_json(release("v2", json!({}))))
        .mount(&server)
        .await;
    let repo = repo(&server);
    for (tag, target) in [("v2", Some("main")), ("v1", Some("main")), ("v0", None)] {
        repo.create_release(&CreateRelease {
            tag_name: tag.into(),
            name: None,
            body: "notes".into(),
            target_commitish: target.map(str::to_string),
            draft: false,
            prerelease: true,
        })
        .await
        .unwrap();
    }
    // One push (see `mount_push`): a tag that exists stays where it is.
    let sent = bodies(&server, "POST", &format!("{REPO}/releases")).await;
    assert_eq!(
        sent[0],
        json!({ "tag": "v2", "body": "notes", "draft": false, "prerelease": true })
    );
    assert_eq!(sent.len(), 3);
}

#[tokio::test]
async fn uploads_a_release_file_with_its_checksum() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(format!(
            "{REPO}/releases/tags/release%2Fv1/files/tasks%201.tar.gz"
        )))
        // sha256("hello")
        .and(header(
            "x-content-sha256",
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        ))
        .and(header("content-length", "5"))
        .and(header("content-type", "application/gzip"))
        .and(header("authorization", "Bearer tsp_secret"))
        .and(body_bytes(b"hello"))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_file()))
        .expect(1)
        .mount(&server)
        .await;
    let asset = repo(&server)
        .upload_release_asset(&UploadReleaseAsset {
            tag_name: "release/v1".into(),
            name: "tasks 1.tar.gz".into(),
            label: None,
            content_type: Some("application/gzip".into()),
            bytes: b"hello".to_vec(),
        })
        .await
        .unwrap();
    assert_eq!(asset.name, "tasks 1.tar.gz");
}

// ---- errors, tokens, capabilities ----

#[tokio::test]
async fn errors_carry_the_text_of_the_forge_and_never_the_token() {
    let server = MockServer::start().await;
    for (number, status, text) in [
        (1, 401, "This access token is unknown or was revoked."),
        (
            2,
            403,
            "Issues of this repository are visible only to people with write access or more",
        ),
        (3, 404, "Issue not found"),
        (4, 409, "The file changed since that version"),
        (5, 422, "`state` is open, closed or all"),
        (6, 503, "The git servers are busy"),
    ] {
        Mock::given(path(format!("{REPO}/issues/{number}")))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({ "error": text })))
            .mount(&server)
            .await;
    }
    Mock::given(path(format!("{REPO}/issues/7")))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "60")
                .set_body_json(json!({ "error": "Too many requests" })),
        )
        .mount(&server)
        .await;
    let repo = repo(&server);
    for number in 1..=7 {
        let err = repo.get_issue(number).await.unwrap_err();
        assert!(!format!("{err:?} {err}").contains(TOKEN));
        match number {
            1 | 2 => assert!(matches!(err, Error::Auth(_))),
            3 => assert!(matches!(err, Error::NotFound(m) if m == "Issue not found")),
            4 | 5 => assert!(matches!(err, Error::Validation(_))),
            7 => assert!(matches!(
                err,
                Error::RateLimited {
                    reset_at: Some(_),
                    ..
                }
            )),
            _ => assert!(err.to_string().contains("git servers are busy")),
        }
    }
}

#[tokio::test]
async fn the_token_stays_on_the_origin_of_the_api() {
    let api = MockServer::start().await;
    let web = MockServer::start().await;
    let other = MockServer::start().await;
    let opts = opts().with_base_url(format!("{}/api/v1", api.uri()));
    let repo = open_url(&format!("{}/@TanStack/ai", web.uri()), opts).unwrap();

    // Git and raw files are read from the web origin, here another one than the API's.
    get(&api, REPO, repo_json()).await;
    get(&api, &format!("{REPO}/ci/rules"), json!([])).await;
    Mock::given(path("/@TanStack/ai.git/info/refs"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(advertisement()))
        .mount(&web)
        .await;
    repo.list_branches().await.unwrap();

    // An artifact that redirects to object storage.
    Mock::given(path(format!("{REPO}/artifacts/a")))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", format!("{}/blob", other.uri())),
        )
        .mount(&api)
        .await;
    Mock::given(path("/blob"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"zip"))
        .mount(&other)
        .await;
    assert_eq!(repo.download_workflow_artifact("a").await.unwrap(), b"zip");

    for server in [&web, &other] {
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert!(!requests[0].headers.contains_key("authorization"));
    }
    assert!(
        repo.request_json("GET", "https://example.com/x", None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn request_json_returns_the_raw_answer() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{REPO}/pulls/7"),
        pull(7, json!({ "moderation": "screening" })),
    )
    .await;
    let raw = repo(&server)
        .request_json("GET", "/repos/TanStack/ai/pulls/7", None)
        .await
        .unwrap();
    assert_eq!(raw["moderation"], "screening");
}

#[tokio::test]
async fn unsupported_features_say_so() {
    let server = MockServer::start().await;
    let repo = repo(&server);
    let caps = repo.capabilities();
    assert!(caps.workflows && caps.releases && caps.review_comments);
    assert!(caps.code_search && caps.commit_search && !caps.languages);
    let errors = [
        repo.get_languages().await.err(),
        repo.get_contributors(&ListContributorsOpts::default())
            .await
            .err(),
        repo.compare_branches("a", "b").await.err(),
    ];
    for error in errors {
        assert!(matches!(
            error,
            Some(Error::NotSupported {
                forge: ForgeKind::TanStackSource,
                ..
            })
        ));
    }
    assert!(repo.get_rate_limit().await.unwrap().is_none());
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[cfg(feature = "diff")]
#[tokio::test]
async fn opens_a_pull_request_from_a_diff() {
    let server = MockServer::start().await;
    mount_push(
        &server,
        "refs/heads/fix",
        json!({ "ref": "refs/heads/fix", "ok": true }),
    )
    .await;
    get(&server, REPO, repo_json()).await;
    get(&server, &format!("{REPO}/ci/rules"), json!([])).await;
    get(
        &server,
        &format!("{REPO}/commits"),
        json!([commit(SHA, 1, &[])]),
    )
    .await;
    let route = format!("{REPO}/contents/hello.txt");
    get(
        &server,
        &route,
        json!({ "sha": SHA, "size": 6, "binary": false, "truncated": false, "content": "hello\n" }),
    )
    .await;
    Mock::given(method("PUT"))
        .and(path(route.clone()))
        .respond_with(ok(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{REPO}/pulls")))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "number": 3 })))
        .mount(&server)
        .await;
    get(&server, &format!("{REPO}/pulls/3"), pull(3, json!({}))).await;

    let pr = repo(&server)
        .create_pull_request_from_diff(&crate::CreatePullRequestFromDiff {
            title: "T".into(),
            body: "B".into(),
            base_branch: "main".into(),
            diff: "diff --git a/hello.txt b/hello.txt\n--- a/hello.txt\n+++ b/hello.txt\n@@ -1 +1 @@\n-hello\n+bye\n".into(),
            head_branch: Some("fix".into()),
            draft: false,
        })
        .await
        .unwrap();
    assert_eq!(pr.number, 3);
    assert_eq!(
        bodies(&server, "PUT", &route).await,
        [json!({
            "message": "Update hello.txt",
            "content": "YnllCg==",
            "branch": "fix",
            "sha": "ce013625030ba8dba906f756967f9e9ca394464a"
        })]
    );
}
