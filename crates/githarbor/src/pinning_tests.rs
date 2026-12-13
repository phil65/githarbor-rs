//! `expected_head_sha` on every forge, against a small fake of each: it has one pull request whose
//! head can move, and it compares the head in a write as the forge does.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::{
    ClientOptions, Error, ForgeKind, MergePullRequest, Repository, ReviewEvent, SubmitReview,
    open_url,
};

const OLD: &str = "0123456789abcdef0123456789abcdef01234567";
const NEW: &str = "fedcba9876543210fedcba9876543210fedcba98";

/// One write of a fake forge.
#[derive(Clone, Copy)]
struct Write {
    verb: &'static str,
    route: &'static str,
    answer: fn() -> Value,
    /// Where the request names the head.
    sha: Option<&'static str>,
    /// Whether the forge refuses another head than that.
    checked: bool,
}

#[derive(Clone, Copy)]
struct Fake {
    forge: ForgeKind,
    /// `None`: the mock server's own address.
    url: Option<&'static str>,
    pull: &'static str,
    pull_body: fn(&str) -> Value,
    /// What else is read.
    other: fn(&str, &str) -> Option<Value>,
    /// How a moved head is refused.
    refusal: &'static str,
    merge: Write,
    review: Write,
}

#[derive(Default)]
struct State {
    head: String,
    /// Someone pushes just before this write arrives.
    push_before: Option<&'static str>,
    written: Vec<&'static str>,
}

fn nothing(_: &str, _: &str) -> Option<Value> {
    None
}

fn github_pull(head: &str) -> Value {
    json!({
        "number": 7, "title": "T", "state": "open", "user": { "login": "a" },
        "head": { "ref": "feat", "sha": head }, "base": { "ref": "main", "sha": OLD }
    })
}

fn azure_pull(status: &str, head: &str) -> Value {
    json!({
        "pullRequestId": 7, "title": "T", "status": status, "mergeStatus": "succeeded",
        "sourceRefName": "refs/heads/feat", "targetRefName": "refs/heads/main",
        "closedDate": "2026-07-30T17:10:35Z", "lastMergeSourceCommit": { "commitId": head }
    })
}

fn bitbucket_pull(state: &str, hash: &str) -> Value {
    json!({
        "id": 7, "title": "T", "state": state,
        "source": { "branch": { "name": "feat" }, "commit": { "hash": hash } },
        "destination": { "branch": { "name": "main" } }
    })
}

