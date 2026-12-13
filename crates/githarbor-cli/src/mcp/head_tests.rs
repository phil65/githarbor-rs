//! Merges and approvals only of a head that this server has shown, against a fake GitHub whose pull
//! request #7 can get a push at any time.

use std::sync::{Arc, Mutex};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;

const OLD: &str = "0123456789abcdef0123456789abcdef01234567";
const NEW: &str = "fedcba9876543210fedcba9876543210fedcba98";

#[derive(Default)]
struct Forge {
    head: &'static str,
    /// Push just before the diff or the files are read.
    push_before_content: bool,
    head_unreadable: bool,
    /// `files` or `diff`: it cannot be read.
    missing: &'static str,
    merged: u32,
    /// Bodies of the reviews.
    reviews: Vec<Value>,
}

fn pull(head: &str) -> Value {
    json!({
        "number": 7, "title": "T", "state": "open", "head": { "ref": "feat", "sha": head },
        "base": { "ref": "main", "sha": OLD }, "user": { "login": "a" }
    })
}

impl Forge {
    fn answer(&mut self, r: &Request) -> ResponseTemplate {
        let ok = |body: Value| ResponseTemplate::new(200).set_body_json(body);
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let wants_diff = r
            .headers
            .get("accept")
            .is_some_and(|a| a.to_str().unwrap().contains("diff"));
        let route = r.url.path().to_lowercase();
        let boom = || ResponseTemplate::new(500).set_body_json(json!({ "message": "boom" }));
        match (r.method.as_str(), route.as_str()) {
            ("GET", "/repos/acme/app/pulls/7") if wants_diff && self.missing == "diff" => boom(),
            ("GET", "/repos/acme/app/pulls/7/files") if self.missing == "files" => boom(),
            ("GET", "/repos/acme/app/pulls/7") if wants_diff => {
                self.before_content();
                ResponseTemplate::new(200).set_body_string("+code\n")
            }
            ("GET", "/repos/acme/app/pulls/7/files") => {
                self.before_content();
                ok(
                    json!([{ "filename": "a.rs", "status": "modified", "additions": 1, "deletions": 0 }]),
                )
            }
            ("GET", "/repos/acme/app/pulls/7") if self.head_unreadable => {
                ResponseTemplate::new(404).set_body_json(json!({ "message": "gone" }))
            }
            ("GET", "/repos/acme/app/pulls/7") => ok(pull(self.head)),
            ("GET", "/repos/acme/app/pulls") => ok(json!([pull(self.head)])),
            ("PUT", "/repos/acme/app/pulls/7/merge") => {
                if body.get("sha").is_some_and(|sha| sha != self.head) {
                    return ResponseTemplate::new(409)
                        .set_body_json(json!({ "message": "Head branch was modified." }));
                }
                self.merged += 1;
                ok(json!({ "merged": true }))
            }
            ("POST", "/repos/acme/app/pulls/7/reviews") => {
                self.reviews.push(body);
                ok(json!({ "id": 1 }))
            }
            _ => ResponseTemplate::new(404).set_body_json(json!({ "message": "no route" })),
        }
    }

    fn before_content(&mut self) {
        if self.push_before_content {
            self.head = NEW;
        }
    }
}

struct Session {
    mcp: GitHarborMcp,
    forge: Arc<Mutex<Forge>>,
    _server: MockServer,
}

fn args<T: DeserializeOwned>(value: Value) -> Parameters<T> {
    Parameters(serde_json::from_value(value).unwrap())
}

impl Session {
    async fn start(repo: &str) -> Self {
        let server = MockServer::start().await;
        let forge = Arc::new(Mutex::new(Forge {
            head: OLD,
            ..Default::default()
        }));
        let shared = forge.clone();
        Mock::given(any())
            .respond_with(move |r: &Request| shared.lock().unwrap().answer(r))
            .mount(&server)
            .await;
        let opts = ClientOptions::default()
            .with_base_url(server.uri())
            .with_cli_credentials(false)
            .with_max_retries(0);
        Self {
            mcp: GitHarborMcp::new(Some(repo.into()), opts),
            forge,
            _server: server,
        }
    }

