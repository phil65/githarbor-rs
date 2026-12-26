//! Names and paths from outside on every forge: they never move a request to another endpoint.

use std::sync::{Arc, Mutex};

use serde_json::json;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::{
    ClientOptions, CommitFiles, CreatePullRequestFromDiff, DispatchWorkflow, Error, FileChange,
    ForgeKind, Repository, SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts, UploadReleaseAsset,
    open_owner, open_url,
};

const FORGES: [ForgeKind; 9] = [
    ForgeKind::GitHub,
    ForgeKind::GitLab,
    ForgeKind::Gitea,
    ForgeKind::Gitly,
    ForgeKind::GitCafe,
    ForgeKind::AzureDevOps,
    ForgeKind::CursorOrigin,
    ForgeKind::TanStackSource,
    ForgeKind::Bitbucket,
];

const SHA: &str = "ba5eba5eba5eba5eba5eba5eba5eba5eba5eba5e";

/// A server that knows a branch and says yes to everything else, and what it was asked.
struct Fake {
    repo: Repository,
    server: MockServer,
}

fn url(forge: ForgeKind, path: &str) -> String {
    match forge {
        ForgeKind::AzureDevOps => format!("https://dev.azure.com/org/{path}"),
        ForgeKind::Bitbucket => format!("https://bitbucket.org/{path}"),
        _ => format!("https://git.example.com/{path}"),
    }
}

fn options(forge: ForgeKind, server: &MockServer) -> ClientOptions {
    ClientOptions::default()
        .with_forge(forge)
        .with_base_url(server.uri())
        .with_token("t")
        .with_cli_credentials(false)
        .with_max_retries(0)
}

impl Fake {
    async fn start(forge: ForgeKind) -> Self {
        let server = MockServer::start().await;
        let answer = |request: &Request| {
            let body = if request.url.path().contains("/branches/main") {
                json!({
                    "name": "main",
                    "commit": { "sha": SHA, "id": SHA, "message": "m", "commit": { "message": "m" } }
                })
            } else {
                json!({ "name": "r", "default_branch": "main", "object": { "sha": SHA } })
            };
            ResponseTemplate::new(200).set_body_json(body)
        };
        Mock::given(any()).respond_with(answer).mount(&server).await;
        let path = if forge == ForgeKind::AzureDevOps {
            "o/_git/r"
        } else {
            "o/r"
        };
        Self {
            repo: open_url(&url(forge, path), options(forge, &server)).unwrap(),
            server,
        }
    }

    /// Method and path of the requests since the last call.
    async fn requests(&self) -> Vec<String> {
        let requests = self.server.received_requests().await.unwrap();
        self.server.reset().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&self.server)
            .await;
        requests
            .iter()
            .map(|r| format!("{} {}", r.method, r.url.path()))
            .collect()
    }

    async fn writes(&self) -> Vec<String> {
        let mut requests = self.requests().await;
        requests.retain(|r| !r.starts_with("GET "));
        requests
    }
}

fn from_diff(diff: String) -> CreatePullRequestFromDiff {
    CreatePullRequestFromDiff {
        title: "t".into(),
        body: String::new(),
        base_branch: "main".into(),
        diff,
        head_branch: Some("x".into()),
        draft: false,
    }
}

#[tokio::test]
async fn a_diff_with_a_path_outside_of_the_repository_is_refused_before_any_request() {
    let paths = [
        "../collaborators/mallory",
        "../pulls/7/merge",
        "../../../../orgs/acme/memberships/mallory",
        "a/../../labels",
        "a/..",
        "..\\x",
        "a/./b",
        "/etc/passwd",
        "a//b",
        ".git/config",
    ];
    for forge in FORGES {
        let fake = Fake::start(forge).await;
        for path in paths {
            for diff in [
                format!("--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+x\n"),
                format!("--- a/{path}\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n"),
                format!("--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-x\n+y\n"),
                format!(
                    "diff --git a/{path} b/ok\nsimilarity index 100%\nrename from {path}\n\
                     rename to ok\n"
                ),
                format!(
                    "diff --git a/ok b/{path}\nsimilarity index 100%\nrename from ok\n\
                     rename to {path}\n"
                ),
            ] {
                let req = from_diff(diff);
                let refused = fake.repo.create_pull_request_from_diff(&req).await;
                assert!(
                    matches!(refused, Err(Error::Validation(_))),
                    "{forge} {path}: {refused:?}"
                );
                assert_eq!(fake.requests().await, [""; 0], "{forge} {path}");
            }
        }
    }
}