const FAKES: [Fake; 8] = [
    Fake {
        forge: ForgeKind::GitHub,
        url: Some("https://github.com/acme/app"),
        pull: "/repos/acme/app/pulls/7",
        pull_body: github_pull,
        other: nothing,
        refusal: "Head branch was modified. Review and try the merge again.",
        merge: Write {
            verb: "PUT",
            route: "/repos/acme/app/pulls/7/merge",
            answer: || json!({ "merged": true }),
            sha: Some("/sha"),
            checked: true,
        },
        review: Write {
            verb: "POST",
            route: "/repos/acme/app/pulls/7/reviews",
            answer: || json!({ "id": 1 }),
            sha: Some("/commit_id"),
            checked: false,
        },
    },
    Fake {
        forge: ForgeKind::GitLab,
        url: Some("https://gitlab.com/acme/app"),
        pull: "/projects/acme%2Fapp/merge_requests/7",
        pull_body: |head| {
            json!({
                "iid": 7, "title": "T", "state": "opened", "sha": head,
                "source_branch": "feat", "target_branch": "main"
            })
        },
        other: nothing,
        refusal: "SHA does not match HEAD of source branch: fedcba",
        merge: Write {
            verb: "PUT",
            route: "/projects/acme%2Fapp/merge_requests/7/merge",
            answer: || json!({ "state": "merged" }),
            sha: Some("/sha"),
            checked: true,
        },
        review: Write {
            verb: "POST",
            route: "/projects/acme%2Fapp/merge_requests/7/approve",
            answer: || json!({ "approved": true }),
            sha: Some("/sha"),
            checked: true,
        },
    },
    Fake {
        forge: ForgeKind::Gitea,
        url: Some("https://codeberg.org/acme/app"),
        pull: "/repos/acme/app/pulls/7",
        pull_body: github_pull,
        other: nothing,
        refusal: "head out of date",
        merge: Write {
            verb: "POST",
            route: "/repos/acme/app/pulls/7/merge",
            answer: || Value::Null,
            sha: Some("/head_commit_id"),
            checked: true,
        },
        review: Write {
            verb: "POST",
            route: "/repos/acme/app/pulls/7/reviews",
            answer: || json!({ "id": 1 }),
            sha: Some("/commit_id"),
            checked: false,
        },
    },
    Fake {
        forge: ForgeKind::GitCafe,
        url: Some("https://git.cafe/acme/app"),
        pull: "/repos/acme/app/pulls/7",
        pull_body: |head| {
            json!({
                "id": "pr_7", "number": 7, "title": "T", "state": "open", "version": 3,
                "headOid": head, "observedBaseOid": OLD, "mergeRoute": "provider",
                "sourceBranch": "feat", "targetBranch": "main"
            })
        },
        other: nothing,
        refusal: "The pull request changed",
        merge: Write {
            verb: "POST",
            route: "/repos/acme/app/pulls/7/merge",
            answer: || json!({ "id": "m1", "state": "completed", "resultOid": NEW }),
            sha: Some("/headOid"),
            checked: true,
        },
        review: Write {
            verb: "POST",
            route: "/repos/acme/app/pulls/7/reviews",
            answer: || json!({ "id": "review_1" }),
            sha: Some("/commitOid"),
            checked: true,
        },
    },
    Fake {
        forge: ForgeKind::AzureDevOps,
        url: Some("https://dev.azure.com/acme/web/_git/app"),
        pull: "/acme/web/_apis/git/repositories/app/pullRequests/7",
        pull_body: |head| azure_pull("active", head),
        other: |path, _| {
            (path == "/acme/_apis/connectionData").then(
                || json!({ "authenticatedUser": { "id": "me", "providerDisplayName": "Me" } }),
            )
        },
        refusal: "TF401192: The source branch has been modified since the last merge attempt.",
        merge: Write {
            verb: "PATCH",
            route: "/acme/web/_apis/git/repositories/app/pullRequests/7",
            answer: || azure_pull("completed", OLD),
            sha: Some("/lastMergeSourceCommit/commitId"),
            checked: true,
        },
        review: Write {
            verb: "PUT",
            route: "/acme/web/_apis/git/repositories/app/pullRequests/7/reviewers/me",
            answer: || json!({ "vote": 10 }),
            sha: None,
            checked: false,
        },
    },
    Fake {
        forge: ForgeKind::CursorOrigin,
        url: Some("https://origin.cursor.com/acme/app"),
        pull: "/repos/acme/app/pulls/7",
        pull_body: |head| {
            json!({
                "number": "7", "state": "open", "title": "T",
                "head": { "ref": "feat", "sha": head }, "base": { "ref": "main", "sha": OLD },
                "version": { "number": if head == OLD { "3" } else { "4" }, "headSha": head }
            })
        },
        other: nothing,
        refusal: "head moved",
        merge: Write {
            verb: "POST",
            route: "/repos/acme/app/pulls/7/merge",
            answer: || json!({ "mergedPullNumbers": ["7"] }),
            sha: Some("/expectedHeadSha"),
            checked: true,
        },
        review: Write {
            verb: "POST",
            route: "/repos/acme/app/pulls/7/reviews",
            answer: || json!({ "id": "rev_1", "verdict": "approve" }),
            sha: None,
            checked: false,
        },
    },
    Fake {
        forge: ForgeKind::TanStackSource,
        url: None,
        pull: "/api/v1/repos/acme/app/pulls/7",
        pull_body: |head| json!({ "number": 7, "title": "T", "state": "open", "headSha": head }),
        other: nothing,
        refusal: "The head moved",
        merge: Write {
            verb: "PUT",
            route: "/api/v1/repos/acme/app/pulls/7/merge",
            answer: || json!({ "merged": true }),
            sha: Some("/sha"),
            checked: true,
        },
        review: Write {
            verb: "POST",
            route: "/api/v1/repos/acme/app/pulls/7/reviews",
            answer: || json!({ "id": 5 }),
            sha: None,
            checked: false,
        },
    },
    Fake {
        forge: ForgeKind::Bitbucket,
        url: Some("https://bitbucket.org/acme/app"),
        pull: "/repositories/acme/app/pullrequests/7",
        // Bitbucket abbreviates the hash.
        pull_body: |head| bitbucket_pull("OPEN", &head[..12]),
        other: |path, head| {
            path.starts_with("/repositories/acme/app/commit/")
                .then(|| json!({ "hash": head }))
        },
        refusal: "",
        merge: Write {
            verb: "POST",
            route: "/repositories/acme/app/pullrequests/7/merge",
            answer: || bitbucket_pull("MERGED", &OLD[..12]),
            sha: None,
            checked: false,
        },
        review: Write {
            verb: "POST",
            route: "/repositories/acme/app/pullrequests/7/approve",
            answer: || json!({ "approved": true }),
            sha: None,
            checked: false,
        },
    },
];

