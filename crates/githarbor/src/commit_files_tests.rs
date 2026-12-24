//! `commit_files` against a small fake of each forge: it has one branch with two files, and refuses
//! a write as the forge does.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::{ClientOptions, CommitFiles, Error, FileChange, ForgeKind, Repository, open_url};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba98";
const DONE: &str = "00112233445566778899aabbccddeeff00112233";
const FORGES: [ForgeKind; 3] = [ForgeKind::GitHub, ForgeKind::GitLab, ForgeKind::Gitea];

#[derive(Default)]
struct State {
    head: String,
    /// Someone pushes just before the write that counts arrives.
    push_before: bool,
    /// The write is done, but its answer is a 502.
    lose_answer: bool,
    /// The refusal of a write that has nothing to do with the head.
    refuse: bool,
    /// Bodies of all writes, by route.
    writes: Vec<(String, Value)>,
}

type Shared = Arc<Mutex<State>>;

fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

fn failed(status: u16, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "message": message }))
}

/// The write that changes the branch, with the forge's `refusal` when a file or the head moved.
fn finish(state: &mut State, refusal: (u16, &str), answer: Value) -> ResponseTemplate {
    if state.push_before {
        state.head = OTHER.to_string();
        return failed(refusal.0, refusal.1);
    }
    if state.refuse {
        return failed(422, "protected branch");
    }
    state.head = DONE.to_string();
    if state.lose_answer {
        return failed(502, "bad gateway");
    }
    ok(answer)
}

fn github(state: &mut State, verb: &str, route: &str, body: Value) -> ResponseTemplate {
    let route = route.strip_prefix("/repos/acme/app").unwrap();
    if verb != "GET" {
        state.writes.push((route.to_string(), body));
    }
    let actor = json!({ "name": "Ann", "email": "a@x.org", "date": "2026-12-24T10:00:00Z" });
    match (verb, route) {
        ("GET", "/branches/feat/x" | "/branches/feat%2Fx") => ok(json!({
            "name": "feat/x", "commit": { "sha": state.head, "commit": { "message": "m" } }
        })),
        ("GET", r) if r == format!("/git/commits/{HEAD}") => ok(json!({
            "sha": HEAD, "message": "m", "tree": { "sha": "root" }, "parents": []
        })),
        ("GET", "/git/trees/root") => ok(json!({ "truncated": false, "tree": [
            { "path": "run.sh", "mode": "100755", "type": "blob", "sha": "b1" },
            { "path": "dir", "mode": "040000", "type": "tree", "sha": "sub" }
        ] })),
        ("GET", "/git/trees/sub") => ok(json!({ "tree": [
            { "path": "old.txt", "mode": "100644", "type": "blob", "sha": "b2" }
        ] })),
        ("POST", "/git/blobs") => ok(json!({ "sha": "newblob" })),
        ("POST", "/git/trees") => ok(json!({ "sha": "newtree" })),
        ("POST", "/git/commits") => ok(json!({
            "sha": DONE, "message": "Sync", "tree": { "sha": "newtree" },
            "parents": [{ "sha": HEAD }], "author": actor, "committer": actor,
            "html_url": "https://github.com/acme/app/commit/x",
            "verification": { "verified": false }
        })),
        ("PATCH", "/git/refs/heads/feat/x") => finish(
            state,
            (422, "Update is not a fast forward"),
            json!({ "ref": "refs/heads/feat/x", "object": { "sha": DONE } }),
        ),
        _ => failed(404, "Not Found"),
    }
}

