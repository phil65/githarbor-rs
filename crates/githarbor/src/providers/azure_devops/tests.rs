//! Bodies follow the REST 7.1 documentation samples and anonymous responses of public projects
//! (`powershell/PowerShell`, `mssonic/build`), shortened to the relevant fields.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::{
    body_json, body_partial_json, body_string_contains, header, method, path, query_param,
    query_param_is_missing,
};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

use super::types::{AzWorkItemType, aggregate_status};
use super::{AzureDevOpsOwner, AzureDevOpsRepository, PollConfig};
use crate::{
    ClientOptions, CommitStatusState, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRepoRequest, DispatchWorkflow, Error, FileKind,
    ForgeKind, IssueState, IssueStateFilter, ListCommitsOpts, ListIssuesOpts, ListPullRequestsOpts,
    ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod, MergePullRequest, Owner, PullRequestState,
    PullRequestStateFilter, Repository, ReviewEvent, SearchCodeOpts, SearchCommitsOpts,
    SearchIssuesOpts, SubmitReview, UpdateIssue, UpdatePullRequest, parse_owner_url,
    parse_repo_url,
};

const PAT: &str = "secret-pat";
/// base64(":secret-pat")
const BASIC: &str = "Basic OnNlY3JldC1wYXQ=";
const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SHA_C: &str = "cccccccccccccccccccccccccccccccccccccccc";
const REPO_ID: &str = "cc34ec63-a94e-408c-b535-28738497e59b";
const PROJECT_ID: &str = "2972bb5c-f20c-4a60-8bd9-00ffe9987edc";
/// Encoded paths of `contoso/My Project` and its repository `web app`.
const PROJECT: &str = "/contoso/My%20Project/_apis";
const GIT: &str = "/contoso/My%20Project/_apis/git/repositories/web%20app";

fn opts(server: &MockServer) -> ClientOptions {
    ClientOptions::default()
        .with_base_url(server.uri())
        .with_token(PAT)
        .with_cli_credentials(false)
        .with_max_retries(0)
}

fn repo_with(opts: &ClientOptions) -> Repository {
    let url = "https://dev.azure.com/contoso/My%20Project/_git/web%20app";
    let provider = AzureDevOpsRepository::new(parse_repo_url(url, opts).unwrap(), opts)
        .unwrap()
        .with_poll_config(PollConfig {
            initial: Duration::from_millis(5),
            max: Duration::from_millis(10),
            timeout: Duration::from_millis(400),
        });
    Repository::new(Arc::new(provider))
}

async fn setup() -> (MockServer, Repository) {
    let server = MockServer::start().await;
    let repo = repo_with(&opts(&server));
    (server, repo)
}

fn list(value: Value) -> Value {
    json!({ "count": value.as_array().unwrap().len(), "value": value })
}

async fn get(server: &MockServer, at: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

fn sign_in() -> ResponseTemplate {
    ResponseTemplate::new(302).insert_header(
        "location",
        "https://spsprodcus4.vssps.visualstudio.com/_signin?realm=dev.azure.com&redirect=1",
    )
}

async fn needs_sign_in(server: &MockServer, at: &str) {
    Mock::given(path(at))
        .respond_with(sign_in())
        .mount(server)
        .await;
}

fn repository() -> Value {
    json!({
        "id": REPO_ID,
        "name": "web app",
        "project": {
            "id": PROJECT_ID, "name": "My Project", "description": "Contoso web",
            "state": "wellFormed", "visibility": "private"
        },
        "defaultBranch": "refs/heads/main",
        "size": 742,
        "remoteUrl": "https://contoso@dev.azure.com/contoso/My%20Project/_git/web%20app",
        "webUrl": "https://dev.azure.com/contoso/My%20Project/_git/web%20app",
        "isDisabled": false
    })
}

fn identity(name: &str) -> Value {
    json!({
        "displayName": name,
        "id": "d6245f20-2af8-44f4-9451-8107cb2767db",
        "uniqueName": format!("{}@contoso.com", name.to_lowercase()),
        "imageUrl": null,
        "_links": { "avatar": { "href": "https://dev.azure.com/contoso/_apis/GraphProfile/a" } }
    })
}

async fn mount_ref(server: &MockServer, filter: &str, sha: &str) {
    Mock::given(method("GET"))
        .and(path(format!("{GIT}/refs")))
        .and(query_param("filter", filter))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(json!([
            { "name": format!("refs/{filter}"), "objectId": sha },
            { "name": format!("refs/{filter}-2"), "objectId": SHA_C }
        ]))))
        .mount(server)
        .await;
}

fn pull(number: u64) -> Value {
    json!({
        "repository": { "id": REPO_ID, "name": "web app", "project": { "id": PROJECT_ID, "name": "My Project" } },
        "pullRequestId": number,
        "status": "active",
        "createdBy": identity("Alice"),
        "creationDate": "2026-05-07T23:36:32.2461649Z",
        "title": "Add feature",
        "description": "Body",
        "sourceRefName": "refs/heads/feature/x",
        "targetRefName": "refs/heads/main",
        "mergeStatus": "succeeded",
        "isDraft": false,
        "lastMergeSourceCommit": { "commitId": SHA_B },
        "lastMergeTargetCommit": { "commitId": SHA_A },
        "reviewers": [],
        "supportsIterations": true
    })
}

fn with(mut base: Value, extra: Value) -> Value {
    for (key, value) in extra.as_object().unwrap() {
        base[key] = value.clone();
    }
    base
}

#[tokio::test]
async fn pat_is_basic_and_entra_token_is_bearer() {
    let server = MockServer::start().await;
    let jwt = "eyJhbGciOiJub25lIn0.e30.c2ln";
    for (token, expected) in [(PAT, BASIC.to_string()), (jwt, format!("Bearer {jwt}"))] {
        server.reset().await;
        Mock::given(method("GET"))
            .and(path(GIT))
            .and(query_param("api-version", "7.1"))
            .and(header("authorization", expected.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(repository()))
            .expect(1)
            .mount(&server)
            .await;
        let repo = repo_with(&opts(&server).with_token(token));
        let info = repo.get_info().await.unwrap();
        assert_eq!(info.owner, "contoso/My Project");
        assert_eq!(info.name, "web app");
        assert_eq!(info.full_name, "contoso/My Project/web app");
        assert_eq!(info.default_branch, "main");
        assert!(info.private && !info.fork && !info.archived);
        assert_eq!(
            info.html_url,
            "https://dev.azure.com/contoso/My%20Project/_git/web%20app"
        );
        server.verify().await;
    }

    let owner = repo_with(&opts(&server)).get_owner_user().await;
    // The last mock only accepts the bearer token.
    assert!(matches!(owner, Err(Error::NotFound(_))));
}

#[tokio::test]
async fn sign_in_pages_are_auth_errors() {
    let (server, repo) = setup().await;
    needs_sign_in(&server, GIT).await;
    Mock::given(path(format!("{GIT}/pullRequests/1/threads")))
        .respond_with(
            ResponseTemplate::new(203)
                .set_body_raw("<html>Sign In</html>", "text/html; charset=utf-8"),
        )
        .mount(&server)
        .await;
    needs_sign_in(&server, &format!("{PROJECT}/wit/workitems/$Issue")).await;
    get(
        &server,
        &format!("{PROJECT}/wit/workitemtypes"),
        work_item_types(),
    )
    .await;

    let err = repo.get_info().await.unwrap_err();
    assert!(matches!(err, Error::Auth(_)), "{err:?}");
    assert!(!err.to_string().contains(PAT));
    let err = repo.list_pr_comments(1).await.unwrap_err();
    assert!(matches!(err, Error::Auth(_)), "{err:?}");
    let err = repo.add_pr_comment(1, "x").await.unwrap_err();
    assert!(matches!(err, Error::Auth(_)), "{err:?}");
    // Raw-body request (JSON patch).
    let err = repo.create_issue(&CreateIssue::new("t", "")).await;
    assert!(matches!(err, Err(Error::Auth(_))), "{err:?}");
}

#[tokio::test]
async fn branches_page_by_token_and_know_their_policies() {
    let (server, repo) = setup().await;
    get(&server, GIT, repository()).await;
    let refs = format!("{GIT}/refs");
    Mock::given(path(&refs))
        .and(query_param("filter", "heads/"))
        .and(query_param_is_missing("continuationToken"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-ms-continuationtoken", "refs/heads/main")
                .set_body_json(list(json!([
                    { "name": "refs/heads/a", "objectId": SHA_A, "isLocked": true },
                    { "name": "refs/heads/feature/x", "objectId": SHA_B }
                ]))),
        )
        .mount(&server)
        .await;
    Mock::given(path(&refs))
        .and(query_param("continuationToken", "refs/heads/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(json!([
            { "name": "refs/heads/main", "objectId": SHA_C },
            { "name": "refs/heads/releases/1", "objectId": SHA_C },
            { "name": "refs/heads/releases-old", "objectId": SHA_C }
        ]))))
        .mount(&server)
        .await;
    let policy = |blocking: bool, scope: Value| {
        json!({ "isEnabled": true, "isBlocking": blocking, "isDeleted": false,
                "type": { "id": "x" }, "settings": { "scope": [scope] } })
    };
    Mock::given(path(format!("{PROJECT}/git/policy/configurations")))
        .and(query_param("repositoryId", REPO_ID))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(json!([
            policy(true, json!({ "matchKind": "DefaultBranch", "repositoryId": null })),
            policy(true, json!({ "matchKind": "Prefix", "refName": "refs/heads/releases/", "repositoryId": REPO_ID })),
            policy(false, json!({ "matchKind": "Exact", "refName": "refs/heads/feature/x", "repositoryId": REPO_ID })),
            policy(true, json!({ "repositoryId": REPO_ID }))
        ]))))
        .mount(&server)
        .await;

    let branches = repo.list_branches().await.unwrap();
    let seen: Vec<_> = branches
        .iter()
        .map(|b| (b.name.as_str(), b.default, b.protected))
        .collect();
    assert_eq!(
        seen,
        [
            ("a", false, true),
            ("feature/x", false, false),
            ("main", true, true),
            ("releases/1", false, true),
            ("releases-old", false, false),
        ]
    );

    mount_ref(&server, "heads/main", SHA_A).await;
    Mock::given(path(format!("{GIT}/stats/branches")))
        .and(query_param("name", "main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "main", "aheadCount": 0, "behindCount": 0,
            "commit": { "commitId": SHA_A, "comment": "Fix",
                        "author": { "name": "Bob", "email": null, "date": "2026-07-30T17:10:34Z" },
                        "committer": { "name": "Bob", "email": null, "date": "2026-07-30T17:10:34Z" } }
        })))
        .mount(&server)
        .await;
    let main = repo.get_branch("main").await.unwrap();
    assert!(main.default && main.protected);
    assert_eq!(main.last_commit_author.unwrap().username, "Bob");
    // `filter` is a prefix match: `heads/mai` must not find `main`.
    Mock::given(path(&refs))
        .and(query_param("filter", "heads/mai"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(
            json!([{ "name": "refs/heads/main", "objectId": SHA_A }]),
        )))
        .mount(&server)
        .await;
    Mock::given(path(format!("{GIT}/stats/branches")))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    assert!(matches!(
        repo.get_branch("mai").await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn rejected_ref_updates_are_errors() {
    let (server, repo) = setup().await;
    Mock::given(method("POST"))
        .and(path(format!("{GIT}/refs")))
        .and(body_json(json!([{
            "name": "refs/heads/new",
            "oldObjectId": "0000000000000000000000000000000000000000",
            "newObjectId": SHA_A
        }])))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(json!([
            { "name": "refs/heads/new", "success": false, "updateStatus": "staleOldObjectId" }
        ]))))
        .mount(&server)
        .await;
    let err = repo.create_branch("new", SHA_A).await.unwrap_err();
    assert!(err.to_string().contains("staleOldObjectId"), "{err}");
}

#[tokio::test]
async fn tags_are_peeled_and_annotated() {
    let (server, repo) = setup().await;
    Mock::given(path(format!("{GIT}/refs")))
        .and(query_param("peelTags", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(json!([
            { "name": "refs/tags/v1", "objectId": SHA_C, "peeledObjectId": SHA_A },
            { "name": "refs/tags/v2", "objectId": SHA_B }
        ]))))
        .mount(&server)
        .await;
    // The documented date has no offset.
    get(
        &server,
        &format!("{GIT}/annotatedtags/{SHA_C}"),
        json!({ "name": "v1", "objectId": SHA_C, "message": "First beta release\n",
                "taggedObject": { "objectId": SHA_A, "objectType": "commit" },
                "taggedBy": { "name": "Norman Paulk", "email": "n@contoso.com", "date": "2017-06-22T04:28:23" } }),
    )
    .await;
    let tags = repo.list_tags().await.unwrap();
    assert_eq!(tags[0].sha, SHA_A);
    assert_eq!(tags[1].sha, SHA_B);
    let v1 = repo.get_tag("v1").await.unwrap();
    assert_eq!(v1.message.as_deref(), Some("First beta release"));
    assert_eq!(
        v1.created_at.unwrap().to_rfc3339(),
        "2017-06-22T04:28:23+00:00"
    );
    assert_eq!(v1.author.unwrap().email.as_deref(), Some("n@contoso.com"));
}