impl Fake {
    fn answer(&self, request: &Request, state: &mut State) -> ResponseTemplate {
        let (verb, path) = (request.method.as_str(), request.url.path());
        let found = [("merge", self.merge), ("review", self.review)]
            .into_iter()
            .find(|(_, w)| w.verb == verb && w.route == path);
        if let Some((name, write)) = found {
            if state.push_before == Some(name) {
                state.head = NEW.to_string();
            }
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let named = write.sha.and_then(|at| body.pointer(at));
            if write.checked && named.is_some_and(|sha| sha != state.head.as_str()) {
                // GitHub's `message` and TanStack Source's `error`.
                return ResponseTemplate::new(409)
                    .set_body_json(json!({ "message": self.refusal }));
            }
            state.written.push(name);
            return ResponseTemplate::new(200).set_body_json((write.answer)());
        }
        let known = (verb == "GET" && path == self.pull)
            .then(|| (self.pull_body)(&state.head))
            .or_else(|| (self.other)(path, &state.head));
        match known {
            Some(body) => ResponseTemplate::new(200).set_body_json(body),
            None => ResponseTemplate::new(404).set_body_json(json!({ "message": "no route" })),
        }
    }

    async fn start(self, head: &str, push_before: Option<&'static str>) -> Run {
        let server = MockServer::start().await;
        let state = Arc::new(Mutex::new(State {
            head: head.to_string(),
            push_before,
            written: Vec::new(),
        }));
        let shared = state.clone();
        Mock::given(any())
            .respond_with(move |r: &Request| self.answer(r, &mut shared.lock().unwrap()))
            .mount(&server)
            .await;
        let opts = ClientOptions::default()
            .with_token("t")
            .with_cli_credentials(false)
            .with_max_retries(0);
        let repo = match self.url {
            Some(url) => open_url(url, opts.with_base_url(server.uri())),
            None => {
                let url = format!("{}/@acme/app", server.uri());
                open_url(&url, opts.with_forge(self.forge))
            }
        };
        Run {
            fake: self,
            repo: repo.unwrap(),
            server,
            state,
        }
    }
}

struct Run {
    fake: Fake,
    repo: Repository,
    server: MockServer,
    state: Arc<Mutex<State>>,
}

impl Run {
    async fn write(&self, what: &str, expected: Option<&str>) -> Result<(), Error> {
        let expected_head_sha = expected.map(str::to_string);
        if what == "merge" {
            let req = MergePullRequest {
                expected_head_sha,
                ..Default::default()
            };
            return self.repo.merge_pull_request(7, &req).await;
        }
        let mut req = SubmitReview::new(ReviewEvent::Approve, "");
        req.expected_head_sha = expected_head_sha;
        self.repo.submit_pr_review(7, &req).await.map(|_| ())
    }

    fn written(&self) -> Vec<&'static str> {
        self.state.lock().unwrap().written.clone()
    }

    /// The head that the last write of this kind named.
    async fn named(&self, what: &str) -> Option<String> {
        let write = self.fake.kind(what);
        let requests = self.server.received_requests().await.unwrap();
        let sent = requests
            .iter()
            .rfind(|r| r.method.as_str() == write.verb && r.url.path() == write.route)?;
        let body: Value = serde_json::from_slice(&sent.body).ok()?;
        body.pointer(write.sha?)?.as_str().map(str::to_string)
    }
}

impl Fake {
    fn kind(&self, what: &str) -> Write {
        if what == "merge" {
            self.merge
        } else {
            self.review
        }
    }

    /// These read the head themselves and always name it.
    fn always_names_head(&self, what: &str) -> bool {
        match self.forge {
            ForgeKind::GitCafe => true,
            ForgeKind::AzureDevOps | ForgeKind::CursorOrigin | ForgeKind::TanStackSource => {
                what == "merge"
            }
            _ => false,
        }
    }
}