    fn set(&self, change: impl FnOnce(&mut Forge)) {
        change(&mut self.forge.lock().unwrap());
    }

    async fn merge(&self, mut extra: Value) -> Result<String, ToolError> {
        extra["number"] = json!(7);
        self.mcp.merge_pull_request(args(extra)).await
    }

    async fn review(&self, event: &str, mut extra: Value) -> Result<String, ToolError> {
        extra["number"] = json!(7);
        extra["event"] = json!(event);
        extra["body"] = json!("text");
        self.mcp.submit_pr_review(args(extra)).await
    }

    /// Merges and reviews that arrived.
    fn writes(&self) -> (u32, usize) {
        let forge = self.forge.lock().unwrap();
        (forge.merged, forge.reviews.len())
    }

    async fn read_with(&self, tool: &str) {
        let pr = || json!({ "number": 7 });
        match tool {
            "get_pull_request" => self.mcp.get_pull_request(args(pr())).await,
            "get_pr_context" => self.mcp.get_pr_context(args(pr())).await,
            "get_pr_diff" => self.mcp.get_pr_diff(args(pr())).await,
            "list_pr_files" => self.mcp.list_pr_files(args(pr())).await,
            "workspace_current_pr" => self.mcp.workspace_current_pr(args(json!({}))).await,
            "get_workspace_brief" => self.mcp.get_workspace_brief(args(json!({}))).await,
            other => panic!("unknown tool {other}"),
        }
        .unwrap_or_else(|e| panic!("{tool}: {e}"));
    }
}

const REPO: &str = "https://github.com/acme/app";

/// Read, pushed, refused, read again, accepted.
async fn a_read_allows_exactly_what_it_showed(session: &Session, tool: &str) {
    session.read_with(tool).await;
    session.set(|f| f.head = NEW);
    for refused in [
        session.merge(json!({})).await,
        session.review("approve", json!({})).await,
    ] {
        let error = refused.unwrap_err();
        assert!(
            error.0.contains(OLD) && error.0.contains(NEW),
            "{tool}: {error}"
        );
    }
    assert_eq!(session.writes(), (0, 0), "{tool}");
    session.read_with(tool).await;
    session.review("approve", json!({})).await.unwrap();
    session.merge(json!({})).await.unwrap();
    assert_eq!(session.writes(), (1, 1), "{tool}");
}

#[tokio::test]
async fn every_tool_that_shows_a_pull_request_counts() {
    for tool in [
        "get_pull_request",
        "get_pr_context",
        "get_pr_diff",
        "list_pr_files",
    ] {
        let session = Session::start(REPO).await;
        a_read_allows_exactly_what_it_showed(&session, tool).await;
    }
}

/// A checkout of the branch `feat` of acme/app.
fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(dir.path())
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    };
    git(&["init", "-q", "-b", "feat"]);
    git(&["remote", "add", "origin", "git@github.com:Acme/App.git"]);
    git(&[
        "commit",
        "-q",
        "--no-gpg-sign",
        "--allow-empty",
        "-m",
        "init",
    ]);
    dir
}

#[tokio::test]
async fn the_workspace_tools_count_for_the_remote_repository() {
    let dir = workspace();
    for tool in ["workspace_current_pr", "get_workspace_brief"] {
        let session = Session::start(dir.path().to_str().unwrap()).await;
        a_read_allows_exactly_what_it_showed(&session, tool).await;
    }
}

#[tokio::test]
async fn an_unseen_head_is_refused_with_the_ways_out() {
    let session = Session::start(REPO).await;
    // A list is not a look at the code.
    session
        .mcp
        .list_pull_requests(args(json!({})))
        .await
        .unwrap();
    for refused in [
        session.merge(json!({})).await,
        session.merge(json!({ "check_head": true })).await,
        session.review("approve", json!({})).await,
    ] {
        let error = refused.unwrap_err().0;
        for way in ["get_pr_context", "expected_head_sha", "check_head=false"] {
            assert!(error.contains(way), "{error}");
        }
    }
    assert_eq!(session.writes(), (0, 0));

    let no_check = json!({ "check_head": false });
    session.review("approve", no_check.clone()).await.unwrap();
    session.merge(no_check).await.unwrap();
    assert_eq!(session.writes(), (1, 1));
    let passed = json!({ "expected_head_sha": &OLD[..10] });
    session.review("approve", passed.clone()).await.unwrap();
    session.merge(passed).await.unwrap();
    assert_eq!(session.writes(), (2, 2));
    assert_eq!(
        session.forge.lock().unwrap().reviews[1]["commit_id"],
        json!(OLD)
    );
}