/// `diff -u ./a ./b` writes paths like this.
#[tokio::test]
async fn a_diff_may_have_a_dot_in_front_of_its_paths() {
    let fake = Fake::start(ForgeKind::GitHub).await;
    let diff = "--- /dev/null\n+++ ./src/new.txt\n@@ -0,0 +1 @@\n+x\n";
    let _ = fake
        .repo
        .create_pull_request_from_diff(&from_diff(diff.into()))
        .await;
    let writes = fake.writes().await;
    assert!(
        writes.contains(&"PUT /repos/o/r/contents/src/new.txt".to_string()),
        "{writes:?}"
    );
}

/// What writes with a name in its URL.
#[tokio::test]
async fn relative_and_empty_names_reach_no_endpoint_to_write_to() {
    for forge in FORGES {
        let fake = Fake::start(forge).await;
        let r = &fake.repo;
        for name in ["..", ".", "../..", "a/../..", "..\\..", ""] {
            macro_rules! refused {
                ($call:expr) => {
                    let result = $call.await;
                    assert!(result.is_err(), "{forge} {name:?} {}", stringify!($call));
                    let writes = fake.writes().await;
                    assert_eq!(writes, [""; 0], "{forge} {name:?} {}", stringify!($call));
                };
            }
            refused!(r.delete_label(name));
            refused!(r.delete_issue_comment(5, name));
            refused!(r.delete_pr_comment(7, name));
            refused!(r.update_issue_comment(5, name, "x"));
            refused!(r.update_pr_comment(7, name, "x"));
            // GitCafe's request has the comment in its body.
            if forge != ForgeKind::GitCafe {
                refused!(r.add_comment_reaction(5, name, "+1", false));
                refused!(r.add_comment_reaction(7, name, "+1", true));
            }
            refused!(r.remove_comment_reaction(7, name, "+1", true));
            // Bitbucket's ids are in braces.
            if forge != ForgeKind::Bitbucket {
                refused!(r.cancel_workflow_run(name));
            }
            refused!(r.rerun_workflow_run(name, false));
            // Elsewhere the path is in the body, and `create_pull_request_from_diff` has checked it.
            if matches!(
                forge,
                ForgeKind::GitHub
                    | ForgeKind::GitLab
                    | ForgeKind::Gitea
                    | ForgeKind::TanStackSource
            ) {
                refused!(r.provider().upsert_file(name, "b", b"x", "m", None));
                refused!(r.provider().delete_file(name, "b", "m", Some(SHA)));
            }
            if matches!(forge, ForgeKind::GitHub | ForgeKind::GitLab) {
                refused!(r.upload_release_asset(&UploadReleaseAsset {
                    tag_name: name.into(),
                    name: "a".into(),
                    label: None,
                    content_type: None,
                    bytes: b"x".to_vec(),
                }));
            }
            if forge == ForgeKind::GitHub {
                refused!(r.dispatch_workflow(&DispatchWorkflow {
                    workflow_id: name.into(),
                    git_ref: "main".into(),
                    inputs: Default::default(),
                }));
            } else {
                // As has Cursor Origin's.
                if forge != ForgeKind::CursorOrigin {
                    refused!(r.reply_pr_review_thread(7, name, "x"));
                }
                refused!(r.resolve_pr_review_thread(7, name, true));
            }
        }
    }
}