#[tokio::test]
async fn commit_lists_page_and_complete_cut_messages() {
    let (server, repo) = setup().await;
    let commits = format!("{GIT}/commits");
    let commit = |i: usize, cut: bool| {
        let mut c = json!({ "commitId": format!("{i:040x}"), "comment": format!("c{i}"),
            "author": { "name": "A", "email": null, "date": "2026-01-01T00:00:00Z" }, "changeCounts": { "Edit": 1 } });
        if cut {
            c["commentTruncated"] = json!(true);
        }
        c
    };
    let first: Vec<Value> = (0..100).map(|i| commit(i, i == 1)).collect();
    for (skip, page) in [("0", json!(first)), ("100", json!([commit(100, false)]))] {
        Mock::given(path(&commits))
            .and(query_param("searchCriteria.$skip", skip))
            .and(query_param("searchCriteria.$top", "100"))
            .and(query_param("searchCriteria.itemPath", "/src/a b.rs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(list(page)))
            .mount(&server)
            .await;
    }
    get(
        &server,
        &format!("{commits}/{:040x}", 1),
        json!({ "commitId": format!("{:040x}", 1), "comment": "c1\n\nlong text", "parents": [SHA_A] }),
    )
    .await;
    let found = repo
        .list_commits(&ListCommitsOpts {
            path: Some("src/a b.rs".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(found.len(), 101);
    assert_eq!(found[0].message, "c0");
    assert_eq!(found[1].message, "c1\n\nlong text");
    assert_eq!(found[1].parents, [SHA_A]);
    assert_eq!(found[100].message, "c100");

    Mock::given(path(format!("{commits}/{SHA_B}")))
        .and(query_param("changeCount", "1000000"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "commitId": SHA_B, "comment": "Move", "parents": [SHA_A],
            "author": null, "committer": { "name": null, "email": null, "date": null },
            "changes": [
                { "item": { "gitObjectType": "tree", "path": "/src", "isFolder": true }, "changeType": "edit" },
                { "item": { "gitObjectType": "blob", "path": "/src/new.rs" }, "sourceServerItem": "/src/old.rs", "changeType": "edit, rename" },
                { "item": { "gitObjectType": "blob", "path": "/src/old.rs" }, "changeType": "delete, sourceRename" }
            ]
        })))
        .mount(&server)
        .await;
    let one = repo.get_commit(SHA_B).await.unwrap();
    assert_eq!(one.files_changed, ["src/new.rs"]);
    assert!(one.author.is_none() && one.committer.is_none());
}

/// Changes of `SHA_A...SHA_B` on two pages, and the blobs they need (each read exactly once).
async fn mount_diff(server: &MockServer) {
    let blob = |n: u8| format!("{n:040x}");
    let item = |p: &str, old: Option<u8>, new: Option<u8>, kind: &str| {
        json!({ "item": {
            "path": p, "gitObjectType": "blob",
            "objectId": new.map(blob).unwrap_or_default(),
            "originalObjectId": old.map(blob),
        }, "changeType": kind })
    };
    let pages = [
        (
            "0",
            false,
            json!([
                { "item": { "path": "/src", "gitObjectType": "tree", "isFolder": true }, "changeType": "edit" },
                item("/src/a.rs", Some(1), Some(2), "edit"),
                with(item("/src/new name.rs", Some(3), Some(3), "rename"), json!({ "sourceServerItem": "/src/old.rs" })),
                item("/src/old.rs", Some(3), None, "delete, sourceRename")
            ]),
        ),
        (
            "4",
            true,
            json!([
                item("/added.txt", None, Some(4), "add"),
                item("/gone.txt", Some(5), None, "delete"),
                item("/logo.png", Some(6), Some(7), "edit")
            ]),
        ),
    ];
    for (skip, last, changes) in pages {
        Mock::given(path(format!("{GIT}/diffs/commits")))
            .and(query_param("$skip", skip))
            .and(query_param("baseVersion", SHA_A))
            .and(query_param("targetVersion", SHA_B))
            .and(query_param("diffCommonCommit", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "allChangesIncluded": last, "changes": changes, "aheadCount": 2, "behindCount": 1
            })))
            .mount(server)
            .await;
    }
    for (id, bytes) in [
        (1, &b"one\ntwo\n"[..]),
        (2, b"one\n2\n"),
        (4, b"new\n"),
        (5, b"bye\n"),
        (6, b"\0png1"),
        (7, b"\0png2"),
    ] {
        Mock::given(path(format!("{GIT}/blobs/{}", blob(id))))
            .and(query_param("$format", "octetStream"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(bytes, "application/octet-stream"),
            )
            .expect(1)
            .mount(server)
            .await;
    }
}

#[tokio::test]
async fn pull_request_diff_is_built_from_blobs_once() {
    let (server, repo) = setup().await;
    mount_diff(&server).await;
    get(&server, &format!("{GIT}/pullRequests/7"), pull(7)).await;

    let (files, diff) = tokio::join!(repo.list_pr_files(7), repo.get_pr_diff(7));
    let files = files.unwrap();
    let summary: Vec<_> = files
        .iter()
        .map(|f| {
            (
                f.path.as_str(),
                f.status.as_str(),
                f.additions,
                f.deletions,
                f.patch.is_some(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("src/a.rs", "modified", 1, 1, true),
            ("src/new name.rs", "renamed", 0, 0, false),
            ("added.txt", "added", 1, 0, true),
            ("gone.txt", "removed", 0, 1, true),
            ("logo.png", "modified", 0, 0, false),
        ]
    );
    let diff = diff.unwrap();
    assert!(
        diff.starts_with(
            "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n"
        ),
        "{diff}"
    );
    assert!(diff.contains("rename from src/old.rs\nrename to src/new name.rs\n"));
    assert!(diff.contains("Binary files a/logo.png and b/logo.png differ\n"));
    server.verify().await;

    // Not computed yet: an error, not an empty diff.
    get(
        &server,
        &format!("{GIT}/pullRequests/8"),
        with(pull(8), json!({ "lastMergeSourceCommit": null })),
    )
    .await;
    assert!(repo.get_pr_diff(8).await.is_err());
}

#[tokio::test]
async fn compare_uses_the_merge_base() {
    let (server, repo) = setup().await;
    mount_diff(&server).await;
    mount_ref(&server, "heads/main", SHA_A).await;
    mount_ref(&server, "heads/feature/x", SHA_B).await;
    Mock::given(path(format!("{GIT}/commits")))
        .and(query_param("searchCriteria.itemVersion.version", SHA_A))
        .and(query_param("searchCriteria.compareVersion.version", SHA_B))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(list(json!([{ "commitId": SHA_B, "comment": "x" }]))),
        )
        .mount(&server)
        .await;
    let cmp = repo.compare_branches("main", "feature/x").await.unwrap();
    assert_eq!((cmp.ahead_by, cmp.behind_by), (Some(2), Some(1)));
    assert_eq!((cmp.total_additions, cmp.total_deletions), (2, 2));
    assert_eq!(cmp.commits.len(), 1);
}

#[tokio::test]
async fn files_and_trees() {
    let (server, repo) = setup().await;
    mount_ref(&server, "heads/main", SHA_A).await;
    let items = format!("{GIT}/items");
    Mock::given(path(&items))
        .and(query_param("path", "/docs/a#b.md"))
        .and(query_param("$format", "json"))
        .and(query_param("versionDescriptor.versionType", "branch"))
        .and(query_param("versionDescriptor.version", "main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "objectId": SHA_C, "gitObjectType": "blob", "path": "/docs/a#b.md" }),
        ))
        .mount(&server)
        .await;
    Mock::given(path(format!("{GIT}/blobs/{SHA_C}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(&b"\xff\x00raw"[..], "application/octet-stream"),
        )
        .mount(&server)
        .await;
    let file = repo.get_file("docs/a#b.md", Some("main")).await.unwrap();
    assert_eq!(file.bytes, b"\xff\x00raw");
    assert_eq!(file.sha.as_deref(), Some(SHA_C));

    Mock::given(path(&items))
        .and(query_param("path", "/docs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "objectId": SHA_C, "gitObjectType": "tree", "path": "/docs", "isFolder": true }),
        ))
        .mount(&server)
        .await;
    assert!(matches!(
        repo.get_file("docs", None).await,
        Err(Error::Validation(_))
    ));

    Mock::given(path(&items))
        .and(query_param("scopePath", "/docs"))
        .and(query_param("recursionLevel", "oneLevel"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(json!([
            { "objectId": SHA_A, "gitObjectType": "tree", "path": "/docs", "isFolder": true },
            { "objectId": SHA_A, "gitObjectType": "tree", "path": "/docs/img", "isFolder": true },
            { "objectId": SHA_A, "gitObjectType": "blob", "path": "/docs/l", "isSymLink": true },
            { "objectId": SHA_A, "gitObjectType": "commit", "path": "/docs/sub", "isFolder": true },
            { "objectId": SHA_A, "gitObjectType": "blob", "path": "/docs/x.md" }
        ]))))
        .mount(&server)
        .await;
    let tree = repo.list_tree("docs", None, false).await.unwrap();
    let kinds: Vec<_> = tree.iter().map(|e| (e.name.as_str(), e.kind)).collect();
    assert_eq!(
        kinds,
        [
            ("img", FileKind::Dir),
            ("l", FileKind::Symlink),
            ("sub", FileKind::Submodule),
            ("x.md", FileKind::File)
        ]
    );
}

// --- Checks --------------------------------------------------------------------------------

async fn mount_statuses(server: &MockServer, statuses: Value) {
    Mock::given(path(format!("{GIT}/commits/{SHA_B}/statuses")))
        .and(query_param("latestOnly", "true"))
        .and(query_param("skip", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(statuses)))
        .mount(server)
        .await;
}

fn status(id: u64, state: &str, name: &str) -> Value {
    json!({ "id": id, "state": state, "description": "d", "context": { "name": name, "genre": "ci" },
            "creationDate": "2026-12-12T23:16:06.267Z", "targetUrl": format!("vstfs:///Build/Build/{id}") })
}

async fn mount_active_pulls(server: &MockServer, pulls: Value) {
    Mock::given(path(format!("{GIT}/pullrequests")))
        .and(query_param("searchCriteria.status", "active"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(pulls)))
        .mount(server)
        .await;
}

#[tokio::test]
async fn commit_status_reads_every_page() {
    let (server, repo) = setup().await;
    let first: Vec<Value> = (0..100)
        .map(|i| status(i, "succeeded", &format!("c{i}")))
        .collect();
    mount_statuses(&server, json!(first)).await;
    Mock::given(path(format!("{GIT}/commits/{SHA_B}/statuses")))
        .and(query_param("skip", "100"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(list(json!([status(500, "failed", "late")]))),
        )
        .mount(&server)
        .await;
    mount_active_pulls(&server, json!([])).await;
    let result = repo.get_commit_status(SHA_B).await.unwrap();
    assert_eq!(result.checks.len(), 101);
    assert_eq!(result.state, CommitStatusState::Failure);
    assert_eq!(
        result.checks[100].target_url.as_deref(),
        Some("https://dev.azure.com/contoso/My%20Project/_build/results?buildId=500")
    );
    assert_eq!(result.checks[100].context, "ci/late");
}

#[tokio::test]
async fn unknown_and_missing_states_are_never_green() {
    let (server, repo) = setup().await;
    mount_statuses(
        &server,
        json!([
            status(1, "succeeded", "a"),
            status(2, "partiallySucceeded", "b"),
            status(3, "notApplicable", "c"),
            { "id": 4, "state": "succeeded" }
        ]),
    )
    .await;
    mount_active_pulls(&server, json!([])).await;
    let result = repo.get_commit_status(SHA_B).await.unwrap();
    assert_eq!(result.checks.len(), 3);
    assert_eq!(result.state, CommitStatusState::Unknown);
    assert_eq!(aggregate_status(&[]), CommitStatusState::Unknown);
}

fn evaluation(kind: &str, status: &str, name: &str, extra: Value) -> Value {
    with(
        json!({
            "configuration": { "type": { "id": kind, "displayName": "Build" }, "isEnabled": true, "isBlocking": true,
                               "settings": { "displayName": name } },
            "status": status,
            "context": { "buildId": 77 }
        }),
        extra,
    )
}

const BUILD: &str = "0609b952-1397-4640-95ec-e00a01b2c241";
const STATUS: &str = "cbdc66da-9728-4af8-aada-9a5a32e4a226";
const REVIEWERS: &str = "fa4e907d-c16b-4a4c-9dfa-4906e5d171dd";

#[tokio::test]
async fn pull_request_policies_and_statuses_are_checks() {
    let (server, repo) = setup().await;
    get(&server, GIT, repository()).await;
    mount_ref(&server, "heads/feature/x", SHA_B).await;
    mount_statuses(&server, json!([])).await;
    // The fork's pull request has the same branch name, but another head.
    let fork = with(
        pull(8),
        json!({ "forkSource": { "name": "refs/heads/feature/x", "repository": null },
                "lastMergeSourceCommit": { "commitId": SHA_C } }),
    );
    Mock::given(path(format!("{GIT}/pullrequests")))
        .and(query_param(
            "searchCriteria.sourceRefName",
            "refs/heads/feature/x",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(json!([pull(7), fork]))))
        .mount(&server)
        .await;
    let evaluations = format!("{PROJECT}/policy/evaluations");
    let filler: Vec<Value> = (0..98)
        .map(|_| evaluation(REVIEWERS, "queued", "Reviewers", json!({})))
        .chain([
            evaluation(BUILD, "approved", "PR build", json!({})),
            evaluation(BUILD, "notApplicable", "Other", json!({})),
        ])
        .collect();
    for (skip, page) in [
        ("0", json!(filler)),
        (
            "100",
            json!([evaluation(
                STATUS,
                "rejected",
                "",
                json!({ "configuration": {
                    "type": { "id": STATUS }, "isBlocking": true,
                    "settings": { "statusName": "lint", "statusGenre": "ci" }
                } })
            )]),
        ),
    ] {
        Mock::given(path(&evaluations))
            .and(query_param("$skip", skip))
            .and(query_param(
                "artifactId",
                format!("vstfs:///CodeReview/CodeReviewId/{PROJECT_ID}/7"),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(list(page)))
            .mount(&server)
            .await;
    }
    get(
        &server,
        &format!("{GIT}/pullRequests/7/statuses"),
        list(json!([
            with(status(1, "failed", "e2e"), json!({ "iterationId": 1 })),
            with(status(2, "pending", "e2e"), json!({ "iterationId": 2 })),
            with(status(3, "succeeded", "e2e"), json!({ "iterationId": 2 })),
            status(4, "succeeded", "cla")
        ])),
    )
    .await;
    get(
        &server,
        &format!("{GIT}/pullRequests/7/iterations"),
        list(json!([{ "id": 1 }, { "id": 2, "sourceRefCommit": { "commitId": SHA_B } }])),
    )
    .await;

    let result = repo.get_commit_status("feature/x").await.unwrap();
    assert_eq!(result.sha, SHA_B);
    let checks: Vec<_> = result
        .checks
        .iter()
        .map(|c| (c.context.as_str(), c.state))
        .collect();
    assert_eq!(
        checks,
        [
            ("policy/PR build", CommitStatusState::Success),
            ("policy/ci/lint", CommitStatusState::Failure),
            ("ci/e2e", CommitStatusState::Success),
            ("ci/cla", CommitStatusState::Success),
        ]
    );
    assert_eq!(result.state, CommitStatusState::Failure);
}

/// A push to a pull request a moment ago: the list still names the previous head.
#[tokio::test]
async fn a_commit_is_pending_before_its_pull_request_was_processed() {
    for (merge, recorded) in [
        ("queued", json!({ "commitId": SHA_C })),
        ("notSet", Value::Null),
        // Not even queued yet: only the branch tells.
        ("succeeded", json!({ "commitId": SHA_C })),
    ] {
        let (server, repo) = setup().await;
        get(&server, GIT, repository()).await;
        mount_statuses(&server, json!([status(1, "succeeded", "a")])).await;
        let stale = json!({ "mergeStatus": merge, "lastMergeSourceCommit": recorded });
        mount_active_pulls(&server, json!([with(pull(7), stale)])).await;
        Mock::given(path(format!("{GIT}/refs")))
            .and(query_param("filter", "heads/"))
            .and(query_param("$top", "1000"))
            .respond_with(ResponseTemplate::new(200).set_body_json(list(json!([
                { "name": "refs/heads/feature/x", "objectId": SHA_B },
                { "name": "refs/heads/main", "objectId": SHA_A }
            ]))))
            .expect(1)
            .mount(&server)
            .await;
        // The previous head failed: not the answer for this one. The last status is about the pull
        // request as a whole.
        Mock::given(path(format!("{PROJECT}/policy/evaluations")))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(list(json!([evaluation(
                    BUILD,
                    "rejected",
                    "PR build",
                    json!({})
                )]))),
            )
            .expect(0)
            .mount(&server)
            .await;
        let old = with(status(1, "failed", "e2e"), json!({ "iterationId": 1 }));
        let statuses = format!("{GIT}/pullRequests/7/statuses");
        let posted = json!([old, status(2, "succeeded", "cla")]);
        get(&server, &statuses, list(posted)).await;
        get(
            &server,
            &format!("{GIT}/pullRequests/7/iterations"),
            list(json!([{ "id": 1, "sourceRefCommit": { "commitId": SHA_C } }])),
        )
        .await;
        let result = repo.get_commit_status(SHA_B).await.unwrap();
        let contexts: Vec<_> = result.checks.iter().map(|c| c.context.as_str()).collect();
        assert_eq!(contexts, ["ci/a", "pull request #7 merge", "ci/cla"]);
        assert_eq!(result.state, CommitStatusState::Pending, "{merge}");
        server.verify().await;
    }
}

#[tokio::test]
async fn left_out_iteration_statuses_keep_a_commit_pending() {
    let (server, repo) = setup().await;
    get(&server, GIT, repository()).await;
    mount_statuses(&server, json!([status(1, "succeeded", "a")])).await;
    mount_active_pulls(&server, json!([pull(7)])).await;
    let approved = evaluation(BUILD, "approved", "PR build", json!({}));
    let evaluations = format!("{PROJECT}/policy/evaluations");
    get(&server, &evaluations, list(json!([approved]))).await;
    let old = with(status(1, "failed", "e2e"), json!({ "iterationId": 1 }));
    let statuses = format!("{GIT}/pullRequests/7/statuses");
    get(&server, &statuses, list(json!([old]))).await;
    let iterations = format!("{GIT}/pullRequests/7/iterations");
    let first = json!([{ "id": 1, "sourceRefCommit": { "commitId": SHA_C } }]);
    get(&server, &iterations, list(first)).await;
    let result = repo.get_commit_status(SHA_B).await.unwrap();
    assert_eq!(result.state, CommitStatusState::Pending);
    assert_eq!(result.checks[1].context, "pull request #7 merge");
    assert_eq!(result.checks[2].context, "policy/PR build");
}

#[tokio::test]
async fn a_forks_new_head_comes_from_its_iterations() {
    let fork = with(
        pull(8),
        json!({ "forkSource": { "repository": null }, "mergeStatus": "queued",
                "lastMergeSourceCommit": { "commitId": SHA_C } }),
    );
    let iterations = format!("{GIT}/pullRequests/8/iterations");
    let (server, repo) = setup().await;
    get(&server, GIT, repository()).await;
    mount_statuses(&server, json!([status(1, "succeeded", "a")])).await;
    mount_active_pulls(&server, json!([fork])).await;
    get(
        &server,
        &iterations,
        list(json!([
            { "id": 2, "sourceRefCommit": { "commitId": SHA_B } },
            { "id": 1, "sourceRefCommit": { "commitId": SHA_C } }
        ])),
    )
    .await;
    // The policies still belong to the previous head, the status of iteration 2 to this one.
    let statuses = format!("{GIT}/pullRequests/8/statuses");
    let posted = json!([
        with(status(1, "succeeded", "e2e"), json!({ "iterationId": 1 })),
        with(status(2, "failed", "lint"), json!({ "iterationId": 2 }))
    ]);
    get(&server, &statuses, list(posted)).await;
    let result = repo.get_commit_status(SHA_B).await.unwrap();
    let contexts: Vec<_> = result.checks.iter().map(|c| c.context.as_str()).collect();
    assert_eq!(contexts, ["ci/a", "pull request #8 merge", "ci/lint"]);
    assert_eq!(result.state, CommitStatusState::Failure);

    let (server, repo) = setup().await;
    mount_statuses(&server, json!([status(1, "succeeded", "a")])).await;
    mount_active_pulls(&server, json!([fork])).await;
    needs_sign_in(&server, &iterations).await;
    let result = repo.get_commit_status(SHA_B).await.unwrap();
    assert_eq!(result.state, CommitStatusState::Unknown);
    assert_eq!(result.checks[1].context, "pull request #8 head");
}

#[tokio::test]
async fn unreadable_pull_request_checks_are_reported() {
    let (server, repo) = setup().await;
    get(&server, GIT, repository()).await;
    mount_statuses(&server, json!([status(1, "succeeded", "a")])).await;
    mount_active_pulls(
        &server,
        json!([
            pull(7),
            with(
                pull(9),
                json!({ "lastMergeSourceCommit": { "commitId": SHA_C } })
            )
        ]),
    )
    .await;
    // No branch is at this commit any more, so #9 is not about it.
    get(&server, &format!("{GIT}/refs"), list(json!([]))).await;
    needs_sign_in(&server, &format!("{PROJECT}/policy/evaluations")).await;
    needs_sign_in(&server, &format!("{GIT}/pullRequests/7/statuses")).await;
    let result = repo.get_commit_status(SHA_B).await.unwrap();
    assert_eq!(result.checks.len(), 3);
    assert_eq!(result.state, CommitStatusState::Unknown);
    assert_eq!(result.checks[1].context, "pull request #7 policies");
}

#[test]
fn queued_policies() {
    let check = |status: &str, extra: Value, draft: bool| {
        let raw: super::types::AzPolicyEvaluation =
            serde_json::from_value(evaluation(BUILD, status, "b", extra)).unwrap();
        raw.into_check("p", draft)
            .map(|c| (c.state, c.description.is_some()))
    };
    let pending = Some((CommitStatusState::Pending, false));
    assert_eq!(check("running", json!({}), false), pending);
    assert_eq!(check("queued", json!({}), false), pending);
    assert_eq!(
        check("queued", json!({ "context": { "isExpired": true } }), false),
        Some((CommitStatusState::Pending, true))
    );
    // Held back on a draft: a required build is missing, an optional one is not waited for.
    assert_eq!(
        check("queued", json!({ "context": null }), true),
        Some((CommitStatusState::Pending, true))
    );
    let optional = json!({ "context": null, "configuration": { "type": { "id": BUILD }, "isBlocking": false } });
    assert_eq!(check("queued", optional.clone(), true), None);
    assert_eq!(check("queued", optional, false), pending);
    assert_eq!(
        check("broken", json!({}), false),
        Some((CommitStatusState::Error, false))
    );
    assert_eq!(
        check("brandNew", json!({}), false),
        Some((CommitStatusState::Unknown, false))
    );
    let disabled = json!({ "configuration": { "type": { "id": BUILD }, "isEnabled": false } });
    assert_eq!(check("rejected", disabled, false), None);
}

// --- Pull requests -------------------------------------------------------------------------

#[tokio::test]
async fn pull_request_lists_filter_page_and_complete_descriptions() {
    let (server, repo) = setup().await;
    let cut = "é".repeat(400);
    let page: Vec<Value> = (0..100)
        .map(|i| {
            let state = if i % 2 == 0 { "active" } else { "abandoned" };
            with(pull(200 - i), json!({ "status": state }))
        })
        .collect();
    let last = json!([
        with(
            pull(50),
            json!({ "status": "completed", "description": cut, "closedDate": "2026-07-30T17:10:35.4643215Z",
                    "closedBy": identity("Bob"), "labels": [
                        { "id": "1", "name": "gardener", "active": true }, { "id": "2", "name": "old", "active": false }
                    ] })
        ),
        // Everything optional missing: deleted user, fork that is gone, empty description.
        { "pullRequestId": 49, "status": "abandoned", "title": null, "description": null, "createdBy": null,
          "isDraft": true, "sourceRefName": "refs/heads/x", "targetRefName": "refs/heads/main",
          "forkSource": { "name": "refs/heads/x" } }
    ]);
    for (skip, page) in [("0", json!(page)), ("100", last)] {
        Mock::given(path(format!("{GIT}/pullrequests")))
            .and(query_param("searchCriteria.status", "all"))
            .and(query_param("$skip", skip))
            .respond_with(ResponseTemplate::new(200).set_body_json(list(page)))
            .mount(&server)
            .await;
    }
    get(
        &server,
        &format!("{GIT}/pullRequests/50"),
        with(
            pull(50),
            json!({ "description": format!("{cut} and more") }),
        ),
    )
    .await;

    let pulls = repo
        .list_pull_requests(&ListPullRequestsOpts {
            state: PullRequestStateFilter::Closed,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(pulls.len(), 52);
    assert!(pulls.iter().all(|p| p.state != PullRequestState::Open));
    let merged = &pulls[50];
    assert_eq!(merged.state, PullRequestState::Merged);
    assert!(merged.body.ends_with(" and more"));
    assert_eq!(
        merged.merged_by.as_ref().unwrap().username,
        "bob@contoso.com"
    );
    assert!(merged.merged_at.is_some() && merged.mergeable.is_none());
    let labels: Vec<_> = merged.labels.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(labels, ["gardener"]);
    assert_eq!(merged.from_fork, Some(false));
    assert_eq!(
        merged.head_repo.as_deref(),
        Some("contoso/My Project/web app")
    );
    let odd = &pulls[51];
    assert!(odd.draft && odd.author.is_none() && odd.body.is_empty());
    assert_eq!(
        (odd.from_fork, odd.head_repo.as_deref()),
        (Some(true), None)
    );
    assert_eq!(odd.head_sha, None);
    assert!(odd.merged_at.is_none());
}

#[tokio::test]
async fn single_pull_request_has_labels_and_current_head() {
    let (server, repo) = setup().await;
    // Pushed to a moment ago: the trial merge has not seen the new head.
    get(
        &server,
        &format!("{GIT}/pullRequests/7"),
        with(
            pull(7),
            json!({ "mergeStatus": "queued", "forkSource": { "name": "refs/heads/feature/x",
                "repository": { "id": "f", "name": "web fork", "project": { "id": "p", "name": "Forks" } } } }),
        ),
    )
    .await;
    get(
        &server,
        &format!("{GIT}/pullRequests/7/iterations"),
        list(json!([
            { "id": 2, "sourceRefCommit": { "commitId": SHA_C } },
            { "id": 1, "sourceRefCommit": { "commitId": SHA_B } }
        ])),
    )
    .await;
    get(
        &server,
        &format!("{GIT}/pullRequests/7/labels"),
        list(json!([{ "id": "1", "name": "bug", "active": true }])),
    )
    .await;
    let pr = repo.get_pull_request(7).await.unwrap();
    assert_eq!(pr.head_sha.as_deref(), Some(SHA_C));
    assert_eq!(pr.labels[0].name, "bug");
    assert_eq!(pr.mergeable, None);
    assert_eq!(pr.from_fork, Some(true));
    assert_eq!(pr.head_repo.as_deref(), Some("contoso/Forks/web fork"));
    assert_eq!(pr.source_branch, "feature/x");
    assert_eq!(
        pr.url.as_deref(),
        Some("https://dev.azure.com/contoso/My%20Project/_git/web%20app/pullrequest/7")
    );

    // Anonymous: labels come from the list, the head stays the one of the last trial merge.
    get(
        &server,
        &format!("{GIT}/pullRequests/6"),
        with(pull(6), json!({ "mergeStatus": "conflicts" })),
    )
    .await;
    needs_sign_in(&server, &format!("{GIT}/pullRequests/6/labels")).await;
    Mock::given(path(format!("{GIT}/pullrequests")))
        .and(query_param(
            "searchCriteria.sourceRefName",
            "refs/heads/feature/x",
        ))
        .and(query_param(
            "searchCriteria.targetRefName",
            "refs/heads/main",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(list(json!([
            pull(7),
            with(pull(6), json!({ "labels": [{ "name": "seen" }] }))
        ]))))
        .mount(&server)
        .await;
    let pr = repo.get_pull_request(6).await.unwrap();
    assert_eq!(pr.labels[0].name, "seen");
    assert_eq!(pr.mergeable, Some(false));
    assert_eq!(pr.head_sha.as_deref(), Some(SHA_B));
}

#[tokio::test]
async fn create_and_update_pull_requests() {
    let (server, repo) = setup().await;
    Mock::given(method("POST"))
        .and(path(format!("{GIT}/pullrequests")))
        .and(body_json(json!({
            "sourceRefName": "refs/heads/feature/x", "targetRefName": "refs/heads/main",
            "title": "T", "description": "B", "isDraft": true
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull(7)))
        .expect(1)
        .mount(&server)
        .await;
    get(&server, &format!("{GIT}/pullRequests/7"), pull(7)).await;
    get(
        &server,
        &format!("{GIT}/pullRequests/7/labels"),
        list(json!([])),
    )
    .await;
    let created = repo
        .create_pull_request(&CreatePullRequest {
            title: "T".into(),
            body: "B".into(),
            head_branch: "feature/x".into(),
            base_branch: "main".into(),
            draft: true,
        })
        .await
        .unwrap();
    assert_eq!(created.number, 7);

    Mock::given(method("PATCH"))
        .and(path(format!("{GIT}/pullRequests/7")))
        .and(body_json(
            json!({ "title": "N", "status": "abandoned", "targetRefName": "refs/heads/dev" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull(7)))
        .expect(1)
        .mount(&server)
        .await;
    repo.update_pull_request(
        7,
        &UpdatePullRequest {
            title: Some("N".into()),
            state: Some(IssueState::Closed),
            base_branch: Some("dev".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    server.verify().await;
}

fn merged() -> Value {
    with(
        pull(7),
        json!({ "status": "completed", "closedDate": "2026-07-30T17:10:35.4643215Z" }),
    )
}

async fn mount_merge(server: &MockServer, before: Value, options: Value, answers: Vec<Value>) {
    let at = format!("{GIT}/pullRequests/7");
    Mock::given(method("GET"))
        .and(path(&at))
        .respond_with(ResponseTemplate::new(200).set_body_json(before))
        .up_to_n_times(1)
        .mount(server)
        .await;
    let mut answers = answers.into_iter();
    Mock::given(method("PATCH"))
        .and(path(&at))
        .and(body_json(json!({
            "status": "completed",
            "lastMergeSourceCommit": { "commitId": SHA_B },
            "completionOptions": options
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(answers.next().unwrap()))
        .expect(1)
        .mount(server)
        .await;
    let rest: Vec<Value> = answers.collect();
    let count = rest.len();
    for (i, answer) in rest.into_iter().enumerate() {
        let mock = Mock::given(method("GET"))
            .and(path(&at))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer));
        if i + 1 < count {
            mock.up_to_n_times(1).mount(server).await;
        } else {
            mock.mount(server).await;
        }
    }
}

#[tokio::test]
async fn merge_waits_for_the_completion() {
    let (server, repo) = setup().await;
    mount_merge(
        &server,
        pull(7),
        json!({ "mergeStrategy": "squash", "deleteSourceBranch": true, "mergeCommitMessage": "Title\n\nText" }),
        vec![
            pull(7),
            with(pull(7), json!({ "status": "completed", "mergeStatus": "notSet" })),
            with(pull(7), json!({ "status": "completed", "mergeStatus": "queued" })),
            // Not closed yet: `succeeded` is still the trial merge.
            with(pull(7), json!({ "status": "completed" })),
            merged(),
        ],
    )
    .await;
    repo.merge_pull_request(
        7,
        &MergePullRequest {
            method: MergeMethod::Squash,
            commit_title: Some("Title".into()),
            commit_message: Some("Text".into()),
            delete_branch: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    server.verify().await;
}

/// Right after a push, `lastMergeSourceCommit` is still the previous head, which must neither count
/// as the expected one nor be merged.
#[tokio::test]
async fn an_expected_head_is_compared_with_the_latest_push() {
    let (server, repo) = setup().await;
    let stale = with(
        pull(7),
        json!({ "mergeStatus": "queued", "lastMergeSourceCommit": { "commitId": SHA_A } }),
    );
    let options = json!({ "mergeStrategy": "noFastForward", "deleteSourceBranch": false });
    mount_merge(&server, stale.clone(), options, vec![merged()]).await;
    get(
        &server,
        &format!("{GIT}/pullRequests/7/iterations"),
        list(json!([
            { "id": 1, "sourceRefCommit": { "commitId": SHA_A } },
            { "id": 2, "sourceRefCommit": { "commitId": SHA_B } }
        ])),
    )
    .await;
    // The source branch is gone already: the last push is what there is.
    get(&server, &format!("{GIT}/refs"), list(json!([]))).await;
    let pinned = |sha: &str| MergePullRequest {
        expected_head_sha: Some(sha.into()),
        ..Default::default()
    };
    // The body of the mounted merge names `SHA_B`.
    repo.merge_pull_request(7, &pinned(&SHA_B[..8]))
        .await
        .unwrap();
    get(&server, &format!("{GIT}/pullRequests/7"), stale).await;
    assert!(matches!(
        repo.merge_pull_request(7, &pinned(SHA_A)).await,
        Err(Error::HeadMoved { actual: Some(head), .. }) if head == SHA_B
    ));
}

#[tokio::test]
async fn merge_keeps_a_forks_branch_and_reports_failures() {
    let delete = MergePullRequest {
        delete_branch: true,
        ..Default::default()
    };
    let fork = with(pull(7), json!({ "forkSource": { "repository": null } }));
    let options = json!({ "mergeStrategy": "noFastForward", "deleteSourceBranch": false });

    let (server, repo) = setup().await;
    mount_merge(&server, fork.clone(), options.clone(), vec![merged()]).await;
    repo.merge_pull_request(7, &delete).await.unwrap();

    let (server, repo) = setup().await;
    let conflict = with(
        pull(7),
        json!({ "mergeStatus": "conflicts", "mergeFailureMessage": "conflict in a.rs" }),
    );
    mount_merge(
        &server,
        fork.clone(),
        options.clone(),
        vec![pull(7), conflict],
    )
    .await;
    let err = repo.merge_pull_request(7, &delete).await.unwrap_err();
    assert!(err.to_string().contains("conflict in a.rs"), "{err}");

    // Accepted first, then the merge job fails.
    let (server, repo) = setup().await;
    let completed = |merge: &str| {
        with(
            pull(7),
            json!({ "status": "completed", "mergeStatus": merge }),
        )
    };
    let answers = vec![completed("notSet"), completed("rejectedByPolicy")];
    mount_merge(&server, fork.clone(), options.clone(), answers).await;
    let err = repo.merge_pull_request(7, &delete).await.unwrap_err();
    assert!(err.to_string().contains("rejectedByPolicy"), "{err}");

    // Never completes (a policy blocks it): bounded, and an error.
    let (server, repo) = setup().await;
    mount_merge(&server, fork, options, vec![pull(7), pull(7)]).await;
    let err = repo.merge_pull_request(7, &delete).await.unwrap_err();
    assert!(err.to_string().contains("not completed within"), "{err}");

    let (server, repo) = setup().await;
    get(
        &server,
        &format!("{GIT}/pullRequests/7"),
        with(pull(7), json!({ "status": "completed" })),
    )
    .await;
    let err = repo.merge_pull_request(7, &delete).await.unwrap_err();
    assert!(err.to_string().contains("already completed"), "{err}");
    let err = repo
        .merge_pull_request(
            7,
            &MergePullRequest {
                method: MergeMethod::Rebase,
                commit_title: Some("x".into()),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(err, Err(Error::NotSupported { .. })));
}

fn comment(id: u64, text: &str, extra: Value) -> Value {
    with(
        json!({ "id": id, "parentCommentId": 0, "author": identity("Alice"), "content": text,
                "publishedDate": "2016-11-01T16:30:50.083Z", "lastUpdatedDate": "2016-11-01T16:30:50.083Z",
                "lastContentUpdatedDate": "2016-11-01T16:30:50.083Z", "commentType": "text" }),
        extra,
    )
}

#[tokio::test]
async fn threads_comments_and_ids_round_trip() {
    let (server, repo) = setup().await;
    let threads = format!("{GIT}/pullRequests/22/threads");
    get(
        &server,
        &threads,
        list(json!([
            { "id": 140, "comments": [comment(1, "Alice voted 10", json!({ "commentType": "system" }))], "threadContext": null, "isDeleted": false },
            { "id": 147, "status": "active", "threadContext": null, "isDeleted": false,
              "comments": [comment(1, "General", json!({})), comment(2, "Re", json!({ "parentCommentId": 1, "author": null }))] },
            { "id": 148, "status": "fixed", "isDeleted": false,
              "comments": [comment(1, "Why?", json!({ "lastContentUpdatedDate": "2016-11-02T00:00:00Z" })),
                           { "id": 2, "isDeleted": true, "publishedDate": "2016-11-01T16:30:50.083Z", "commentType": "text" }],
              "threadContext": { "filePath": "/new feature.cpp", "rightFileStart": { "line": 5, "offset": 1 }, "rightFileEnd": { "line": 5, "offset": 13 } } },
            { "id": 149, "isDeleted": true, "comments": [comment(1, "gone", json!({}))] }
        ])),
    )
    .await;
    let comments = repo.list_pr_comments(22).await.unwrap();
    let seen: Vec<_> = comments
        .iter()
        .map(|c| (c.id.as_str(), c.body.as_str(), c.reply_to.as_deref()))
        .collect();
    assert_eq!(
        seen,
        [("147:1", "General", None), ("147:2", "Re", Some("147:1"))]
    );
    assert_eq!(comments[1].author.username, "");

    let found = repo.list_pr_review_threads(22).await.unwrap();
    assert_eq!(found.len(), 2);
    assert!(!found[0].is_resolved && found[0].path.is_none());
    assert!(found[1].is_resolved);
    assert_eq!(found[1].path.as_deref(), Some("new feature.cpp"));
    assert_eq!(found[1].line, Some(5));
    assert_eq!(found[1].comments.len(), 1);
    assert!(found[1].comments[0].updated_at.is_some());

    // What the lists return works in the write methods.
    Mock::given(method("PATCH"))
        .and(path(format!("{threads}/147/comments/2")))
        .and(body_json(json!({ "content": "New" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(comment(2, "New", json!({}))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{threads}/147/comments/2")))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{threads}/148/comments")))
        .and(body_json(
            json!({ "content": "Good idea", "parentCommentId": 1, "commentType": "text" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(comment(
            3,
            "Good idea",
            json!({ "parentCommentId": 1 }),
        )))
        .expect(1)
        .mount(&server)
        .await;
    for status in ["fixed", "active"] {
        Mock::given(method("PATCH"))
            .and(path(format!("{threads}/148")))
            .and(body_json(json!({ "status": status })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 148 })))
            .expect(1)
            .mount(&server)
            .await;
    }
    let likes = format!("{threads}/147/comments/1/likes");
    get(&server, &likes, list(json!([identity("Bob")]))).await;
    for verb in ["POST", "DELETE"] {
        Mock::given(method(verb))
            .and(path(&likes))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
    }
    let (first, second) = (&comments[0].id, &comments[1].id);
    let updated = repo.update_pr_comment(22, second, "New").await.unwrap();
    assert_eq!(&updated.id, second);
    repo.delete_pr_comment(22, second).await.unwrap();
    let reply = repo
        .reply_pr_review_thread(22, &found[1].id, "Good idea")
        .await
        .unwrap();
    assert_eq!(reply.id, "148:3");
    assert_eq!(reply.reply_to.as_deref(), Some("148:1"));
    for resolved in [true, false] {
        repo.resolve_pr_review_thread(22, &found[1].id, resolved)
            .await
            .unwrap();
    }
    let likes = repo.list_comment_reactions(22, first, true).await.unwrap();
    assert_eq!(likes[0].content, "+1");
    repo.add_comment_reaction(22, first, "thumbsup", true)
        .await
        .unwrap();
    repo.remove_comment_reaction(22, first, "+1", true)
        .await
        .unwrap();
    assert!(matches!(
        repo.add_comment_reaction(22, first, "heart", true).await,
        Err(Error::NotSupported { .. })
    ));
    assert!(matches!(
        repo.delete_pr_comment(22, "147").await,
        Err(Error::Validation(_))
    ));
    server.verify().await;
}

#[tokio::test]
async fn review_comments_name_the_iteration_of_the_commit() {
    let (server, repo) = setup().await;
    let pr = format!("{GIT}/pullRequests/22");
    get(
        &server,
        &format!("{pr}/iterations"),
        list(json!([
            { "id": 1, "sourceRefCommit": { "commitId": SHA_A } },
            { "id": 2, "sourceRefCommit": { "commitId": SHA_B } }
        ])),
    )
    .await;
    let changes = format!("{pr}/iterations/2/changes");
    for (skip, page) in [
        (
            "0",
            json!({ "changeEntries": [{ "changeTrackingId": 1, "item": { "path": "/other" }, "changeType": "edit" }], "nextSkip": 1, "nextTop": 2000 }),
        ),
        (
            "1",
            json!({ "changeEntries": [{ "changeTrackingId": 4, "item": { "path": "/src/a.rs" }, "changeType": "edit" }] }),
        ),
    ] {
        Mock::given(path(&changes))
            .and(query_param("$skip", skip))
            .respond_with(ResponseTemplate::new(200).set_body_json(page))
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path(format!("{pr}/threads")))
        .and(body_partial_json(json!({
            "comments": [{ "parentCommentId": 0, "content": "Hm", "commentType": "text" }],
            "status": "active",
            "threadContext": { "filePath": "/src/a.rs", "rightFileStart": { "line": 5 }, "rightFileEnd": { "line": 5 } },
            "pullRequestThreadContext": { "changeTrackingId": 4,
                "iterationContext": { "firstComparingIteration": 2, "secondComparingIteration": 2 } }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "id": 150, "comments": [comment(1, "Hm", json!({}))] }),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let mut req = CreatePullRequestReviewComment {
        number: 22,
        body: "Hm".into(),
        commit_id: SHA_B.into(),
        path: "src/a.rs".into(),
        line: 5,
        ..Default::default()
    };
    assert_eq!(repo.add_pr_review_comment(&req).await.unwrap().id, "150:1");
    req.path = "src/untouched.rs".into();
    assert!(matches!(
        repo.add_pr_review_comment(&req).await,
        Err(Error::Validation(_))
    ));
    req.commit_id = SHA_C.into();
    assert!(matches!(
        repo.add_pr_review_comment(&req).await,
        Err(Error::Validation(_))
    ));
    server.verify().await;
}

#[tokio::test]
async fn reviews_are_votes() {
    let (server, repo) = setup().await;
    let me = "d6245f20-2af8-44f4-9451-8107cb2767db";
    get(
        &server,
        "/contoso/_apis/connectionData",
        json!({ "authenticatedUser": { "id": me, "providerDisplayName": "Alice" } }),
    )
    .await;
    for vote in [10, -5] {
        Mock::given(method("PUT"))
            .and(path(format!("{GIT}/pullRequests/22/reviewers/{me}")))
            .and(body_json(json!({ "id": me, "vote": vote })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "vote": vote })))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path(format!("{GIT}/pullRequests/22/threads")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "id": 1, "comments": [comment(1, "Fix it", json!({}))] })),
        )
        .expect(2)
        .mount(&server)
        .await;
    let review = |event, body: &str| SubmitReview::new(event, body);
    let approved = repo
        .submit_pr_review(22, &review(ReviewEvent::Approve, ""))
        .await
        .unwrap();
    assert_eq!(approved.author.username, "Alice");
    let changes = review(ReviewEvent::RequestChanges, "Fix it");
    assert_eq!(repo.submit_pr_review(22, &changes).await.unwrap().id, "1:1");
    let note = review(ReviewEvent::Comment, "Fix it");
    repo.submit_pr_review(22, &note).await.unwrap();
    assert!(matches!(
        repo.submit_pr_review(22, &review(ReviewEvent::Comment, " "))
            .await,
        Err(Error::Validation(_))
    ));
    server.verify().await;

    let (server, repo) = setup().await;
    get(
        &server,
        "/contoso/_apis/connectionData",
        json!({ "authenticatedUser": { "id": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa", "providerDisplayName": "Anonymous" } }),
    )
    .await;
    assert!(matches!(
        repo.submit_pr_review(22, &review(ReviewEvent::Approve, ""))
            .await,
        Err(Error::Auth(_))
    ));
}

// --- Work items ----------------------------------------------------------------------------

fn work_item_types() -> Value {
    let basic = json!([
        { "name": "To Do", "category": "Proposed" }, { "name": "Doing", "category": "InProgress" },
        { "name": "Done", "category": "Completed" }
    ]);
    list(json!([
        { "name": "Epic", "isDisabled": false, "states": basic },
        { "name": "Issue", "isDisabled": false, "states": basic },
        { "name": "Bug", "states": [
            { "name": "New", "category": "Proposed" }, { "name": "Done", "category": "InProgress" },
            { "name": "Resolved", "category": "Resolved" }, { "name": "Closed", "category": "Completed" },
            { "name": "Won't Fix", "category": "Removed" }
        ] },
        { "name": "Note", "states": null }
    ]))
}

fn work_item(id: u64, fields: Value) -> Value {
    json!({ "id": id, "rev": 3, "fields": with(json!({
        "System.TeamProject": "My Project", "System.WorkItemType": "Issue", "System.Title": format!("Item {id}"),
        "System.State": "To Do", "System.IterationPath": "My Project", "System.CommentCount": 2,
        "System.CreatedDate": "2021-02-15T05:07:00.19Z", "System.ChangedDate": "2026-12-04T14:27:52.323Z",
        "System.CreatedBy": identity("Alice")
    }), fields) })
}

#[test]
fn state_clauses_name_the_types() {
    let types = work_item_types();
    let types: Vec<AzWorkItemType> = serde_json::from_value(types["value"].clone()).unwrap();
    assert_eq!(
        super::issues::wiql_state_clause(&types, IssueState::Closed).unwrap(),
        "(([System.WorkItemType] IN ('Bug') AND [System.State] IN ('Closed', 'Won''t Fix')) OR \
         ([System.WorkItemType] IN ('Epic', 'Issue') AND [System.State] IN ('Done')))"
    );
    assert_eq!(
        super::issues::wiql_state_clause(&types, IssueState::Open).unwrap(),
        "(([System.WorkItemType] IN ('Note')) OR \
         ([System.WorkItemType] IN ('Bug') AND [System.State] NOT IN ('Closed', 'Won''t Fix')) OR \
         ([System.WorkItemType] IN ('Epic', 'Issue') AND [System.State] NOT IN ('Done')))"
    );
    assert!(super::issues::wiql_state_clause(&types[3..], IssueState::Closed).is_none());
}

/// Request body that does not contain a text.
struct BodyWithout(&'static str);

impl Match for BodyWithout {
    fn matches(&self, request: &Request) -> bool {
        !String::from_utf8_lossy(&request.body).contains(self.0)
    }
}

#[tokio::test]
async fn issue_queries_page_by_id() {
    let (server, repo) = setup().await;
    get(
        &server,
        &format!("{PROJECT}/wit/workitemtypes"),
        work_item_types(),
    )
    .await;
    let wiql = format!("{PROJECT}/wit/wiql");
    let ids = |range: std::ops::RangeInclusive<u64>| -> Value {
        json!({ "queryType": "flat", "workItems": range.rev().map(|id| json!({ "id": id })).collect::<Vec<_>>() })
    };
    Mock::given(method("POST"))
        .and(path(&wiql))
        .and(query_param("$top", "200"))
        .and(BodyWithout("[System.Id] <"))
        .and(body_string_contains("[System.Tags] CONTAINS 'it''s'"))
        .and(body_string_contains("[System.Title] CONTAINS 'crash'"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ids(101..=300)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(&wiql))
        .and(body_string_contains("AND [System.Id] < 101 ORDER BY"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ids(99..=100)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{PROJECT}/wit/workitemsbatch")))
        .and(body_partial_json(json!({ "errorPolicy": "omit" })))
        .respond_with(|request: &Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            // In another order than asked for, and one item is not readable.
            let items: Vec<Value> = body["ids"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .map(|id| match id.as_u64().unwrap() {
                    299 => Value::Null,
                    id if id == 298 => work_item(id, json!({ "System.Tags": "other" })),
                    id => work_item(id, json!({ "System.Tags": "a; It's" })),
                })
                .collect();
            ResponseTemplate::new(200).set_body_json(list(json!(items)))
        })
        .mount(&server)
        .await;
    let search = SearchIssuesOpts {
        labels: vec!["it's".into()],
        ..Default::default()
    };
    let issues = repo.search_issues("crash", &search).await.unwrap();
    assert_eq!(issues.len(), 200);
    assert_eq!(issues[0].number, 300);
    assert_eq!(issues[1].number, 297);
    assert_eq!(issues[199].number, 99);
    server.verify().await;
}

#[tokio::test]
async fn repro_steps_are_searched_where_the_project_has_them() {
    for (field, expected) in [
        ("System.Title", false),
        ("Microsoft.VSTS.TCM.ReproSteps", true),
    ] {
        let (server, repo) = setup().await;
        let types =
            json!([{ "name": "Bug", "states": [], "fields": [{ "referenceName": field }] }]);
        get(
            &server,
            &format!("{PROJECT}/wit/workitemtypes"),
            list(types),
        )
        .await;
        for (at, answer) in [
            ("wiql", json!({ "workItems": [{ "id": 1 }] })),
            ("workitemsbatch", list(json!([]))),
        ] {
            Mock::given(method("POST"))
                .and(path(format!("{PROJECT}/wit/{at}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(answer))
                .expect(1)
                .mount(&server)
                .await;
        }
        repo.search_issues("segfault", &SearchIssuesOpts::default())
            .await
            .unwrap();
        server.verify().await;
        let requests = server.received_requests().await.unwrap();
        let body = |at: &str| {
            let found = requests.iter().find(|r| r.url.path().ends_with(at));
            String::from_utf8_lossy(&found.unwrap().body).into_owned()
        };
        let clause = "OR [Microsoft.VSTS.TCM.ReproSteps] CONTAINS WORDS 'segfault'";
        assert_eq!(body("wiql").contains(clause), expected, "{}", body("wiql"));
        let fields = body("workitemsbatch");
        assert_eq!(fields.contains("ReproSteps"), expected, "{fields}");
    }
}

#[tokio::test]
async fn issue_fields_are_mapped_by_type() {
    let (server, repo) = setup().await;
    get(
        &server,
        &format!("{PROJECT}/wit/workitemtypes"),
        work_item_types(),
    )
    .await;
    let items = format!("{PROJECT}/wit/workitems");
    get(
        &server,
        &format!("{items}/1"),
        work_item(
            1,
            json!({ "System.State": "Done", "System.IterationPath": "My Project\\Release 1\\Sprint 2",
                    "System.Tags": "client; sample", "System.AssignedTo": "Jamal <jamal@contoso.com>",
                    "System.Description": "<p>Hi</p>", "Microsoft.VSTS.Common.ClosedDate": "2025-02-04T05:03:43.213Z" }),
        ),
    )
    .await;
    // The same state name is an open one for a bug, whose text is in "Repro Steps".
    get(
        &server,
        &format!("{items}/2"),
        work_item(
            2,
            json!({ "System.WorkItemType": "Bug", "System.State": "Done",
                    "Microsoft.VSTS.TCM.ReproSteps": "Run it", "System.CreatedBy": null }),
        ),
    )
    .await;
    get(
        &server,
        &format!("{items}/3"),
        work_item(3, json!({ "System.TeamProject": "Secret" })),
    )
    .await;

    let one = repo.get_issue(1).await.unwrap();
    assert_eq!(one.state, IssueState::Closed);
    assert_eq!(one.milestone.as_deref(), Some("Release 1\\Sprint 2"));
    assert_eq!(one.body, "<p>Hi</p>");
    assert_eq!(one.assignees[0].username, "jamal@contoso.com");
    assert_eq!(one.assignees[0].name.as_deref(), Some("Jamal"));
    assert_eq!(one.author.unwrap().username, "alice@contoso.com");
    let tags: Vec<_> = one.labels.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(tags, ["client", "sample"]);
    assert!(one.closed_at.is_some());
    assert_eq!(
        one.url.as_deref(),
        Some("https://dev.azure.com/contoso/My%20Project/_workitems/edit/1")
    );
    let bug = repo.get_issue(2).await.unwrap();
    assert_eq!(bug.state, IssueState::Open);
    assert_eq!(bug.body, "Run it");
    assert!(bug.author.is_none() && bug.milestone.is_none() && bug.closed_at.is_none());
    assert!(matches!(repo.get_issue(3).await, Err(Error::NotFound(_))));

    // Writes go to the field the item uses, as Markdown, and to the states of its type.
    Mock::given(method("PATCH"))
        .and(path(format!("{items}/2")))
        .and(header("content-type", "application/json-patch+json"))
        .and(body_json(json!([
            { "op": "add", "path": "/fields/Microsoft.VSTS.TCM.ReproSteps", "value": "**New**" },
            { "op": "add", "path": "/multilineFieldsFormat/Microsoft.VSTS.TCM.ReproSteps", "value": "Markdown" },
            { "op": "add", "path": "/fields/System.Tags", "value": "a; b" },
            { "op": "add", "path": "/fields/System.AssignedTo", "value": "" },
            { "op": "add", "path": "/fields/System.State", "value": "Closed" }
        ])))
        .respond_with(ResponseTemplate::new(200).set_body_json(work_item(
            2,
            json!({ "System.WorkItemType": "Bug", "System.State": "Closed" }),
        )))
        .expect(1)
        .mount(&server)
        .await;
    let updated = repo
        .update_issue(
            2,
            &UpdateIssue {
                title: None,
                body: Some("**New**".into()),
                state: Some(IssueState::Closed),
                labels: Some(vec!["a".into(), "b".into()]),
                assignees: Some(vec![]),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.state, IssueState::Closed);
    // Already closed: nothing to write.
    let same = UpdateIssue {
        state: Some(IssueState::Closed),
        ..Default::default()
    };
    assert_eq!(repo.update_issue(1, &same).await.unwrap().number, 1);
    server.verify().await;
}

#[tokio::test]
async fn issues_are_created_with_the_preferred_type() {
    let (server, repo) = setup().await;
    get(
        &server,
        &format!("{PROJECT}/wit/workitemtypes"),
        work_item_types(),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(format!("{PROJECT}/wit/workitems/$Issue")))
        .and(body_json(json!([
            { "op": "add", "path": "/fields/System.Title", "value": "T" },
            { "op": "add", "path": "/fields/System.Description", "value": "# B" },
            { "op": "add", "path": "/multilineFieldsFormat/System.Description", "value": "Markdown" },
            { "op": "add", "path": "/fields/System.Tags", "value": "x; y" },
            { "op": "add", "path": "/fields/System.AssignedTo", "value": "alice@contoso.com" }
        ])))
        .respond_with(ResponseTemplate::new(200).set_body_json(work_item(9, json!({}))))
        .expect(1)
        .mount(&server)
        .await;
    let mut req = CreateIssue::new("T", "# B");
    req.labels = vec!["x".into(), "y".into()];
    req.assignees = vec!["alice@contoso.com".into()];
    assert_eq!(repo.create_issue(&req).await.unwrap().number, 9);
    req.assignees.push("bob@contoso.com".into());
    assert!(matches!(
        repo.create_issue(&req).await,
        Err(Error::Validation(_))
    ));
    req.assignees.clear();
    req.labels = vec!["a;b".into()];
    assert!(matches!(
        repo.create_issue(&req).await,
        Err(Error::Validation(_))
    ));
}

#[tokio::test]
async fn issue_comments_page_and_round_trip() {
    let (server, repo) = setup().await;
    let comments = format!("{PROJECT}/wit/workItems/299/comments");
    let c = |id: u64, text: &str| {
        json!({ "workItemId": 299, "id": id, "version": 1, "text": text, "format": "html",
        "createdBy": identity("Jamal"), "createdDate": "2019-01-16T03:03:28.97Z", "modifiedDate": "2019-01-16T03:03:28.97Z" })
    };
    Mock::given(method("GET"))
        .and(path(&comments))
        .and(query_param("api-version", "7.1-preview.4"))
        .and(query_param("order", "asc"))
        .and(query_param_is_missing("continuationToken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "totalCount": 3, "count": 2, "comments": [c(44, "a"), with(c(45, "b"), json!({ "isDeleted": true }))],
            "continuationToken": "2023-12-19T02:42:00.2030000Z"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(&comments))
        .and(query_param("continuationToken", "2023-12-19T02:42:00.2030000Z"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            // As in the documentation samples.
            json!({ "comments": [{ "commentId": 50, "text": "c", "createdBy": null, "createdDate": "2019-01-16T03:03:28.97Z" }] }),
        ))
        .mount(&server)
        .await;
    let all = repo.list_issue_comments(299).await.unwrap();
    let ids: Vec<_> = all.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["44", "50"]);
    assert_eq!(all[0].author.username, "jamal@contoso.com");

    for (verb, at) in [
        ("POST", comments.clone()),
        ("PATCH", format!("{comments}/44")),
    ] {
        Mock::given(method(verb))
            .and(path(at))
            .and(query_param("format", "markdown"))
            .and(body_json(json!({ "text": "**n**" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(c(44, "**n**")))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("DELETE"))
        .and(path(format!("{comments}/44")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    repo.add_issue_comment(299, "**n**").await.unwrap();
    repo.update_issue_comment(299, &all[0].id, "**n**")
        .await
        .unwrap();
    repo.delete_issue_comment(299, &all[0].id).await.unwrap();

    let reactions = format!("{comments}/44/reactions");
    get(
        &server,
        &reactions,
        list(json!([{ "type": "like", "count": 1 }, { "type": "smile", "count": 1 }, { "type": "heart", "count": 0 }])),
    )
    .await;
    let many: Vec<Value> = (0..100).map(|i| identity(&format!("u{i}"))).collect();
    for (kind, skip, users) in [
        ("like", "0", json!(many)),
        ("like", "100", json!([identity("Bob")])),
        ("smile", "0", json!([identity("Bob")])),
    ] {
        Mock::given(path(format!("{reactions}/{kind}/users")))
            .and(query_param("$top", "100"))
            .and(query_param("$skip", skip))
            .respond_with(ResponseTemplate::new(200).set_body_json(list(users)))
            .expect(1)
            .mount(&server)
            .await;
    }
    for verb in ["PUT", "DELETE"] {
        Mock::given(method(verb))
            .and(path(format!("{reactions}/smile")))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
    }
    let found = repo.list_comment_reactions(299, "44", false).await.unwrap();
    assert_eq!(found.len(), 102);
    assert!(found[..101].iter().all(|r| r.content == "+1"));
    assert_eq!(found[101].content, "laugh");
    repo.add_comment_reaction(299, "44", "laugh", false)
        .await
        .unwrap();
    repo.remove_comment_reaction(299, "44", "laugh", false)
        .await
        .unwrap();
    assert!(matches!(
        repo.add_comment_reaction(299, "44", "rocket", false).await,
        Err(Error::Validation(_))
    ));
    server.verify().await;
}

#[tokio::test]
async fn tags_and_iterations() {
    let (server, repo) = setup().await;
    get(
        &server,
        &format!("{PROJECT}/wit/tags"),
        list(json!([{ "id": "1", "name": "my tag" }, { "id": "2", "name": "b" }])),
    )
    .await;
    assert_eq!(repo.list_labels().await.unwrap().len(), 2);
    Mock::given(method("DELETE"))
        .and(path(format!("{PROJECT}/wit/tags/my%20tag")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    repo.delete_label("my tag").await.unwrap();

    let nodes = format!("{PROJECT}/wit/classificationnodes/Iterations");
    get(
        &server,
        &nodes,
        json!({ "id": 1, "name": "My Project", "children": [
            { "id": 2, "name": "Release 1", "attributes": { "startDate": "2014-10-27T00:00:00Z", "finishDate": "2014-10-31T00:00:00Z" },
              "children": [{ "id": 3, "name": "Sprint 2" }] }
        ] }),
    )
    .await;
    let all = repo.list_milestones(IssueStateFilter::All).await.unwrap();
    let seen: Vec<_> = all
        .iter()
        .map(|m| (m.number, m.title.as_str(), m.state.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            (2, "Release 1", "closed"),
            (3, "Release 1\\Sprint 2", "open")
        ]
    );
    let open = repo.list_milestones(IssueStateFilter::Open).await.unwrap();
    assert_eq!(open.len(), 1);

    Mock::given(method("POST"))
        .and(path(&nodes))
        .and(body_json(json!({ "name": "Sprint 3" })))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(json!({ "id": 4, "name": "Sprint 3" })),
        )
        .mount(&server)
        .await;
    let mut req = CreateMilestone {
        title: "Sprint 3".into(),
        description: None,
        due_on: None,
    };
    assert_eq!(repo.create_milestone(&req).await.unwrap().number, 4);
    req.description = Some("text".into());
    assert!(matches!(
        repo.create_milestone(&req).await,
        Err(Error::NotSupported { .. })
    ));
}

// --- Pipelines -----------------------------------------------------------------------------

fn build(id: u64, extra: Value) -> Value {
    with(
        json!({ "id": id, "buildNumber": "20261212.62", "buildNumberRevision": 62, "status": "completed", "result": "succeeded",
            "queueTime": format!("2026-12-12T23:15:{id}.1266826Z"), "startTime": "2026-12-12T23:15:31.7876668Z",
            "definition": { "id": 152, "name": "CI", "path": "\\", "queueStatus": "enabled" },
            "sourceBranch": "refs/heads/feature/x", "sourceVersion": SHA_B, "triggerInfo": {} }),
        extra,
    )
}

#[tokio::test]
async fn runs_of_a_branch_include_its_pull_request_builds() {
    let (server, repo) = setup().await;
    get(&server, GIT, repository()).await;
    let fork = with(pull(8), json!({ "forkSource": { "repository": null } }));
    mount_active_pulls(&server, json!([pull(7), fork])).await;
    let builds = format!("{PROJECT}/build/builds");
    let mount = async |git_ref: &str, page: Value| {
        Mock::given(path(&builds))
            .and(query_param("branchName", git_ref))
            .and(query_param("repositoryId", REPO_ID))
            .and(query_param("repositoryType", "TfsGit"))
            .and(query_param("definitions", "152"))
            .and(query_param("resultFilter", "failed"))
            .respond_with(ResponseTemplate::new(200).set_body_json(list(page)))
            .expect(1)
            .mount(&server)
            .await;
    };
    mount(
        "refs/heads/feature/x",
        json!([build(12, json!({ "result": "failed" }))]),
    )
    .await;
    mount(
        "refs/pull/7/merge",
        json!([build(
            34,
            json!({ "sourceBranch": "refs/pull/7/merge", "sourceVersion": SHA_C, "result": "partiallySucceeded",
                    "triggerInfo": { "pr.sourceBranch": "refs/heads/feature/x", "pr.sourceSha": SHA_B } })
        )]),
    )
    .await;
    let runs = repo
        .list_workflow_runs(&ListWorkflowRunsOpts {
            workflow_id: Some("152".into()),
            branch: Some("feature/x".into()),
            status: Some("failure".into()),
            limit: None,
        })
        .await
        .unwrap();
    server.verify().await;
    let seen: Vec<_> = runs
        .iter()
        .map(|r| (r.id.as_str(), r.conclusion.as_deref().unwrap()))
        .collect();
    assert_eq!(seen, [("34", "partially_succeeded"), ("12", "failure")]);
    for run in &runs {
        assert_eq!(run.branch.as_deref(), Some("feature/x"));
        assert_eq!(run.commit_sha.as_deref(), Some(SHA_B));
        assert_eq!(run.status, "completed");
        assert_eq!((run.name.as_str(), run.workflow_id.as_str()), ("CI", "152"));
    }
    assert!(matches!(
        repo.list_workflow_runs(&ListWorkflowRunsOpts {
            status: Some("bogus".into()),
            ..Default::default()
        })
        .await,
        Err(Error::Validation(_))
    ));
}

fn record(id: &str, parent: Option<&str>, kind: &str, name: &str, extra: Value) -> Value {
    with(
        json!({ "id": id, "parentId": parent, "type": kind, "name": name, "refName": name, "order": 1,
                "state": "completed", "result": "succeeded", "startTime": "2026-12-12T23:15:11.9766667Z" }),
        extra,
    )
}

#[tokio::test]
async fn timeline_records_are_jobs_and_steps() {
    let (server, repo) = setup().await;
    let run = format!("{PROJECT}/build/builds/5");
    get(
        &server,
        &format!("{run}/timeline"),
        json!({ "records": [
            record("t2", Some("j1"), "Task", "Test", json!({ "order": 2, "result": "failed", "log": { "id": 8 } })),
            record("t1", Some("j1"), "Task", "Build", json!({ "result": "succeededWithIssues" })),
            record("j1", Some("p1"), "Job", "Linux", json!({ "result": "failed", "workerName": "Agent 1", "log": { "id": 13 } })),
            record("p2", Some("s1"), "Phase", "Deploy", json!({ "order": 2, "result": "skipped" })),
            record("p1", Some("s1"), "Phase", "Linux", json!({ "result": "failed" })),
            record("s1", None, "Stage", "Build", json!({ "order": 2 })),
            record("j0", Some("p0"), "Job", "Lint", json!({ "state": "inProgress", "result": null })),
            record("p0", Some("s0"), "Phase", "Lint", json!({})),
            record("s0", None, "Stage", "__default", json!({})),
            record("c", Some("s0"), "Checkpoint", "Checkpoint", json!({}))
        ] }),
    )
    .await;
    let jobs = repo.list_workflow_jobs("5").await.unwrap();
    let seen: Vec<_> = jobs
        .iter()
        .map(|j| {
            (
                j.id.as_str(),
                j.name.as_str(),
                j.status.as_str(),
                j.conclusion.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("5:j0", "Lint", "in_progress", None),
            ("5:j1", "Build / Linux", "completed", Some("failure")),
            ("5:p2", "Build / Deploy", "completed", Some("skipped")),
        ]
    );
    let steps: Vec<_> = jobs[1]
        .steps
        .iter()
        .map(|s| (s.name.as_str(), s.conclusion.as_deref().unwrap()))
        .collect();
    assert_eq!(steps, [("Build", "success"), ("Test", "failure")]);

    Mock::given(path(format!("{run}/logs/13")))
        .and(header("accept", "text/plain"))
        .respond_with(ResponseTemplate::new(200).set_body_string("##[error] boom"))
        .mount(&server)
        .await;
    assert_eq!(
        repo.get_job_logs(&jobs[1].id).await.unwrap(),
        "##[error] boom"
    );
    assert!(matches!(
        repo.get_job_logs(&jobs[2].id).await,
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        repo.get_job_logs("13").await,
        Err(Error::Validation(_))
    ));

    // A run that has not started has no timeline at all.
    Mock::given(path(format!("{PROJECT}/build/builds/6/timeline")))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    assert!(repo.list_workflow_jobs("6").await.unwrap().is_empty());
}

#[tokio::test]
async fn pipelines_dispatch_retry_cancel_and_artifacts() {
    let (server, repo) = setup().await;
    get(&server, GIT, repository()).await;
    mount_ref(&server, "heads/main", SHA_A).await;
    let definitions = format!("{PROJECT}/build/definitions");
    let definition = |id: u64, name: &str| {
        json!({ "id": id, "name": name, "path": "\\", "queueStatus": "enabled", "createdDate": "2026-05-07T23:49:44.187Z",
            "process": { "yamlFilename": format!(".pipelines/{name}.yml"), "type": 2 },
            "_links": { "badge": { "href": "https://dev.azure.com/contoso/_apis/build/status/1" } } })
    };
    Mock::given(path(&definitions))
        .and(query_param("repositoryId", REPO_ID))
        .and(query_param("includeAllProperties", "true"))
        .and(query_param_is_missing("continuationToken"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-ms-continuationtoken", "CI")
                .set_body_json(list(json!([definition(1, "build")]))),
        )
        .mount(&server)
        .await;
    Mock::given(path(&definitions))
        .and(query_param("continuationToken", "CI"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(list(json!([definition(2, "release")]))),
        )
        .mount(&server)
        .await;
    let all = repo.list_workflows().await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].path, ".pipelines/release.yml");

    Mock::given(method("POST"))
        .and(path(format!("{PROJECT}/pipelines/2/runs")))
        .and(body_json(json!({
            "resources": { "repositories": { "self": { "refName": "refs/heads/main" } } },
            "templateParameters": { "env": "prod" }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 9 })))
        .expect(1)
        .mount(&server)
        .await;
    let mut dispatch = DispatchWorkflow {
        workflow_id: ".pipelines/release.yml".into(),
        git_ref: "main".into(),
        inputs: [("env".to_string(), "prod".to_string())].into(),
    };
    let dispatched = repo.dispatch_workflow(&dispatch).await.unwrap();
    assert_eq!(dispatched.run_id.as_deref(), Some("9"));
    assert!(dispatched.url.as_deref().unwrap().contains("buildId=9"));
    dispatch.git_ref = SHA_A.into();
    assert!(matches!(
        repo.dispatch_workflow(&dispatch).await,
        Err(Error::Validation(_))
    ));

    let run = format!("{PROJECT}/build/builds/5");
    Mock::given(method("PATCH"))
        .and(path(&run))
        .and(query_param("retry", "true"))
        .and(query_param("api-version", "7.1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(build(5, json!({}))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(&run))
        .and(body_json(json!({ "status": "cancelling" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(build(5, json!({}))))
        .expect(1)
        .mount(&server)
        .await;
    repo.rerun_workflow_run("5", true).await.unwrap();
    assert!(matches!(
        repo.rerun_workflow_run("5", false).await,
        Err(Error::NotSupported { .. })
    ));
    repo.cancel_workflow_run("5").await.unwrap();

    // Another origin gets the artifact request without the token.
    let storage = MockServer::start().await;
    let other = format!(
        "http://localhost:{}/zip?format=zip",
        storage.address().port()
    );
    Mock::given(path("/zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PK".to_vec()))
        .mount(&storage)
        .await;
    let artifact = |url: &str| {
        json!({ "id": 53681570, "name": "my logs", "resource": { "type": "PipelineArtifact",
            "properties": { "artifactsize": "53132651" }, "downloadUrl": url } })
    };
    get(
        &server,
        &format!("{run}/artifacts"),
        // Without a name the list, with a name a single artifact: both shapes are read.
        with(artifact(&other), list(json!([artifact(&other)]))),
    )
    .await;
    let found = repo.list_workflow_artifacts("5").await.unwrap();
    assert_eq!(found[0].id, "5:my logs");
    assert_eq!(found[0].size_in_bytes, Some(53_132_651));
    let bytes = repo.download_workflow_artifact(&found[0].id).await.unwrap();
    assert_eq!(bytes, b"PK");
    let requests = storage.received_requests().await.unwrap();
    assert!(!requests[0].headers.contains_key("authorization"));
    server.verify().await;
}

// --- Other ---------------------------------------------------------------------------------

#[tokio::test]
async fn code_search() {
    let (server, repo) = setup().await;
    let search = format!("{PROJECT}/search/codesearchresults");
    Mock::given(method("POST"))
        .and(path(&search))
        .and(body_partial_json(json!({
            "searchText": "needle ext:rs", "$skip": 0,
            "filters": { "Project": ["My Project"], "Repository": ["web app"], "Path": ["/src"], "Branch": ["main"] }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "count": 1, "infoCode": 0,
            "results": [{ "fileName": "a b.rs", "path": "/src/a b.rs",
                "matches": { "content": [{ "charOffset": 1187, "length": 20, "codeSnippet": "let needle" }], "fileName": [] },
                "versions": [{ "branchName": "main", "changeId": SHA_A }], "contentId": SHA_C }]
        })))
        .mount(&server)
        .await;
    let hits = repo
        .search_code(
            "needle",
            &SearchCodeOpts {
                git_ref: Some("main".into()),
                path: Some("src".into()),
                extension: Some(".rs".into()),
                limit: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(hits[0].path, "src/a b.rs");
    assert_eq!(hits[0].sha.as_deref(), Some(SHA_C));
    assert_eq!(hits[0].snippet.as_deref(), Some("let needle"));
    assert_eq!(
        hits[0].url.as_deref(),
        Some(
            "https://dev.azure.com/contoso/My%20Project/_git/web%20app?path=%2Fsrc%2Fa%20b.rs&version=GBmain"
        )
    );

    // `count` is the total, so the last full page is recognized; a refused page ends the paging.
    for (text, total, third_page) in [("exact", 200, 0), ("huge", 5000, 1)] {
        let hit = json!({ "path": "/a", "matches": {}, "versions": [] });
        let page = json!({ "count": total, "infoCode": 0, "results": vec![hit; 100] });
        let full = ResponseTemplate::new(200).set_body_json(page);
        let refused =
            ResponseTemplate::new(400).set_body_json(json!({ "message": "$skip is too large" }));
        for (skip, answer, calls) in [
            (0, full.clone(), 1),
            (100, full, 1),
            (200, refused, third_page),
        ] {
            let wanted = json!({ "searchText": text, "$skip": skip });
            Mock::given(path(&search))
                .and(body_partial_json(wanted))
                .respond_with(answer)
                .expect(calls)
                .mount(&server)
                .await;
        }
        let hits = repo.search_code(text, &SearchCodeOpts::default()).await;
        assert_eq!(hits.unwrap().len(), 200, "{text}");
    }
    server.verify().await;

    // Not indexed is an error, not "no hits".
    Mock::given(method("POST"))
        .and(path(&search))
        .and(body_partial_json(json!({ "searchText": "x" })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "count": 0, "results": [], "infoCode": 2 })),
        )
        .mount(&server)
        .await;
    assert!(matches!(
        repo.search_code("x", &SearchCodeOpts::default()).await,
        Err(Error::Validation(_))
    ));
    // What the live service sends without permission.
    Mock::given(method("POST"))
        .and(path(&search))
        .and(body_partial_json(json!({ "searchText": "denied" })))
        .respond_with(ResponseTemplate::new(500).set_body_raw(
            r#"{"$id":"1","innerException":null,"message":"TF400898: An Internal Error Occurred.","typeKey":"VssUnauthorizedException","errorCode":0}"#,
            "application/json",
        ))
        .mount(&server)
        .await;
    assert!(matches!(
        repo.search_code("denied", &SearchCodeOpts::default()).await,
        Err(Error::Auth(_))
    ));
}

#[test]
fn search_goes_to_its_own_origin_in_the_cloud_only() {
    let provider = |url: &str, opts: &ClientOptions| {
        let repo_ref = parse_repo_url(url, opts).unwrap();
        AzureDevOpsRepository::new(repo_ref, opts).unwrap()
    };
    let opts = ClientOptions::default().with_token(PAT);
    let cloud = provider("https://contoso.visualstudio.com/web/_git/web", &opts);
    assert_eq!(cloud.http.base_url(), "https://dev.azure.com");
    assert_eq!(
        cloud.search_http().base_url(),
        "https://almsearch.dev.azure.com"
    );
    let server = provider(
        "https://tfs.corp.internal/tfs/DefaultCollection/web/_git/web",
        &opts.with_forge(ForgeKind::AzureDevOps),
    );
    assert_eq!(server.search_http().base_url(), "https://tfs.corp.internal");
    assert_eq!(
        server.git(""),
        "/tfs/DefaultCollection/web/_apis/git/repositories/web?api-version=7.1"
    );
}

#[tokio::test]
async fn languages_of_this_repository_only() {
    let (server, repo) = setup().await;
    get(&server, GIT, repository()).await;
    get(
        &server,
        &format!("{PROJECT}/projectanalysis/languagemetrics"),
        json!({ "languageBreakdown": [], "repositoryLanguageAnalytics": [
            { "id": "other", "name": "x", "languageBreakdown": [{ "name": "Go", "bytes": 1, "languagePercentage": 100 }] },
            { "id": REPO_ID, "name": "web app", "languageBreakdown": [
                { "name": "C#", "files": 1338, "bytes": 30597836, "languagePercentage": 84.69 },
                { "name": ".cab", "files": 12, "bytes": 1153976 }
            ] }
        ] }),
    )
    .await;
    let stats = repo.get_languages().await.unwrap();
    assert_eq!(stats.languages.len(), 1);
    assert_eq!(stats.languages["C#"], 30_597_836.0);
}

#[cfg(feature = "diff")]
#[tokio::test]
async fn pull_request_from_diff_pushes_commits() {
    let (server, repo) = setup().await;
    get(&server, GIT, repository()).await;
    // Unreadable policies do not stop anything; the branch is then only known to be unlocked.
    needs_sign_in(&server, &format!("{PROJECT}/git/policy/configurations")).await;
    let stats = json!({ "commit": { "commitId": SHA_A } });
    get(&server, &format!("{GIT}/stats/branches"), stats).await;
    mount_ref(&server, "heads/main", SHA_A).await;
    mount_ref(&server, "heads/fix", SHA_A).await;
    let updated = list(json!([{ "success": true, "updateStatus": "succeeded" }]));
    Mock::given(method("POST"))
        .and(path(format!("{GIT}/refs")))
        .respond_with(ResponseTemplate::new(200).set_body_json(updated))
        .expect(1)
        .mount(&server)
        .await;
    let item = json!({ "objectId": SHA_C, "gitObjectType": "blob", "path": "/hello.txt" });
    get(&server, &format!("{GIT}/items"), item).await;
    Mock::given(path(format!("{GIT}/blobs/{SHA_C}")))
        .respond_with(ResponseTemplate::new(200).set_body_string("one\ntwo\n"))
        .mount(&server)
        .await;
    // "one\n2\n"
    Mock::given(method("POST"))
        .and(path(format!("{GIT}/pushes")))
        .and(body_partial_json(json!({ "commits": [{ "changes": [
            { "changeType": "edit", "newContent": { "content": "b25lCjIK" } }
        ] }] })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "pushId": 1 })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{GIT}/pullrequests")))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull(7)))
        .expect(1)
        .mount(&server)
        .await;
    get(&server, &format!("{GIT}/pullRequests/7"), pull(7)).await;
    let no_labels = list(json!([]));
    get(&server, &format!("{GIT}/pullRequests/7/labels"), no_labels).await;

    let pr = repo
        .create_pull_request_from_diff(&crate::CreatePullRequestFromDiff {
            title: "Fix".into(),
            body: String::new(),
            base_branch: "main".into(),
            diff: "--- a/hello.txt\n+++ b/hello.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n".into(),
            head_branch: Some("fix".into()),
            draft: false,
        })
        .await
        .unwrap();
    assert_eq!(pr.number, 7);
    server.verify().await;
}

#[tokio::test]
async fn file_writes_check_the_blob_and_push_on_the_tip() {
    let (server, repo) = setup().await;
    mount_ref(&server, "heads/fix", SHA_B).await;
    Mock::given(path(format!("{GIT}/items")))
        .and(query_param("path", "/hello.txt"))
        .and(query_param("versionDescriptor.version", "fix"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "objectId": SHA_C, "gitObjectType": "blob", "path": "/hello.txt" }),
        ))
        .mount(&server)
        .await;
    Mock::given(path(format!("{GIT}/items")))
        .respond_with(ResponseTemplate::new(404).set_body_json(
            json!({ "message": "TF401174: The item could not be found", "typeKey": "GitItemNotFoundException" }),
        ))
        .mount(&server)
        .await;
    let push = |message: &str, change: Value| {
        json!({ "refUpdates": [{ "name": "refs/heads/fix", "oldObjectId": SHA_B }],
                "commits": [{ "comment": message, "changes": [change] }] })
    };
    for body in [
        push(
            "Update",
            json!({ "changeType": "edit", "item": { "path": "/hello.txt" },
                                "newContent": { "content": "aGkK", "contentType": "base64encoded" } }),
        ),
        push(
            "Add",
            json!({ "changeType": "add", "item": { "path": "/new.txt" },
                             "newContent": { "content": "aGkK", "contentType": "base64encoded" } }),
        ),
        push(
            "Delete",
            json!({ "changeType": "delete", "item": { "path": "/hello.txt" } }),
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(format!("{GIT}/pushes")))
            .and(body_json(body))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "pushId": 1 })))
            .expect(1)
            .mount(&server)
            .await;
    }
    let opts = opts(&server);
    let provider = AzureDevOpsRepository::new(
        parse_repo_url(
            "https://dev.azure.com/contoso/My%20Project/_git/web%20app",
            &opts,
        )
        .unwrap(),
        &opts,
    )
    .unwrap();
    use crate::traits::ForgeRepository as _;
    provider
        .upsert_file("hello.txt", "fix", b"hi\n", "Update", Some(SHA_C))
        .await
        .unwrap();
    provider
        .upsert_file("new.txt", "fix", b"hi\n", "Add", None)
        .await
        .unwrap();
    provider
        .delete_file("hello.txt", "fix", "Delete", Some(SHA_C))
        .await
        .unwrap();
    let stale = provider
        .upsert_file("hello.txt", "fix", b"hi\n", "Update", Some(SHA_A))
        .await;
    assert!(matches!(stale, Err(Error::Validation(_))), "{stale:?}");
    let missing = provider.delete_file("nope.txt", "fix", "x", None).await;
    assert!(matches!(missing, Err(Error::NotFound(_))));
    assert_eq!(repo.name(), "web app");
    server.verify().await;
}

#[tokio::test]
async fn unsupported_features_say_so() {
    let (_server, repo) = setup().await;
    let caps = repo.capabilities();
    assert!(caps.workflows && caps.code_search && caps.review_comments && caps.languages);
    assert!(!caps.releases && !caps.commit_search);
    let label = CreateLabel {
        name: "x".into(),
        color: "fff".into(),
        description: None,
    };
    for result in [
        repo.list_releases(&ListReleasesOpts::default())
            .await
            .map(drop),
        repo.search_commits("x", &SearchCommitsOpts::default())
            .await
            .map(drop),
        repo.get_contributors(&Default::default()).await.map(drop),
        repo.create_label(&label).await.map(drop),
        repo.list_issue_reactions(1).await.map(drop),
        repo.list_pr_reactions(1).await.map(drop),
    ] {
        assert!(matches!(
            result,
            Err(Error::NotSupported {
                forge: ForgeKind::AzureDevOps,
                ..
            })
        ));
    }
}

fn owner(server: &MockServer, url: &str) -> Owner {
    let opts = opts(server);
    let owner_ref = parse_owner_url(url, &opts).unwrap();
    Owner::new(Arc::new(AzureDevOpsOwner::new(owner_ref, &opts).unwrap()))
}

#[tokio::test]
async fn owners_are_projects_or_organizations() {
    let server = MockServer::start().await;
    let project = owner(&server, "https://dev.azure.com/contoso/My%20Project");
    let org = owner(&server, "https://dev.azure.com/contoso");
    let repos = format!("{PROJECT}/git/repositories");
    get(&server, &repos, list(json!([repository()]))).await;
    get(
        &server,
        "/contoso/_apis/git/repositories",
        list(json!([
            repository(),
            with(repository(), json!({ "name": "b" }))
        ])),
    )
    .await;
    Mock::given(path("/contoso/_apis/projects/My%20Project"))
        .respond_with(sign_in())
        .up_to_n_times(1)
        .mount(&server)
        .await;
    get(
        &server,
        "/contoso/_apis/projects/My%20Project",
        repository()["project"].clone(),
    )
    .await;

    // First answer: sign-in; the project is then read from its repositories.
    let user = project.get_user().await.unwrap();
    assert_eq!(user.username, "contoso/My Project");
    assert_eq!(user.bio.as_deref(), Some("Contoso web"));
    assert_eq!(
        project
            .list_repositories(&Default::default())
            .await
            .unwrap()
            .len(),
        1
    );
    let all = org.list_repositories(&Default::default()).await.unwrap();
    assert_eq!(all[1].full_name, "contoso/My Project/b");
    // What the list names opens, as does `project/repository` below the organization.
    for (from, name) in [(&project, "web app"), (&org, "My Project/web app")] {
        let opened = from.open_repository(name).unwrap();
        assert_eq!(opened.owner(), "contoso/My Project");
        assert_eq!(opened.name(), "web app");
    }
    assert!(matches!(
        org.open_repository("web app"),
        Err(Error::InvalidUrl(_))
    ));

    let mut req = CreateRepoRequest {
        name: "new".into(),
        description: String::new(),
        private: false,
    };
    // The project is private.
    assert!(matches!(
        project.create_repository(&req).await,
        Err(Error::Validation(_))
    ));
    req.private = true;
    Mock::given(method("POST"))
        .and(path(&repos))
        .and(body_json(
            json!({ "name": "new", "project": { "id": PROJECT_ID } }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(with(
            repository(),
            json!({ "name": "new", "defaultBranch": null, "project": { "id": PROJECT_ID, "name": "My Project" } }),
        )))
        .expect(1)
        .mount(&server)
        .await;
    let created = project.create_repository(&req).await.unwrap();
    assert!(created.private && created.default_branch.is_empty());
    assert!(matches!(
        org.create_repository(&req).await,
        Err(Error::Validation(_))
    ));

    get(&server, GIT, repository()).await;
    Mock::given(method("DELETE"))
        .and(path(format!("{repos}/{REPO_ID}")))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;
    project.delete_repository("web app").await.unwrap();
    org.delete_repository("My Project/web app").await.unwrap();
    server.verify().await;
}

#[tokio::test]
async fn list_issues_without_closed_states_is_empty() {
    let (server, repo) = setup().await;
    get(
        &server,
        &format!("{PROJECT}/wit/workitemtypes"),
        list(json!([{ "name": "Note", "states": [] }])),
    )
    .await;
    let closed = ListIssuesOpts {
        state: IssueStateFilter::Closed,
        ..Default::default()
    };
    assert!(repo.list_issues(&closed).await.unwrap().is_empty());
}