#[tokio::test]
async fn a_passed_head_wins_and_contradicts_no_check() {
    let session = Session::start(REPO).await;
    session.read_with("get_pull_request").await;
    let wrong = json!({ "expected_head_sha": NEW });
    assert!(session.merge(wrong.clone()).await.is_err());
    assert!(session.review("approve", wrong.clone()).await.is_err());
    // Checked for any review when it is passed.
    assert!(session.review("comment", wrong.clone()).await.is_err());

    let both = json!({ "expected_head_sha": OLD, "check_head": false });
    for refused in [
        session.merge(both.clone()).await,
        session.review("comment", both).await,
    ] {
        assert!(refused.unwrap_err().0.contains("contradicts"));
    }
    assert_eq!(session.writes(), (0, 0));
}

#[tokio::test]
async fn plain_comments_need_no_head() {
    let session = Session::start(REPO).await;
    for event in ["comment", "request_changes"] {
        session.review(event, json!({})).await.unwrap();
    }
    // Also not the remembered one.
    session.read_with("get_pull_request").await;
    session.set(|f| f.head = NEW);
    session.review("comment", json!({})).await.unwrap();
    assert_eq!(session.writes(), (0, 3));
}

#[tokio::test]
async fn a_push_while_the_diff_is_read_does_not_count_as_seen() {
    for tool in ["get_pr_diff", "list_pr_files"] {
        let session = Session::start(REPO).await;
        session.set(|f| f.push_before_content = true);
        session.read_with(tool).await;
        let error = session.merge(json!({})).await.unwrap_err();
        assert!(error.0.contains(NEW), "{tool}: {error}");
        assert_eq!(session.writes(), (0, 0));
    }
}

#[tokio::test]
async fn an_unreadable_head_does_not_fail_the_read() {
    let session = Session::start(REPO).await;
    session.set(|f| f.head_unreadable = true);
    session.read_with("get_pr_diff").await;
    session.read_with("list_pr_files").await;
    let error = session.merge(json!({})).await.unwrap_err();
    assert!(error.0.contains("was not shown"), "{error}");
}

#[tokio::test]
async fn the_resolved_repository_counts_not_its_spelling() {
    let session = Session::start(REPO).await;
    let other_spelling = json!({ "number": 7, "repo": "git@github.com:ACME/App.git" });
    session
        .mcp
        .get_pull_request(args(other_spelling))
        .await
        .unwrap();
    session.merge(json!({})).await.unwrap();
    // The same name on another forge is another repository.
    let error = session
        .merge(json!({ "repo": "https://codeberg.org/acme/app" }))
        .await
        .unwrap_err();
    assert!(error.0.contains("was not shown"), "{error}");
}

fn line_comments(count: usize) -> Value {
    let comment = json!({ "path": "a.rs", "line": 3, "start_line": 2, "side": "old", "body": "x" });
    json!({ "comments": vec![comment; count] })
}

#[tokio::test]
async fn line_comments_need_a_head_that_was_seen() {
    let session = Session::start(REPO).await;
    for event in ["comment", "request_changes"] {
        let error = session.review(event, line_comments(1)).await.unwrap_err();
        assert!(error.0.contains("was not shown"), "{error}");
    }
    session.read_with("get_pr_diff").await;
    session.review("comment", line_comments(1)).await.unwrap();
    let sent = session.forge.lock().unwrap().reviews[0].clone();
    assert_eq!(sent["commit_id"], json!(OLD));
    assert_eq!(
        sent["comments"],
        json!([{
            "path": "a.rs", "line": 3, "side": "LEFT", "body": "x",
            "start_line": 2, "start_side": "LEFT"
        }])
    );
    session.set(|f| f.head = NEW);
    let error = session
        .review("comment", line_comments(1))
        .await
        .unwrap_err();
    assert!(error.0.contains(NEW), "{error}");
    let mut unchecked = line_comments(1);
    unchecked["check_head"] = json!(false);
    session.review("comment", unchecked).await.unwrap();
    assert_eq!(session.writes(), (0, 2));
}