#[tokio::test]
async fn the_expected_head_goes_through_also_abbreviated() {
    for fake in FAKES {
        for what in ["merge", "review"] {
            for expected in [OLD, &OLD.to_uppercase(), &OLD[..7], &OLD[..12]] {
                let run = fake.start(OLD, None).await;
                let result = run.write(what, Some(expected)).await;
                assert!(
                    result.is_ok(),
                    "{} {what} {expected}: {result:?}",
                    fake.forge
                );
                assert_eq!(run.written(), [what], "{}", fake.forge);
                if fake.kind(what).sha.is_some() {
                    assert_eq!(
                        run.named(what).await.as_deref(),
                        Some(OLD),
                        "{}",
                        fake.forge
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn nothing_is_written_when_the_head_moved_before() {
    for fake in FAKES {
        for what in ["merge", "review"] {
            for expected in [OLD, &OLD[..7]] {
                let run = fake.start(NEW, None).await;
                let error = run.write(what, Some(expected)).await.unwrap_err();
                assert!(
                    matches!(&error, Error::HeadMoved { expected: e, actual: Some(a) }
                        if e == expected && a == NEW),
                    "{} {what}: {error:?}",
                    fake.forge
                );
                assert!(run.written().is_empty(), "{} {what}", fake.forge);
            }
        }
    }
}

#[tokio::test]
async fn a_push_right_before_the_write_is_refused_by_the_forge() {
    for fake in FAKES {
        for what in ["merge", "review"] {
            if !fake.kind(what).checked {
                continue;
            }
            let run = fake.start(OLD, Some(what)).await;
            let error = run.write(what, Some(OLD)).await.unwrap_err();
            assert!(
                matches!(&error, Error::HeadMoved { expected, actual: Some(a) }
                    if expected == OLD && a == NEW),
                "{} {what}: {error:?}",
                fake.forge
            );
            assert!(run.written().is_empty(), "{} {what}", fake.forge);
        }
    }
}

#[tokio::test]
async fn without_an_expectation_nothing_changes() {
    for fake in FAKES {
        for what in ["merge", "review"] {
            let run = fake.start(NEW, None).await;
            run.write(what, None).await.unwrap();
            let named = fake.always_names_head(what).then(|| NEW.to_string());
            assert_eq!(run.named(what).await, named, "{} {what}", fake.forge);
            // A refusal keeps its own words.
            if named.is_some() {
                let run = fake.start(OLD, Some(what)).await;
                let error = run.write(what, None).await.unwrap_err();
                assert!(
                    matches!(&error, Error::Validation(m) if m.contains(fake.refusal)),
                    "{} {what}: {error:?}",
                    fake.forge
                );
            }
        }
    }
}

#[tokio::test]
async fn anything_but_a_sha_is_refused_before_a_write() {
    for fake in FAKES {
        for what in ["merge", "review"] {
            let run = fake.start(OLD, None).await;
            for bad in ["", "012345", "main", "HEAD~12"] {
                let error = run.write(what, Some(bad)).await.unwrap_err();
                assert!(
                    matches!(error, Error::Validation(_)),
                    "{} {what} '{bad}': {error:?}",
                    fake.forge
                );
            }
            assert!(run.written().is_empty(), "{} {what}", fake.forge);
        }
    }
}

/// Gitly does not say which commit is the head, so the check cannot be made.
#[tokio::test]
async fn gitly_refuses_an_expected_head() {
    let server = MockServer::start().await;
    let opts = ClientOptions::default()
        .with_token("t")
        .with_cli_credentials(false)
        .with_base_url(server.uri());
    let repo = open_url("https://gitly.org/acme/app", opts).unwrap();
    let req = SubmitReview::new(ReviewEvent::Approve, "").with_expected_head(OLD);
    let error = repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(matches!(error, Error::NotSupported { .. }), "{error:?}");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn gitlab_notes_compare_the_head_themselves() {
    let gitlab = FAKES[1];
    for event in [ReviewEvent::Comment, ReviewEvent::RequestChanges] {
        let run = gitlab.start(NEW, None).await;
        let req = SubmitReview::new(event, "text").with_expected_head(OLD);
        let error = run.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert!(matches!(error, Error::HeadMoved { .. }), "{error:?}");
        let requests = run.server.received_requests().await.unwrap();
        assert!(requests.iter().all(|r| r.method.as_str() == "GET"));
    }
}

#[tokio::test]
async fn bitbucket_names_the_new_head_when_the_refs_changed_during_the_merge() {
    let server = MockServer::start().await;
    let head = Arc::new(Mutex::new(OLD));
    Mock::given(any())
        .respond_with(move |r: &Request| {
            let mut head = head.lock().unwrap();
            if r.method.as_str() == "POST" {
                *head = NEW;
                return ResponseTemplate::new(409)
                    .set_body_json(json!({ "error": { "message": "refs changed" } }));
            }
            ResponseTemplate::new(200).set_body_json(bitbucket_pull("OPEN", *head))
        })
        .mount(&server)
        .await;
    let opts = ClientOptions::default()
        .with_token("t")
        .with_cli_credentials(false)
        .with_base_url(server.uri());
    let repo = open_url("https://bitbucket.org/acme/app", opts).unwrap();
    let req = MergePullRequest {
        expected_head_sha: Some(OLD.into()),
        ..Default::default()
    };
    let error = repo.merge_pull_request(7, &req).await.unwrap_err();
    assert!(
        matches!(&error, Error::HeadMoved { actual: Some(a), .. } if a == NEW),
        "{error:?}"
    );
}