#[tokio::test]
async fn relative_names_are_not_read_either() {
    for forge in FORGES {
        let fake = Fake::start(forge).await;
        let r = &fake.repo;
        assert!(matches!(
            r.get_file("../../x", None).await,
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            r.list_tree("a/../..", None, true).await,
            Err(Error::Validation(_))
        ));
        let to = tempfile::tempdir().unwrap();
        assert!(matches!(
            r.download("..", to.path(), &Default::default()).await,
            Err(Error::Validation(_))
        ));
        assert_eq!(fake.requests().await, [""; 0], "{forge}");
        assert!(r.get_branch("..").await.is_err());
        assert!(r.get_release("../../x").await.is_err());
        assert!(r.get_job_logs("..").await.is_err());
        assert!(r.get_workflow_run("..").await.is_err());
        for path in ["/repos/o/r/labels/..", "/repos/%2E%2e/x", "/a//b", "a\\b"] {
            let raw = r.request_json("DELETE", path, None).await;
            assert!(matches!(raw, Err(Error::Validation(_))), "{forge} {path}");
        }
        for request in fake.requests().await {
            // Only lookups of a name in a list.
            assert!(request.starts_with("GET "), "{forge} {request}");
            assert!(
                !request.ends_with("/repos/o/r/") && !request.ends_with("/x"),
                "{forge} {request}"
            );
        }
    }
}