#[tokio::test]
async fn line_comments_are_limited_and_strict() {
    let session = Session::start(REPO).await;
    session.read_with("get_pr_diff").await;
    session.review("comment", line_comments(50)).await.unwrap();
    let error = session
        .review("comment", line_comments(51))
        .await
        .unwrap_err();
    assert!(error.0.contains("at most 50"), "{error}");
    // A misspelled range would otherwise become a comment on one line.
    let misspelled = json!({
        "number": 7, "event": "comment", "body": "",
        "comments": [{ "path": "a.rs", "line": 3, "startLine": 2, "body": "x" }]
    });
    assert!(serde_json::from_value::<SubmitReviewParam>(misspelled).is_err());
}

#[tokio::test]
async fn an_explicit_check_is_never_skipped() {
    let session = Session::start(REPO).await;
    for event in ["comment", "request_changes"] {
        let check = json!({ "check_head": true });
        let error = session.review(event, check).await.unwrap_err();
        assert!(error.0.contains("was not shown"), "{event}: {error}");
    }
    session.read_with("get_pull_request").await;
    session.set(|f| f.head = NEW);
    let check = json!({ "check_head": true });
    let error = session.review("comment", check.clone()).await.unwrap_err();
    assert!(error.0.contains(NEW), "{error}");
    session.read_with("get_pull_request").await;
    session.review("comment", check).await.unwrap();
    assert_eq!(session.writes(), (0, 1));
}

#[tokio::test]
async fn resources_and_prompts_count_as_shown() {
    let prompt = |name: &str, args: Value| {
        let Value::Object(args) = args else {
            unreachable!("an object")
        };
        rmcp::model::GetPromptRequestParams::new(name.to_string()).with_arguments(args)
    };
    let number = || json!({ "number": "7" });

    let session = Session::start(REPO).await;
    resources::read_uri(&session.mcp, "githarbor://pr/7")
        .await
        .unwrap();
    session.merge(json!({})).await.unwrap();
    for name in ["review-pr", "address-pr-feedback"] {
        let session = Session::start(REPO).await;
        prompts::render_prompt(&session.mcp, prompt(name, number()))
            .await
            .unwrap();
        session.review("approve", json!({})).await.unwrap();
        session.set(|f| f.head = NEW);
        let error = session.merge(json!({})).await.unwrap_err();
        assert!(error.0.contains(NEW), "{name}: {error}");
    }

    let dir = workspace();
    let path = dir.path().to_str().unwrap();
    let session = Session::start(path).await;
    resources::read_uri(&session.mcp, "githarbor://workspace/brief")
        .await
        .unwrap();
    session.merge(json!({})).await.unwrap();
    let session = Session::start(path).await;
    prompts::render_prompt(&session.mcp, prompt("workspace-brief", json!({})))
        .await
        .unwrap();
    session.merge(json!({})).await.unwrap();
}

#[tokio::test]
async fn a_context_without_its_content_does_not_count() {
    let params = |value: Value| serde_json::from_value(value).unwrap();
    for missing in ["files", "diff"] {
        let session = Session::start(REPO).await;
        session.set(|f| f.missing = missing);
        session.read_with("get_pr_context").await;
        resources::read_uri(&session.mcp, "githarbor://pr/7")
            .await
            .unwrap();
        for name in ["review-pr", "address-pr-feedback"] {
            let prompt = json!({ "name": name, "arguments": { "number": "7" } });
            prompts::render_prompt(&session.mcp, params(prompt))
                .await
                .unwrap();
        }
        let error = session.merge(json!({})).await.unwrap_err();
        assert!(error.0.contains("was not shown"), "{missing}: {error}");
        // Nobody asked for the diff.
        let files = json!({ "number": 7, "include_diff": false });
        session.mcp.get_pr_context(args(files)).await.unwrap();
        assert_eq!(session.merge(json!({})).await.is_ok(), missing == "diff");
        // The pull request itself names its head.
        session.read_with("get_pull_request").await;
        session.merge(json!({})).await.unwrap();
    }
}