fn gitlab(state: &mut State, verb: &str, route: &str, body: Value) -> ResponseTemplate {
    let route = route.strip_prefix("/api/v4/projects/acme%2Fapp").unwrap();
    let file = |path: &str, blob: &str, last: &str| {
        ok(json!({ "file_path": path, "blob_id": blob, "last_commit_id": last, "content": "" }))
    };
    match (verb, route) {
        ("GET", "/repository/branches/feat%2Fx") => {
            ok(json!({ "name": "feat/x", "commit": { "id": state.head } }))
        }
        ("GET", "/repository/files/run%2Esh" | "/repository/files/run.sh") => {
            file("run.sh", "b1", "last1")
        }
        ("GET", "/repository/files/dir%2Fold%2Etxt" | "/repository/files/dir%2Fold.txt") => {
            file("dir/old.txt", "b2", "last2")
        }
        ("POST", "/repository/commits") => {
            state.writes.push((route.to_string(), body));
            finish(
                state,
                (
                    400,
                    "You are attempting to update a file that has changed since you started editing it.",
                ),
                json!({ "id": DONE, "message": "Sync", "parent_ids": [HEAD], "author_name": "Ann" }),
            )
        }
        _ => failed(404, "404 File Not Found"),
    }
}

fn gitea(state: &mut State, verb: &str, route: &str, body: Value) -> ResponseTemplate {
    let route = route.strip_prefix("/api/v1/repos/acme/app").unwrap();
    match (verb, route) {
        ("GET", "/branches/feat/x" | "/branches/feat%2Fx") => {
            ok(json!({ "name": "feat/x", "commit": { "id": state.head } }))
        }
        ("GET", "/contents/run.sh") => ok(json!({ "path": "run.sh", "sha": "b1", "type": "file" })),
        ("GET", "/contents/dir/old.txt") => {
            ok(json!({ "path": "dir/old.txt", "sha": "b2", "type": "file" }))
        }
        ("GET", "/contents/dir") => ok(json!([{ "path": "dir/old.txt", "sha": "b2" }])),
        ("POST", "/contents") => {
            state.writes.push((route.to_string(), body));
            finish(
                state,
                (409, "sha does not match [given: b1, expected: b9]"),
                json!({ "files": [], "commit": {
                    "sha": DONE, "message": "Sync", "parents": [{ "sha": HEAD, "url": "u" }],
                    "author": { "name": "Ann", "email": "a@x.org", "date": "2026-12-24T10:00:00Z" },
                    "html_url": "https://gitea.com/acme/app/commit/x"
                } }),
            )
        }
        _ => failed(404, "Not Found"),
    }
}

async fn fake(forge: ForgeKind, state: State) -> (MockServer, Repository, Shared) {
    let server = MockServer::start().await;
    let state = Arc::new(Mutex::new(State {
        head: if state.head.is_empty() {
            HEAD.into()
        } else {
            state.head.clone()
        },
        ..state
    }));
    let shared = state.clone();
    Mock::given(any())
        .respond_with(move |req: &Request| {
            let body = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let mut state = shared.lock().unwrap();
            let (verb, route) = (req.method.as_str(), req.url.path());
            match forge {
                ForgeKind::GitHub => github(&mut state, verb, route, body),
                ForgeKind::GitLab => gitlab(&mut state, verb, route, body),
                _ => gitea(&mut state, verb, route, body),
            }
        })
        .mount(&server)
        .await;
    let (host, api) = match forge {
        ForgeKind::GitHub => ("github.com", ""),
        ForgeKind::GitLab => ("gitlab.com", "/api/v4"),
        _ => ("gitea.com", "/api/v1"),
    };
    let repo = open_url(
        &format!("https://{host}/acme/app"),
        ClientOptions::default()
            .with_base_url(format!("{}{api}", server.uri()))
            .with_token("tok"),
    )
    .unwrap();
    (server, repo, state)
}

fn write(path: &str, content: &[u8]) -> FileChange {
    FileChange::Write {
        path: path.into(),
        content: content.into(),
    }
}

fn delete(path: &str) -> FileChange {
    FileChange::Delete { path: path.into() }
}

fn request(changes: Vec<FileChange>) -> CommitFiles {
    CommitFiles {
        branch: "feat/x".into(),
        expected_head_sha: HEAD.into(),
        message: "Sync".into(),
        changes,
    }
}