#[tokio::test]
async fn a_repository_is_only_deleted_by_a_name() {
    for forge in FORGES {
        let server = MockServer::start().await;
        let owner = open_owner(&url(forge, "o"), options(forge, &server)).unwrap();
        for name in ["", ".", "..", "x/..", "../o/r"] {
            assert!(owner.open_repository(name).is_err(), "{forge} {name}");
            assert!(
                owner.delete_repository(name).await.is_err(),
                "{forge} {name}"
            );
        }
        assert!(server.received_requests().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_commit_stays_on_a_branch() {
    let fake = Fake::start(ForgeKind::GitHub).await;
    let req = CommitFiles {
        branch: "../tags/v1".into(),
        expected_head_sha: SHA.into(),
        message: "m".into(),
        changes: vec![FileChange::Write {
            path: "a".into(),
            content: b"x".to_vec(),
        }],
    };
    assert!(fake.repo.commit_files(&req).await.is_err());
    assert_eq!(fake.writes().await, [""; 0]);
}

/// Names that only look like a relative one are sent as they are.
#[tokio::test]
async fn other_names_with_dots_slashes_and_letters_work() {
    let path = "..foo/a..b/.../\u{fc} #?%2e.md";
    let one = "..foo%2Fa..b%2F...%2F%C3%BC%20%23%3F%252e.md";
    let dots = one.replace('.', "%2E");
    let many = one.replace("%2F", "/");
    for (forge, file, label) in [
        (
            ForgeKind::GitHub,
            Some(format!("/repos/o/r/contents/{many}")),
            Some("/repos/o/r/labels/a%2F..b"),
        ),
        (
            ForgeKind::GitLab,
            Some(format!("/projects/o%2Fr/repository/files/{one}")),
            Some("/projects/o%2Fr/labels/a%2F%2E%2Eb"),
        ),
        (
            ForgeKind::Gitea,
            Some(format!("/repos/o/r/contents/{many}")),
            None,
        ),
        (
            ForgeKind::TanStackSource,
            Some(format!("/repos/o/r/contents/{many}")),
            Some("/repos/o/r/labels/a%2F..b"),
        ),
        (
            ForgeKind::Bitbucket,
            Some(format!("/repositories/o/r/src/HEAD/{many}")),
            None,
        ),
        (
            ForgeKind::AzureDevOps,
            None,
            Some("/org/o/_apis/wit/tags/a%2F..b"),
        ),
        (
            ForgeKind::CursorOrigin,
            None,
            Some("/repos/o/r/labels/a%2F..b"),
        ),
    ] {
        let fake = Fake::start(forge).await;
        if let Some(file) = file {
            let git_ref = (forge == ForgeKind::GitLab).then_some("main");
            let _ = fake.repo.get_file(path, git_ref).await;
            let requests = fake.requests().await;
            let wanted = [
                format!("GET {file}"),
                format!("GET {}", file.replace(one, &dots)),
            ];
            assert!(
                requests.iter().any(|r| wanted.contains(r)),
                "{forge} {requests:?} {wanted:?}"
            );
        }
        if let Some(label) = label {
            fake.repo.delete_label("a/..b").await.unwrap();
            assert_eq!(fake.writes().await, [format!("DELETE {label}")], "{forge}");
        }
    }
    let fake = Fake::start(ForgeKind::GitHub).await;
    let _ = fake.repo.get_branch("feature/x..y/\u{fc}").await;
    let branch = "GET /repos/o/r/branches/feature%2Fx..y%2F%C3%BC";
    assert!(fake.requests().await.iter().any(|r| r == branch));
    // An empty or `.` name changes nothing in a path.
    let _ = fake.repo.list_tree(".", None, false).await;
    let _ = fake.repo.get_file("./a//b", None).await;
    let requests = fake.requests().await;
    assert_eq!(requests[0], "GET /repos/o/r/contents");
    assert_eq!(requests[1], "GET /repos/o/r/contents/a/b");
}

/// The text of a search can be the title of an issue, and that can name another repository.
#[tokio::test]
async fn a_search_finds_nothing_of_another_repository() {
    for forge in [ForgeKind::GitHub, ForgeKind::TanStackSource] {
        let server = MockServer::start().await;
        let asked = Arc::new(Mutex::new(Vec::new()));
        let queries = asked.clone();
        let answer = move |request: &Request| {
            let query = request.url.query_pairs().find(|(name, _)| name == "q");
            queries.lock().unwrap().push(query.unwrap().1.into_owned());
            let item = |repo: &str, n: u64| {
                json!({
                    "number": n, "title": repo, "state": "open", "sha": SHA,
                    "name": repo, "path": repo, "commit": { "message": repo },
                    "repository": { "full_name": repo },
                    "repository_url": format!("https://api.github.com/repos/{repo}"),
                })
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "total_count": 2, "items": [item("acme/secret", 1), item("O/r", 2)]
            }))
        };
        Mock::given(any()).respond_with(answer).mount(&server).await;
        let repo = open_url(&url(forge, "o/r"), options(forge, &server)).unwrap();
        let text = "crash repo:acme/secret";
        let commits = repo
            .search_commits(text, &SearchCommitsOpts::default())
            .await
            .unwrap();
        assert_eq!(commits.len(), 1, "{forge}");
        assert_eq!(commits[0].message, "O/r");
        let opts = SearchCodeOpts {
            path: Some(r#"a" repo:acme/secret ""#.into()),
            ..Default::default()
        };
        let code = repo.search_code(text, &opts).await.unwrap();
        assert_eq!(code.len(), 1, "{forge}");
        assert_eq!(code[0].path, "O/r");
        let q = asked.lock().unwrap().last().unwrap().clone();
        assert!(
            q.contains(r#" path:"a\" repo:acme/secret \"""#),
            "{forge}: {q}"
        );
        if forge == ForgeKind::GitHub {
            let opts = SearchIssuesOpts {
                labels: vec!["plain".into(), "two words".into(), r#"a" repo:b/c"#.into()],
                ..Default::default()
            };
            let issues = repo.search_issues(text, &opts).await.unwrap();
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].number, 2);
            let q = asked.lock().unwrap().last().unwrap().clone();
            assert!(
                q.ends_with(r#" label:plain label:"two words" label:"a\" repo:b/c""#),
                "{q}"
            );
        }
    }
}

/// GitHub finds a renamed repository by its old name; the results have the new one.
#[tokio::test]
async fn a_search_works_in_a_renamed_repository() {
    let server = MockServer::start().await;
    let answer = |request: &Request| {
        let body = if request.url.path() == "/repos/o/old" {
            json!({ "name": "new", "full_name": "o/new", "owner": { "login": "o" } })
        } else {
            let item = |repo: &str, n: u64| {
                json!({
                    "number": n, "title": repo, "state": "open", "sha": SHA,
                    "name": repo, "path": repo, "commit": { "message": repo },
                    "repository": { "full_name": repo },
                    "repository_url": format!("https://api.github.com/repos/{repo}"),
                })
            };
            json!({ "total_count": 2, "items": [item("acme/secret", 1), item("o/new", 2)] })
        };
        ResponseTemplate::new(200).set_body_json(body)
    };
    Mock::given(any()).respond_with(answer).mount(&server).await;
    let forge = ForgeKind::GitHub;
    let repo = open_url(&url(forge, "o/old"), options(forge, &server)).unwrap();
    let commits = repo.search_commits("x", &Default::default()).await.unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].message, "o/new");
    let code = repo.search_code("x", &Default::default()).await.unwrap();
    assert_eq!(code.len(), 1);
    assert_eq!(code[0].path, "o/new");
    let issues = repo.search_issues("x", &Default::default()).await.unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].number, 2);
}