/// Without the right to read the code, Gitea does not say which head its diff is of.
#[tokio::test]
async fn content_of_an_unknown_head_does_not_count() {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(|r: &Request| {
            let ok = ResponseTemplate::new(200);
            match (r.method.as_str(), r.url.path()) {
                ("GET", "/repos/acme/app/pulls/7") => ok.set_body_json(pull(NEW)),
                ("GET", "/repos/acme/app/pulls/7/files") => ok.set_body_json(json!([])),
                ("GET", "/repos/acme/app/pulls/7.diff") => ok.set_body_string("+code\n"),
                ("POST", "/repos/acme/app/pulls/7/merge") => ok,
                _ => ResponseTemplate::new(403).set_body_json(json!({ "message": "no" })),
            }
        })
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_cli_credentials(false)
        .with_max_retries(0);
    let mcp = GitHarborMcp::new(Some("https://codeberg.org/acme/app".into()), opts);
    let number = || json!({ "number": 7 });
    mcp.get_pr_diff(args(number())).await.unwrap();
    mcp.list_pr_files(args(number())).await.unwrap();
    mcp.get_pr_context(args(number())).await.unwrap();
    let error = mcp.merge_pull_request(args(number())).await.unwrap_err();
    assert!(error.0.contains("get_pull_request"), "{error}");
    mcp.get_pull_request(args(number())).await.unwrap();
    mcp.merge_pull_request(args(number())).await.unwrap();
}

/// Forgejo moves the branch first and the diff a moment later. In between, an agent that reads the
/// pull request and its diff in any order has seen the old code only.
#[tokio::test]
async fn a_diff_that_lags_behind_a_push_is_not_taken_for_the_new_head() {
    let server = MockServer::start().await;
    // The head of the diff; the branch is at NEW.
    let shown = Arc::new(Mutex::new(OLD));
    let merged = Arc::new(Mutex::new(0));
    let (diff, count) = (shown.clone(), merged.clone());
    Mock::given(any())
        .respond_with(move |r: &Request| {
            let ok = |body: Value| ResponseTemplate::new(200).set_body_json(body);
            match (r.method.as_str(), r.url.path()) {
                ("GET", "/repos/acme/app/pulls/7") => ok(pull(NEW)),
                ("GET", "/repos/acme/app/git/refs/pull/7/head") => ok(json!([{
                    "ref": "refs/pull/7/head", "object": { "sha": *diff.lock().unwrap() }
                }])),
                ("GET", "/repos/acme/app/pulls/7.diff") => {
                    ResponseTemplate::new(200).set_body_string("+code\n")
                }
                ("POST", "/repos/acme/app/pulls/7/merge") => {
                    *count.lock().unwrap() += 1;
                    ok(json!({}))
                }
                _ => ResponseTemplate::new(404),
            }
        })
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_base_url(server.uri())
        .with_cli_credentials(false);
    let mcp = GitHarborMcp::new(Some("https://codeberg.org/acme/app".into()), opts);
    let number = || json!({ "number": 7 });
    for _ in 0..2 {
        mcp.get_pr_diff(args(number())).await.unwrap();
        mcp.get_pull_request(args(number())).await.unwrap();
        mcp.get_pr_context(args(number())).await.unwrap();
        let result = mcp.merge_pull_request(args(number())).await;
        if *shown.lock().unwrap() == OLD {
            assert!(result.unwrap_err().0.contains(NEW));
            assert_eq!(*merged.lock().unwrap(), 0);
        } else {
            result.unwrap();
        }
        *shown.lock().unwrap() = NEW;
    }
    assert_eq!(*merged.lock().unwrap(), 1);
}