fn sync() -> CommitFiles {
    request(vec![
        write("run.sh", b"echo hi\n"),
        write("dir/new ü.bin", &[0xff, 0x00]),
        delete("dir/old.txt"),
    ])
}

#[tokio::test]
async fn writes_and_deletes_in_one_commit() {
    for forge in FORGES {
        let (_server, repo, state) = fake(forge, State::default()).await;
        // A prefix of the head is enough.
        let mut req = sync();
        req.expected_head_sha = HEAD[..7].to_uppercase();
        let commit = repo.commit_files(&req).await.unwrap();
        assert_eq!(commit.sha, DONE, "{forge}");
        assert_eq!(commit.message, "Sync", "{forge}");
        assert_eq!(commit.parents, [HEAD], "{forge}");
        assert_eq!(
            commit.author.unwrap().name.as_deref(),
            Some("Ann"),
            "{forge}"
        );

        let binary = BASE64.encode([0xff, 0x00]);
        let text = BASE64.encode("echo hi\n");
        let new = "dir/new ü.bin";
        let expected: BTreeMap<&str, Value> = match forge {
            ForgeKind::GitHub => BTreeMap::from([
                (
                    "/git/blobs",
                    json!({ "content": binary, "encoding": "base64" }),
                ),
                (
                    "/git/trees",
                    json!({ "base_tree": "root", "tree": [
                    { "path": "run.sh", "mode": "100755", "type": "blob", "content": "echo hi\n" },
                    { "path": new, "mode": "100644", "type": "blob", "sha": "newblob" },
                    { "path": "dir/old.txt", "mode": "100644", "type": "blob", "sha": null }
                ] }),
                ),
                (
                    "/git/commits",
                    json!({ "message": "Sync", "tree": "newtree", "parents": [HEAD] }),
                ),
                (
                    "/git/refs/heads/feat/x",
                    json!({ "sha": DONE, "force": false }),
                ),
            ]),
            ForgeKind::GitLab => BTreeMap::from([(
                "/repository/commits",
                json!({
                    "branch": "feat/x", "commit_message": "Sync", "actions": [
                        { "action": "update", "file_path": "run.sh", "content": text,
                          "encoding": "base64", "last_commit_id": "last1" },
                        { "action": "create", "file_path": new, "content": binary,
                          "encoding": "base64" },
                        { "action": "delete", "file_path": "dir/old.txt", "last_commit_id": "last2" }
                    ]
                }),
            )]),
            _ => BTreeMap::from([(
                "/contents",
                json!({
                    "branch": "feat/x", "message": "Sync", "files": [
                        { "operation": "update", "path": "run.sh", "content": text, "sha": "b1" },
                        { "operation": "create", "path": new, "content": binary },
                        { "operation": "delete", "path": "dir/old.txt", "sha": "b2" }
                    ]
                }),
            )]),
        };
        let state = state.lock().unwrap();
        let written: BTreeMap<&str, Value> = state
            .writes
            .iter()
            .map(|(r, b)| (r.as_str(), b.clone()))
            .collect();
        assert_eq!(written, expected, "{forge}");
        assert_eq!(state.writes.len(), expected.len(), "{forge}");
    }
}

#[tokio::test]
async fn a_moved_branch_is_not_written_to() {
    for forge in FORGES {
        // Before the call.
        let moved = State {
            head: OTHER.into(),
            ..State::default()
        };
        let (_server, repo, state) = fake(forge, moved).await;
        let err = repo.commit_files(&sync()).await.unwrap_err();
        assert!(
            matches!(&err, Error::HeadMoved { expected, actual: Some(actual) }
                if expected == HEAD && actual == OTHER),
            "{forge}: {err:?}"
        );
        assert!(state.lock().unwrap().writes.is_empty(), "{forge}");

        // During the call.
        let moving = State {
            push_before: true,
            ..State::default()
        };
        let (_server, repo, _) = fake(forge, moving).await;
        let err = repo.commit_files(&sync()).await.unwrap_err();
        assert!(
            matches!(&err, Error::HeadMoved { actual: Some(actual), .. } if actual == OTHER),
            "{forge}: {err:?}"
        );
    }
}

#[tokio::test]
async fn other_refusals_keep_their_reason() {
    for forge in FORGES {
        let refusing = State {
            refuse: true,
            ..State::default()
        };
        let (_server, repo, _) = fake(forge, refusing).await;
        let err = repo.commit_files(&sync()).await.unwrap_err();
        assert!(
            matches!(&err, Error::Validation(m) if m.contains("protected branch")),
            "{forge}: {err:?}"
        );
    }
}

#[tokio::test]
async fn github_looks_at_the_branch_when_the_answer_is_lost() {
    let lost = State {
        lose_answer: true,
        ..State::default()
    };
    let (_server, repo, _) = fake(ForgeKind::GitHub, lost).await;
    assert_eq!(repo.commit_files(&sync()).await.unwrap().sha, DONE);
}

#[tokio::test]
async fn deleting_a_missing_file_writes_nothing() {
    for forge in FORGES {
        let (_server, repo, state) = fake(forge, State::default()).await;
        let req = request(vec![write("a.txt", b"a"), delete("dir/missing.txt")]);
        let err = repo.commit_files(&req).await.unwrap_err();
        assert!(
            matches!(&err, Error::Validation(m) if m.contains("dir/missing.txt")),
            "{forge}: {err:?}"
        );
        assert!(state.lock().unwrap().writes.is_empty(), "{forge}");
    }
}

#[tokio::test]
async fn a_directory_is_not_replaced_by_a_file() {
    for forge in [ForgeKind::GitHub, ForgeKind::Gitea] {
        let (_server, repo, state) = fake(forge, State::default()).await;
        let err = repo
            .commit_files(&request(vec![write("dir", b"a")]))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::Validation(m) if m.contains("directory")),
            "{forge}: {err:?}"
        );
        assert!(state.lock().unwrap().writes.is_empty(), "{forge}");
    }
    let (_server, repo, _) = fake(ForgeKind::GitHub, State::default()).await;
    let below = request(vec![write("run.sh/a", b"a")]);
    let err = repo.commit_files(&below).await.unwrap_err();
    assert!(
        matches!(&err, Error::Validation(m) if m.contains("run.sh")),
        "{err:?}"
    );
}

#[tokio::test]
async fn bad_requests_are_refused_without_a_request() {
    let (server, repo, _) = fake(ForgeKind::GitHub, State::default()).await;
    let mut bad = vec![request(vec![])];
    for path in [
        "",
        "/a",
        "a/",
        "a//b",
        "../a",
        "a/./b",
        ".git/config",
        "a/.GIT/b",
        "a\0",
    ] {
        bad.push(request(vec![write(path, b"")]));
    }
    bad.push(request(vec![write("a", b""), delete("a")]));
    bad.push(request(vec![delete("a"), write("a/b/c", b"")]));
    for edit in [
        |r: &mut CommitFiles| r.branch.clear(),
        |r: &mut CommitFiles| r.message = " ".into(),
        |r: &mut CommitFiles| r.expected_head_sha.clear(),
        |r: &mut CommitFiles| r.expected_head_sha = "main".into(),
    ] {
        let mut req = sync();
        edit(&mut req);
        bad.push(req);
    }
    for req in bad {
        let err = repo.commit_files(&req).await.unwrap_err();
        assert!(matches!(err, Error::Validation(_)), "{req:?}: {err:?}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn other_forges_say_that_it_is_not_supported() {
    let repo = open_url("https://bitbucket.org/acme/app", ClientOptions::default()).unwrap();
    let err = repo.commit_files(&sync()).await.unwrap_err();
    assert!(matches!(
        err,
        Error::NotSupported {
            feature: "commit_files",
            ..
        }
    ));
}
