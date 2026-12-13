//! Reviews with line comments on every forge: what is sent, what is refused before anything is
//! written, and what a failure in between leaves behind.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::{
    ClientOptions, CreatePullRequestReviewComment, DiffSide, Error, ForgeKind, Repository,
    ReviewEvent, ReviewLineComment, SubmitReview, open_url,
};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const NEXT: &str = "fedcba9876543210fedcba9876543210fedcba98";
const BASE: &str = "abababababababababababababababababababab";

type Answer = (u16, Value);

/// A forge that answers with a function and keeps the writes.
struct Fake {
    repo: Repository,
    server: MockServer,
}

impl Fake {
    /// `answer` gets the method, the path and the body; `None` is a 404.
    async fn start(
        url: &str,
        mut answer: impl FnMut(&str, &str, &Value) -> Option<Answer> + Send + 'static,
    ) -> Self {
        let server = MockServer::start().await;
        let answer = Arc::new(Mutex::new(move |request: &Request| -> ResponseTemplate {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let (status, body) = answer(request.method.as_str(), request.url.path(), &body)
                .unwrap_or((404, json!({ "message": "no route" })));
            ResponseTemplate::new(status).set_body_json(body)
        }));
        Mock::given(any())
            .respond_with(move |r: &Request| (answer.lock().unwrap())(r))
            .mount(&server)
            .await;
        let opts = ClientOptions::default()
            .with_token("t")
            .with_cli_credentials(false)
            .with_max_retries(0);
        let repo = if url.is_empty() {
            let url = format!("{}/@acme/app", server.uri());
            open_url(&url, opts.with_forge(ForgeKind::TanStackSource))
        } else {
            open_url(url, opts.with_base_url(server.uri()))
        };
        Self {
            repo: repo.unwrap(),
            server,
        }
    }

    /// Method, path and body of everything that was not read.
    async fn writes(&self) -> Vec<(String, String, Value)> {
        let requests = self.server.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|r| r.method.as_str() != "GET")
            .map(|r| {
                (
                    r.method.to_string(),
                    r.url.path().to_string(),
                    serde_json::from_slice(&r.body).unwrap_or_default(),
                )
            })
            .collect()
    }

    /// Like [`Fake::writes`] without the bodies, with only the end of each path.
    async fn steps(&self) -> Vec<String> {
        let writes = self.writes().await;
        writes
            .iter()
            .map(|(verb, path, _)| {
                let end = path.split("/7").nth(1).unwrap_or_default();
                format!("{verb} {end}")
            })
            .collect()
    }
}

/// One added line, a range, and a removed line.
fn comments() -> [ReviewLineComment; 3] {
    [
        ReviewLineComment::new("a.rs", 2, "one"),
        ReviewLineComment::new("a.rs", 3, "range").from_line(1),
        ReviewLineComment::new("a.rs", 2, "old").on_old_side(),
    ]
}

fn review(event: ReviewEvent, body: &str) -> SubmitReview {
    SubmitReview::new(event, body).with_comments(comments())
}

/// The parts of a [`Error::PartialReview`]: posted, drafts, unknown, text, verdict, review left.
type Parts = (
    Vec<String>,
    Vec<String>,
    usize,
    Option<bool>,
    Option<bool>,
    Option<String>,
);

#[track_caller]
fn parts(error: &Error) -> Parts {
    let Error::PartialReview {
        posted,
        drafts,
        unknown,
        total: 3,
        summary,
        verdict,
        draft_review,
        ..
    } = error
    else {
        panic!("not a partial review of 3 comments: {error:?}");
    };
    (
        posted.clone(),
        drafts.clone(),
        *unknown,
        *summary,
        *verdict,
        draft_review.clone(),
    )
}

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

const NO: Option<bool> = Some(false);
const YES: Option<bool> = Some(true);

fn github_pull() -> Value {
    json!({
        "number": 7, "title": "T", "state": "open", "user": { "login": "a" },
        "head": { "ref": "feat", "sha": HEAD }, "base": { "ref": "main", "sha": BASE }
    })
}

// --- GitHub --------------------------------------------------------------------------------

const GITHUB: &str = "https://github.com/acme/app";

#[tokio::test]
async fn github_takes_all_in_one_request() {
    let fake = Fake::start(GITHUB, |verb, path, _| match (verb, path) {
        ("GET", "/repos/acme/app/pulls/7") => Some((200, github_pull())),
        ("POST", "/repos/acme/app/pulls/7/reviews") => Some((200, json!({ "id": 1 }))),
        ("POST", "/repos/acme/app/pulls/7/comments") => Some((
            201,
            json!({ "id": 2, "body": "x", "created_at": "2026-01-01T00:00:00Z" }),
        )),
        _ => None,
    })
    .await;
    let req = review(ReviewEvent::RequestChanges, "text");
    fake.repo.submit_pr_review(7, &req).await.unwrap();
    let writes = fake.writes().await;
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].2,
        json!({
            "event": "REQUEST_CHANGES", "body": "text", "commit_id": HEAD,
            "comments": [
                { "path": "a.rs", "line": 2, "side": "RIGHT", "body": "one" },
                { "path": "a.rs", "line": 3, "side": "RIGHT", "body": "range",
                  "start_line": 1, "start_side": "RIGHT" },
                { "path": "a.rs", "line": 2, "side": "LEFT", "body": "old" }
            ]
        })
    );

    let single = CreatePullRequestReviewComment {
        number: 7,
        body: "x".into(),
        commit_id: HEAD.into(),
        path: "a.rs".into(),
        line: 4,
        start_line: Some(2),
        side: DiffSide::Old,
    };
    fake.repo.add_pr_review_comment(&single).await.unwrap();
    assert_eq!(
        fake.writes().await[1].2,
        json!({
            "path": "a.rs", "line": 4, "side": "LEFT", "body": "x", "commit_id": HEAD,
            "start_line": 2, "start_side": "LEFT"
        })
    );
}

#[tokio::test]
async fn github_says_what_it_refused() {
    let fake = Fake::start(GITHUB, |verb, _, _| match verb {
        "GET" => Some((200, github_pull())),
        _ => Some((
            422,
            json!({
                "message": "Unprocessable Entity",
                "errors": ["Line could not be resolved", { "code": "custom", "message": "other" }]
            }),
        )),
    })
    .await;
    let req = review(ReviewEvent::Comment, "");
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(
        matches!(&error, Error::Validation(m)
            if m == "Unprocessable Entity: Line could not be resolved; other"),
        "{error:?}"
    );
}

#[tokio::test]
async fn impossible_comments_never_reach_a_forge() {
    let fake = Fake::start(GITHUB, |_, _, _| None).await;
    let mut req = review(ReviewEvent::Comment, "");
    req.comments[2].line = 0;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    let single = CreatePullRequestReviewComment {
        path: "a.rs".into(),
        line: 1,
        start_line: Some(2),
        body: "x".into(),
        ..Default::default()
    };
    let error = fake.repo.add_pr_review_comment(&single).await.unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert!(fake.server.received_requests().await.unwrap().is_empty());
}

// --- Gitea and Forgejo ---------------------------------------------------------------------

async fn gitea(version: &'static str, review: Answer, kept: Value) -> Fake {
    Fake::start(
        "https://codeberg.org/acme/app",
        move |verb, path, _| match (verb, path) {
            ("GET", "/version") => Some((200, json!({ "version": version }))),
            ("GET", "/repos/acme/app/pulls/7") => Some((200, github_pull())),
            ("POST", "/repos/acme/app/pulls/7/reviews") => Some(review.clone()),
            ("GET", "/repos/acme/app/pulls/7/reviews") => Some((
                200,
                json!([{ "id": 4, "state": "APPROVED" }, { "id": 5, "state": "PENDING" }]),
            )),
            ("GET", "/repos/acme/app/pulls/7/reviews/5/comments") => Some((200, kept.clone())),
            _ => None,
        },
    )
    .await
}

#[tokio::test]
async fn forgejo_has_ranges_and_gitea_has_not() {
    let fake = gitea("16.0.0+gitea-1.22.0", (200, json!({ "id": 9 })), json!([])).await;
    let req = review(ReviewEvent::Approve, "");
    fake.repo.submit_pr_review(7, &req).await.unwrap();
    assert_eq!(
        fake.writes().await[0].2,
        json!({
            "event": "APPROVED", "body": "", "commit_id": HEAD,
            "comments": [
                { "path": "a.rs", "new_position": 2, "body": "one" },
                { "path": "a.rs", "new_position": 1, "extra_lines_count": 2, "body": "range" },
                { "path": "a.rs", "old_position": 2, "body": "old" }
            ]
        })
    );

    for version in [
        "28.4.0",
        "29.0.0+dev-444-gb6f232087a",
        "15.0.2+gitea-1.22.0",
    ] {
        let fake = gitea(version, (200, json!({ "id": 9 })), json!([])).await;
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert!(
            matches!(error, Error::NotSupported { .. }),
            "{version}: {error:?}"
        );
        let single = CreatePullRequestReviewComment {
            number: 7,
            body: "x".into(),
            path: "a.rs".into(),
            line: 4,
            start_line: Some(2),
            ..Default::default()
        };
        let error = fake.repo.add_pr_review_comment(&single).await.unwrap_err();
        assert!(
            matches!(error, Error::NotSupported { .. }),
            "{version}: {error:?}"
        );
        assert!(fake.writes().await.is_empty());
        // Single lines are fine, on both sides.
        let mut lines = req.clone();
        lines.comments.remove(1);
        fake.repo.submit_pr_review(7, &lines).await.unwrap();
    }
}

#[tokio::test]
async fn gitea_names_the_pending_comments_that_a_failure_leaves() {
    const FORGEJO: &str = "16.0.0+gitea-1.22.0";
    let failure = (500, json!({ "message": "boom" }));
    let kept = json!([
        // The user's own, with the text of one of the new ones, elsewhere or on the other side.
        { "id": 50, "path": "a.rs", "body": "one", "position": 5, "original_position": 0 },
        { "id": 51, "path": "a.rs", "body": "one", "position": 0, "original_position": 2 },
        { "id": 52, "path": "a.rs", "body": "range", "position": 1, "extra_lines_count": 0 },
        { "id": 53, "path": "a.rs", "body": "one", "position": 2, "original_position": 0 },
        { "id": 54, "path": "a.rs", "body": "range", "position": 1, "extra_lines_count": 2 }
    ]);
    let fake = gitea(FORGEJO, failure.clone(), kept.clone()).await;
    let req = review(ReviewEvent::Approve, "");
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert_eq!(
        parts(&error),
        (vec![], ids(&["53", "54"]), 0, NO, NO, Some("5".into()))
    );

    // Only the user's own: nothing of this review is there, unless it was published. There is an
    // approval without a text, and whose it is cannot be told.
    let own = json!(kept.as_array().unwrap()[..3]);
    let refusal = (422, json!({ "message": "no such line" }));
    for kept in [own, json!([])] {
        let fake = gitea(FORGEJO, failure.clone(), kept.clone()).await;
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert_eq!(parts(&error), (vec![], vec![], 3, NO, None, None));
        for other in [
            review(ReviewEvent::RequestChanges, ""),
            review(ReviewEvent::Approve, "LGTM"),
        ] {
            let error = fake.repo.submit_pr_review(7, &other).await.unwrap_err();
            assert!(matches!(error, Error::Decode { .. }), "{error:?}");
        }
        let fake = gitea(FORGEJO, refusal.clone(), kept).await;
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert!(matches!(error, Error::Validation(_)), "{error:?}");
    }

    // It cannot be read what is left.
    let blind = json!("not a list");
    let fake = gitea(FORGEJO, failure, blind.clone()).await;
    let with_text = review(ReviewEvent::RequestChanges, "text");
    let error = fake.repo.submit_pr_review(7, &with_text).await.unwrap_err();
    assert_eq!(parts(&error), (vec![], vec![], 3, None, None, None));
    // Also a review without line comments.
    let alone = SubmitReview::new(ReviewEvent::Approve, "LGTM");
    let error = fake.repo.submit_pr_review(7, &alone).await.unwrap_err();
    assert!(
        matches!(
            error,
            Error::PartialReview {
                total: 0,
                unknown: 0,
                summary: None,
                verdict: None,
                ..
            }
        ),
        "{error:?}"
    );
    // A refusal publishes nothing, but may leave the comments that it had saved.
    let fake = gitea(FORGEJO, refusal, blind).await;
    let error = fake.repo.submit_pr_review(7, &with_text).await.unwrap_err();
    assert_eq!(parts(&error), (vec![], vec![], 3, NO, NO, None));
}

// --- GitLab --------------------------------------------------------------------------------

/// State of a fake GitLab.
#[derive(Clone)]
struct GitLab {
    head: &'static str,
    /// Drafts that exist with their texts, the user's own one included.
    drafts: Vec<(u64, String)>,
    version: &'static str,
    /// Fails from this draft on.
    fail_draft: Option<u64>,
    /// Pushed while the drafts are made.
    push: bool,
    /// The draft that fails exists nevertheless.
    lose_answer: bool,
    /// The first draft is deleted elsewhere before another one fails.
    delete_elsewhere: bool,
    /// Publishing fails after this many drafts.
    fail_publish: Option<usize>,
    /// With a clear refusal.
    refuse_publish: bool,
    /// And it goes on after that: the drafts are published right after they were listed.
    publish_late: bool,
    fail_delete: bool,
    /// The drafts cannot be listed after publishing.
    fail_list: bool,
    /// Publishing reports a success and keeps this draft.
    keep: Option<u64>,
    /// The diff is still the one of the previous head.
    old_diff: bool,
}

impl Default for GitLab {
    fn default() -> Self {
        Self {
            head: HEAD,
            drafts: Vec::new(),
            version: "19.7.0-pre",
            fail_draft: None,
            push: false,
            lose_answer: false,
            delete_elsewhere: false,
            fail_publish: None,
            refuse_publish: false,
            publish_late: false,
            fail_delete: false,
            fail_list: false,
            keep: None,
            old_diff: false,
        }
    }
}

const MR: &str = "/projects/acme%2Fapp/merge_requests/7";

impl GitLab {
    async fn start(mut self) -> Fake {
        let mut next = 11;
        let mut tried = false;
        Fake::start("https://gitlab.com/acme/app", move |verb, path, body| {
            if path == "/version" {
                return Some((200, json!({ "version": self.version })));
            }
            let refused = || Some((500, json!({ "message": "boom" })));
            let route = path.strip_prefix(MR)?;
            match (verb, route) {
                ("GET", "") => Some((
                    200,
                    json!({
                        "iid": 7, "title": "T", "state": "opened", "sha": self.head,
                        "source_branch": "feat", "target_branch": "main",
                        "diff_refs": { "base_sha": BASE, "start_sha": BASE, "head_sha": if self.old_diff { BASE } else { self.head } }
                    }),
                )),
                // Line 1 is unchanged, 2 is changed, 3 is unchanged.
                ("GET", "/diffs") => Some((
                    200,
                    json!([
                        { "old_path": "old.rs", "new_path": "a.rs", "renamed_file": true,
                          "diff": "@@ -1,3 +1,3 @@\n a\n-b\n+X\n c\n" },
                        { "old_path": "small.rs", "new_path": "big.rs", "diff": "",
                          "renamed_file": true, "too_large": true },
                        { "old_path": "n.rs", "new_path": "n.rs", "new_file": true,
                          "diff": "@@ -0,0 +1,3 @@\n+a\n+b\n+c\n" }
                    ]),
                )),
                ("GET", "/draft_notes") if tried && self.fail_list => refused(),
                ("GET", "/draft_notes") => {
                    let draft = |(id, note): &(u64, String)| json!({ "id": id, "note": note });
                    let drafts: Vec<_> = self.drafts.iter().map(draft).collect();
                    Some((200, json!(drafts)))
                }
                ("POST", "/draft_notes") => {
                    let note = body["note"].as_str().unwrap().to_string();
                    if self.fail_draft == Some(next) {
                        if self.delete_elsewhere {
                            self.drafts.remove(0);
                        }
                        if self.lose_answer {
                            self.drafts.push((next, note));
                        }
                        return refused();
                    }
                    if self.push {
                        self.head = NEXT;
                    }
                    self.drafts.push((next, note));
                    next += 1;
                    Some((201, json!({ "id": next - 1 })))
                }
                ("POST", "/approve") => {
                    if body.get("sha").is_some_and(|sha| sha != self.head) {
                        let message = "SHA does not match HEAD of source branch";
                        return Some((409, json!({ "message": message })));
                    }
                    Some((201, json!({})))
                }
                ("POST", "/draft_notes/bulk_publish") => {
                    tried = true;
                    let mut ids = body["ids"].as_array().unwrap().clone();
                    ids.truncate(self.fail_publish.unwrap_or(usize::MAX));
                    let keep = self.keep;
                    self.drafts
                        .retain(|(id, _)| keep == Some(*id) || !ids.contains(&json!(id)));
                    if self.refuse_publish {
                        return Some((403, json!({ "message": "403 Forbidden" })));
                    }
                    if self.fail_publish.is_some() {
                        return refused();
                    }
                    Some((204, Value::Null))
                }
                ("DELETE", _) if self.fail_delete => {
                    if tried && self.publish_late {
                        self.drafts.clear();
                    }
                    refused()
                }
                ("DELETE", _) if tried && self.publish_late => None,
                ("DELETE", route) => {
                    let id: u64 = route.rsplit('/').next()?.parse().ok()?;
                    let i = self.drafts.iter().position(|d| d.0 == id)?;
                    self.drafts.remove(i);
                    Some((204, Value::Null))
                }
                ("POST", "/discussions") => Some((
                    201,
                    json!({ "notes": [{
                        "id": 62, "body": "x", "author": { "username": "bob" },
                        "created_at": "2026-12-06T12:02:00Z"
                    }] }),
                )),
                _ => None,
            }
        })
        .await
    }
}

#[tokio::test]
async fn gitlab_publishes_drafts_with_the_verdict() {
    let fake = GitLab::default().start().await;
    let req = review(ReviewEvent::RequestChanges, "text").with_expected_head(&HEAD[..8]);
    let posted = fake.repo.submit_pr_review(7, &req).await.unwrap();
    assert_eq!(
        (posted.id.as_str(), posted.body.as_str()),
        ("review-7", "Changes requested: text")
    );
    let writes = fake.writes().await;
    let at = |extra: Value| {
        let mut position = json!({
            "position_type": "text", "base_sha": BASE, "start_sha": BASE, "head_sha": HEAD,
            "old_path": "old.rs", "new_path": "a.rs"
        });
        for (key, value) in extra.as_object().unwrap() {
            position[key] = value.clone();
        }
        position
    };
    // `printf a.rs | sha1sum`
    let code = |line: &str| format!("0973b0b779533bb9fb584987e16ebcddbfe706f1_{line}");
    assert_eq!(
        writes[0].2,
        json!({ "note": "one", "position": at(json!({ "new_line": 2 })) })
    );
    assert_eq!(
        writes[1].2["position"],
        at(json!({
            "old_line": 3, "new_line": 3,
            "line_range": {
                "start": { "line_code": code("1_1"), "old_line": 1, "new_line": 1 },
                "end": { "line_code": code("3_3"), "old_line": 3, "new_line": 3 }
            }
        }))
    );
    assert_eq!(writes[2].2["position"], at(json!({ "old_line": 2 })));
    assert_eq!(
        writes[3].2,
        json!({
            "ids": [11, 12, 13], "note": "Changes requested: text",
            "reviewer_state": "requested_changes"
        })
    );
    assert_eq!(writes.len(), 4);

    let fake = GitLab::default().start().await;
    let req = review(ReviewEvent::Approve, "");
    let posted = fake.repo.submit_pr_review(7, &req).await.unwrap();
    assert_eq!(posted.id, "approve-7");
    let writes = fake.writes().await;
    // No expectation, no check.
    assert_eq!(writes[3].2, Value::Null);
    assert_eq!(writes[4].2, json!({ "ids": [11, 12, 13] }));
    assert_eq!(
        fake.steps().await[3..],
        ["POST /approve", "POST /draft_notes/bulk_publish"]
    );
}

#[tokio::test]
async fn gitlab_leaves_nothing_behind_when_the_head_moves() {
    for event in [ReviewEvent::Approve, ReviewEvent::Comment] {
        let push = GitLab {
            push: true,
            ..Default::default()
        };
        let fake = push.start().await;
        let req = review(event, "text").with_expected_head(HEAD);
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert!(
            matches!(&error, Error::HeadMoved { actual: Some(a), .. } if a == NEXT),
            "{error:?}"
        );
        let steps = fake.steps().await;
        assert_eq!(
            steps[steps.len() - 3..],
            [
                "DELETE /draft_notes/11",
                "DELETE /draft_notes/12",
                "DELETE /draft_notes/13"
            ]
        );
        assert!(!steps.iter().any(|s| s.contains("bulk_publish")));
    }
}

#[tokio::test]
async fn gitlab_discards_drafts_after_a_failure_or_names_them() {
    let failing = GitLab {
        fail_draft: Some(12),
        ..Default::default()
    };
    let req = review(ReviewEvent::Approve, "text");
    let fake = failing.clone().start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(matches!(error, Error::Decode { .. }), "{error:?}");
    assert_eq!(fake.steps().await[2], "DELETE /draft_notes/11");

    // Gone already: nothing was published, so nothing is there.
    let elsewhere = GitLab {
        delete_elsewhere: true,
        ..failing.clone()
    };
    let fake = elsewhere.start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(matches!(error, Error::Decode { .. }), "{error:?}");

    // The answer got lost, but not the draft. The user's own one has the same text as another.
    let lost = GitLab {
        lose_answer: true,
        drafts: vec![(3, "range".into())],
        ..failing.clone()
    };
    let fake = lost.start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(matches!(error, Error::Decode { .. }), "{error:?}");
    assert_eq!(
        fake.steps().await[2..],
        ["DELETE /draft_notes/11", "DELETE /draft_notes/12"]
    );

    let stuck = GitLab {
        fail_delete: true,
        ..failing
    };
    let fake = stuck.start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert_eq!(parts(&error), (vec![], ids(&["11"]), 0, NO, NO, None));
}

#[tokio::test]
async fn gitlab_says_what_a_failed_publish_has_done() {
    let failing = |done| GitLab {
        fail_publish: Some(done),
        ..Default::default()
    };
    let approval = review(ReviewEvent::Approve, "text");
    let changes = review(ReviewEvent::RequestChanges, "text");
    for (req, done, expected) in [
        // Approved, but without the comments. What else it did is not known.
        (&approval, 0, (vec![], vec![], 0, None, YES, None)),
        (&changes, 0, (vec![], vec![], 0, None, None, None)),
        (
            &approval,
            2,
            (ids(&["11", "12"]), vec![], 0, None, YES, None),
        ),
        (
            &changes,
            3,
            (ids(&["11", "12", "13"]), vec![], 0, None, None, None),
        ),
    ] {
        let fake = failing(done).start().await;
        let error = fake.repo.submit_pr_review(7, req).await.unwrap_err();
        assert_eq!(parts(&error), expected);
    }
    // Every comment was deleted again, and there was nothing else. Or it was refused clearly.
    let plain = review(ReviewEvent::Comment, "");
    let fake = failing(0).start().await;
    let error = fake.repo.submit_pr_review(7, &plain).await.unwrap_err();
    assert!(matches!(error, Error::Decode { .. }), "{error:?}");
    let refused = GitLab {
        refuse_publish: true,
        ..failing(0)
    };
    let fake = refused.clone().start().await;
    let error = fake.repo.submit_pr_review(7, &changes).await.unwrap_err();
    assert!(matches!(error, Error::Auth(_)), "{error:?}");
    let halfway = GitLab {
        fail_publish: Some(1),
        ..refused
    };
    let fake = halfway.start().await;
    let error = fake.repo.submit_pr_review(7, &changes).await.unwrap_err();
    assert_eq!(parts(&error), (ids(&["11"]), vec![], 0, None, None, None));

    // Deleting them fails as well: they are drafts only as long as they can be seen.
    for (publish_late, drafts, unknown) in [(false, ids(&["11", "12", "13"]), 0), (true, vec![], 3)]
    {
        let stuck = GitLab {
            publish_late,
            fail_delete: true,
            ..failing(0)
        };
        let fake = stuck.start().await;
        let error = fake.repo.submit_pr_review(7, &changes).await.unwrap_err();
        assert_eq!(parts(&error), (vec![], drafts, unknown, None, None, None));
    }

    let late = GitLab {
        publish_late: true,
        ..failing(1)
    };
    let fake = late.start().await;
    let error = fake.repo.submit_pr_review(7, &changes).await.unwrap_err();
    assert_eq!(parts(&error), (ids(&["11"]), vec![], 2, None, None, None));

    // What is left cannot be read.
    let blind = GitLab {
        fail_list: true,
        ..failing(1)
    };
    let fake = blind.start().await;
    let error = fake.repo.submit_pr_review(7, &changes).await.unwrap_err();
    assert_eq!(parts(&error), (vec![], vec![], 3, None, None, None));
}

#[tokio::test]
async fn gitlab_does_not_report_an_unverified_review_as_a_success() {
    let blind = GitLab {
        fail_list: true,
        ..Default::default()
    };
    let fake = blind.start().await;
    let req = review(ReviewEvent::Approve, "text");
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert_eq!(parts(&error), (vec![], vec![], 3, YES, YES, None));
    assert!(
        error.to_string().contains("could not be verified"),
        "{error}"
    );
}

#[tokio::test]
async fn gitlab_notices_a_draft_that_was_not_published() {
    let keeping = GitLab {
        keep: Some(12),
        ..Default::default()
    };
    let fake = keeping.clone().start().await;
    let req = review(ReviewEvent::Comment, "text");
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert_eq!(
        parts(&error),
        (ids(&["11", "13"]), vec![], 0, YES, NO, None)
    );
    assert!(error.to_string().contains("a.rs:1-3"), "{error}");

    let stuck = GitLab {
        fail_delete: true,
        ..keeping
    };
    let fake = stuck.start().await;
    let mut req = review(ReviewEvent::Comment, "");
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert_eq!(
        parts(&error),
        (ids(&["11", "13"]), ids(&["12"]), 0, NO, NO, None)
    );

    // Nothing but the draft that stays.
    let only = GitLab {
        keep: Some(11),
        fail_delete: true,
        ..Default::default()
    };
    let fake = only.start().await;
    req.comments.truncate(1);
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(
        matches!(&error, Error::PartialReview { posted, drafts, .. }
            if posted.is_empty() && drafts == &["11"]),
        "{error:?}"
    );
}

#[tokio::test]
async fn gitlab_waits_for_the_diff_of_the_head() {
    let fake = GitLab {
        old_diff: true,
        ..Default::default()
    }
    .start()
    .await;
    let req = review(ReviewEvent::Comment, "text").with_expected_head(HEAD);
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(error.to_string().contains("has not prepared"), "{error}");
    assert!(fake.writes().await.is_empty());
}

#[tokio::test]
async fn gitlab_never_publishes_the_users_own_drafts() {
    let own = |version| GitLab {
        drafts: vec![(3, "one".into())],
        version,
        ..Default::default()
    };
    let req = review(ReviewEvent::Comment, "");
    let fake = own("19.6.2-ee").start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(error.to_string().contains("draft comments"), "{error}");
    assert!(fake.writes().await.is_empty());

    let fake = own("19.7.0").start().await;
    fake.repo.submit_pr_review(7, &req).await.unwrap();
    let writes = fake.writes().await;
    assert_eq!(
        writes[3].2,
        json!({ "ids": [11, 12, 13], "reviewer_state": "reviewed" })
    );
}

#[tokio::test]
async fn gitlab_refuses_lines_it_cannot_place() {
    for (bad, reason) in [
        (ReviewLineComment::new("c.rs", 1, "x"), "does not change"),
        // The old name only counts on the old side.
        (ReviewLineComment::new("old.rs", 1, "x"), "does not change"),
        (ReviewLineComment::new("n.rs", 4, "x"), "no line"),
        (
            ReviewLineComment::new("n.rs", 1, "x").on_old_side(),
            "no line",
        ),
        (
            ReviewLineComment::new("big.rs", 5, "x").from_line(2),
            "does not show",
        ),
    ] {
        let fake = GitLab::default().start().await;
        let mut req = review(ReviewEvent::Approve, "text");
        req.comments.push(bad.clone());
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert!(
            matches!(&error, Error::Validation(m) if m.contains(reason)),
            "{bad:?}: {error:?}"
        );
        assert!(fake.writes().await.is_empty());
    }
}

#[tokio::test]
async fn gitlab_single_comments_have_the_same_positions() {
    let fake = GitLab::default().start().await;
    let mut req = CreatePullRequestReviewComment {
        number: 7,
        body: "x".into(),
        path: "a.rs".into(),
        line: 3,
        ..Default::default()
    };
    fake.repo.add_pr_review_comment(&req).await.unwrap();
    // A file without a visible diff: GitLab decides.
    req.path = "big.rs".into();
    fake.repo.add_pr_review_comment(&req).await.unwrap();
    // The diff of an older head cannot be read.
    req.path = "a.rs".into();
    req.commit_id = NEXT.into();
    fake.repo.add_pr_review_comment(&req).await.unwrap();
    let positions: Vec<Value> = fake
        .writes()
        .await
        .into_iter()
        .map(|(_, _, body)| {
            let p = &body["position"];
            json!([p["head_sha"], p["old_path"], p["old_line"], p["new_line"]])
        })
        .collect();
    assert_eq!(
        positions,
        [
            json!([HEAD, "old.rs", 3, 3]),
            json!([HEAD, "small.rs", null, 3]),
            json!([NEXT, "a.rs", null, 3])
        ]
    );
    req.side = DiffSide::Old;
    let error = fake.repo.add_pr_review_comment(&req).await.unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
}

/// GitLab counts the old lines of an added file from 0.
#[tokio::test]
async fn gitlab_places_a_range_in_an_added_file() {
    let fake = GitLab::default().start().await;
    let mut req = review(ReviewEvent::Comment, "");
    req.comments = vec![ReviewLineComment::new("n.rs", 3, "x").from_line(1)];
    fake.repo.submit_pr_review(7, &req).await.unwrap();
    let range = &fake.writes().await[0].2["position"]["line_range"];
    let code = |end: &str| {
        let code = range[end]["line_code"].as_str().unwrap();
        code.split_once('_').unwrap().1.to_string()
    };
    assert_eq!((code("start"), code("end")), ("0_1".into(), "0_3".into()));
}

// --- GitCafe -------------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct GitCafe {
    /// The user has a draft already.
    own_draft: bool,
    moved: bool,
    /// The draft is made, but its answer gets lost.
    lose_draft: bool,
    /// Fails when the draft has this version.
    fail_comment: Option<u64>,
    /// The comment that fails is in the draft nevertheless.
    lose_comment: bool,
    /// The user discards the draft before the comment that fails.
    discard_elsewhere: bool,
    /// Submitting fails, after it was done (`true`) or not.
    fail_submit: Option<bool>,
    /// And the second time too, with this status.
    fail_replay: Option<u16>,
    fail_discard: bool,
}

impl GitCafe {
    async fn start(self) -> Fake {
        // Id and version of the draft.
        let mut draft = self.own_draft.then_some(("d0", 4));
        let (mut reads, mut receipt, mut sends) = (0, None, 0);
        Fake::start("https://git.cafe/acme/app", move |verb, path, body| {
            let route = path.strip_prefix("/repos/acme/app/pulls/7")?;
            let refuse = |status, title: &str| Some((status, json!({ "title": title })));
            let boom = || refuse(503, "boom");
            let named = |named: &Value, draft: Option<(&str, u64)>| {
                draft.is_some_and(|(id, version)| *named == json!({ "id": id, "version": version }))
            };
            match (verb, route) {
                ("GET", "") => {
                    reads += 1;
                    let head = if self.moved && reads > 1 { NEXT } else { HEAD };
                    Some((
                        200,
                        json!({
                            "id": "pr_7", "number": 7, "title": "T", "state": "open",
                            "version": 3, "headOid": head
                        }),
                    ))
                }
                ("GET", "/changes") => Some((
                    200,
                    json!({ "headOid": HEAD, "baseOid": BASE, "items": [], "next": null }),
                )),
                ("PUT", "/review-draft/") => {
                    if draft.is_some() || self.moved {
                        return refuse(409, "changed");
                    }
                    draft = Some(("d1", 1));
                    if self.lose_draft {
                        return boom();
                    }
                    Some((200, json!({ "id": "d1", "version": 1 })))
                }
                ("GET", "/review-draft/") => {
                    let found = draft.map(|(id, version)| json!({ "id": id, "version": version }));
                    Some((200, json!({ "draft": found })))
                }
                ("POST", "/review-draft/comments") => {
                    if !named(&body["expected"], draft) {
                        return refuse(409, "changed");
                    }
                    let version = draft?.1;
                    let fails = self.fail_comment == Some(version);
                    if fails && self.discard_elsewhere {
                        draft = None;
                        return refuse(404, "no draft");
                    }
                    if !fails || self.lose_comment {
                        draft = Some(("d1", version + 1));
                    }
                    if fails {
                        return boom();
                    }
                    Some((
                        201,
                        json!({
                            "draft": { "id": "d1", "version": version + 1 },
                            "comment": { "id": format!("c{}", version + 1) }
                        }),
                    ))
                }
                ("POST", "/reviews") => {
                    sends += 1;
                    // A request that was carried out once gets its receipt again.
                    if receipt.is_some() && receipt != Some(body["requestId"].clone()) {
                        return refuse(409, "another request");
                    }
                    if self.fail_submit != Some(false) {
                        receipt = Some(body["requestId"].clone());
                        draft = None;
                    }
                    if self.fail_submit.is_some() && sends == 1 {
                        return boom();
                    }
                    if let Some(status) = self.fail_replay {
                        return refuse(status, "no");
                    }
                    Some((201, json!({ "id": "review_1" })))
                }
                ("DELETE", "/review-draft/") if self.fail_discard => boom(),
                ("DELETE", "/review-draft/") if draft.is_none() => refuse(404, "no draft"),
                ("DELETE", "/review-draft/") => {
                    if !named(&body["expected"], draft) {
                        return refuse(409, "changed");
                    }
                    draft = None;
                    Some((200, json!({ "discarded": true })))
                }
                _ => None,
            }
        })
        .await
    }
}

#[tokio::test]
async fn gitcafe_submits_a_draft() {
    let fake = GitCafe::default().start().await;
    let req = review(ReviewEvent::Approve, "text");
    fake.repo.submit_pr_review(7, &req).await.unwrap();
    let writes = fake.writes().await;
    assert_eq!(
        writes[0].2,
        json!({
            "expected": null, "verdict": "approve", "body": "text", "commitOid": HEAD,
            "baseOid": BASE, "expectedPullVersion": 3
        })
    );
    let comment = |extra: Value, version: u64| {
        let mut body = json!({
            "path": "a.rs", "commitOid": HEAD, "expected": { "id": "d1", "version": version }
        });
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        body
    };
    let sent: Vec<&Value> = writes[1..4].iter().map(|w| &w.2).collect();
    assert_eq!(
        sent,
        [
            &comment(json!({ "body": "one", "line": 2, "side": "right" }), 1),
            &comment(
                json!({ "body": "range", "line": 3, "side": "right", "startLine": 1, "startSide": "right" }),
                2
            ),
            &comment(json!({ "body": "old", "line": 2, "side": "left" }), 3),
        ]
    );
    let submitted = &writes[4].2;
    assert_eq!(submitted["draft"], json!({ "id": "d1", "version": 4 }));
    assert_eq!(
        (&submitted["verdict"], &submitted["commitOid"]),
        (&json!("approve"), &json!(HEAD))
    );
    assert_eq!(writes.len(), 5);
}

#[tokio::test]
async fn gitcafe_discards_its_own_draft_only() {
    let req = review(ReviewEvent::Approve, "");
    let failing = GitCafe {
        fail_comment: Some(2),
        ..Default::default()
    };
    let fake = failing.start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(!matches!(error, Error::PartialReview { .. }), "{error:?}");
    let writes = fake.writes().await;
    assert_eq!(
        writes.last().unwrap().2,
        json!({ "expected": { "id": "d1", "version": 2 } })
    );

    let stuck = GitCafe {
        fail_discard: true,
        ..failing
    };
    let fake = stuck.start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert_eq!(
        parts(&error),
        // The second comment had no answer, so it may be in the draft too.
        (vec![], ids(&["c2"]), 1, NO, NO, Some("d1".into()))
    );
    // Also without a comment in it, as it blocks the next review.
    let empty = GitCafe {
        fail_comment: Some(1),
        ..stuck
    };
    let fake = empty.start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert_eq!(
        parts(&error),
        (vec![], vec![], 1, NO, NO, Some("d1".into()))
    );

    // A comment without an answer made a newer version, which is discarded as well.
    let lost = GitCafe {
        lose_comment: true,
        ..failing
    };
    let fake = lost.start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(!matches!(error, Error::PartialReview { .. }), "{error:?}");
    assert_eq!(
        fake.writes().await.last().unwrap().2,
        json!({ "expected": { "id": "d1", "version": 3 } })
    );

    // Without its draft, no comment is there.
    let elsewhere = GitCafe {
        discard_elsewhere: true,
        ..failing
    };
    let fake = elsewhere.start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(matches!(error, Error::NotFound(_)), "{error:?}");

    // Whose draft it is cannot be told.
    let unsure = GitCafe {
        lose_draft: true,
        ..Default::default()
    };
    let fake = unsure.start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert_eq!(
        parts(&error),
        (vec![], vec![], 0, NO, NO, Some("d1".into()))
    );

    let own = GitCafe {
        own_draft: true,
        ..Default::default()
    };
    let fake = own.start().await;
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(error.to_string().contains("unfinished review"), "{error}");
    assert_eq!(fake.steps().await, ["PUT /review-draft/"]);

    let moved = GitCafe {
        moved: true,
        ..Default::default()
    };
    let fake = moved.start().await;
    let req = req.with_expected_head(HEAD);
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(matches!(error, Error::HeadMoved { .. }), "{error:?}");
}

#[tokio::test]
async fn gitcafe_finds_out_whether_a_review_was_submitted() {
    let req = review(ReviewEvent::Approve, "text");
    // Done both times: the same request gets its receipt again.
    for done in [true, false] {
        let fake = GitCafe {
            fail_submit: Some(done),
            ..Default::default()
        }
        .start()
        .await;
        let posted = fake.repo.submit_pr_review(7, &req).await.unwrap();
        assert_eq!(posted.id, "review_1");
        let writes = fake.writes().await;
        assert_eq!(writes[4], writes[5]);
        assert_eq!(writes.len(), 6);
    }
    // No answer at all, or a refusal of the second request, which says nothing about the first one.
    for status in [503, 429, 401, 409, 404] {
        let silent = |done| GitCafe {
            fail_submit: Some(done),
            fail_replay: Some(status),
            ..Default::default()
        };
        // Without its draft, it may be there.
        let fake = silent(true).start().await;
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert_eq!(parts(&error), (vec![], vec![], 3, None, None, None));
        // With it, it is not, and the draft is discarded.
        let fake = silent(false).start().await;
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert!(!matches!(error, Error::PartialReview { .. }), "{error:?}");
        assert_eq!(fake.steps().await.last().unwrap(), "DELETE /review-draft/");
        // The draft cannot be discarded. There was neither a text nor a verdict to lose.
        let stuck = GitCafe {
            fail_discard: true,
            ..silent(false)
        };
        let fake = stuck.start().await;
        let plain = review(ReviewEvent::Comment, "");
        let error = fake.repo.submit_pr_review(7, &plain).await.unwrap_err();
        assert_eq!(
            parts(&error),
            (vec![], vec![], 3, NO, NO, Some("d1".into()))
        );
    }
}

/// The draft route wants a text, and takes null for none.
#[tokio::test]
async fn gitcafe_drafts_without_a_text_say_so() {
    let fake = GitCafe::default().start().await;
    let req = review(ReviewEvent::Approve, "");
    fake.repo.submit_pr_review(7, &req).await.unwrap();
    let writes = fake.writes().await;
    assert_eq!(writes[0].2.get("body"), Some(&Value::Null));
    assert_eq!(writes[4].2.get("body"), None);
}

// --- Cursor Origin -------------------------------------------------------------------------

#[tokio::test]
async fn cursor_origin_takes_all_in_one_request() {
    let fake = Fake::start(
        "https://origin.cursor.com/acme/app",
        |verb, path, _| match (verb, path) {
            ("GET", "/repos/acme/app/pulls/7") => Some((
                200,
                json!({
                    "number": "7", "state": "open", "title": "T",
                    "head": { "ref": "feat", "sha": HEAD }, "base": { "ref": "main" },
                    "version": { "number": "3", "headSha": HEAD }
                }),
            )),
            ("POST", _) => Some((200, json!({ "id": "rev_1" }))),
            _ => None,
        },
    )
    .await;
    let mut req = review(ReviewEvent::Comment, "").with_expected_head(HEAD);
    fake.repo.submit_pr_review(7, &req).await.unwrap();
    let writes = fake.writes().await;
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].2,
        json!({
            "verdict": "comment", "body": "", "versionNumber": "3",
            "comments": [
                { "body": "one", "inline": { "path": "a.rs", "side": "right", "startLine": 2 } },
                { "body": "range",
                  "inline": { "path": "a.rs", "side": "right", "startLine": 1, "endLine": 3 } },
                { "body": "old", "inline": { "path": "a.rs", "side": "left", "startLine": 2 } }
            ]
        })
    );
    req.comments = vec![ReviewLineComment::new("a.rs", 1, "x"); 51];
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(error.to_string().contains("at most 50"), "{error}");
    assert_eq!(fake.writes().await.len(), 1);
}

// --- TanStack Source -----------------------------------------------------------------------

#[tokio::test]
async fn tanstack_source_takes_all_in_one_request() {
    let head = Arc::new(Mutex::new(HEAD));
    let shared = head.clone();
    let fake = Fake::start("", move |verb, path, body| {
        let mut head = shared.lock().unwrap();
        match (verb, path) {
            ("GET", "/api/v1/repos/acme/app/pulls/7") => Some((
                200,
                json!({ "number": 7, "title": "T", "state": "open", "headSha": *head }),
            )),
            ("POST", "/api/v1/repos/acme/app/pulls/7/reviews") => {
                if body["body"] == "push" {
                    *head = NEXT;
                }
                let known = body["comments"]
                    .as_array()?
                    .iter()
                    .all(|c| c["commitId"] == *head);
                Some(if known {
                    (201, json!({ "id": 5 }))
                } else {
                    (422, json!({ "error": "commitId is not the head" }))
                })
            }
            _ => None,
        }
    })
    .await;
    let req = review(ReviewEvent::Comment, "text");
    fake.repo.submit_pr_review(7, &req).await.unwrap();
    assert_eq!(
        fake.writes().await[0].2,
        json!({
            "verdict": "commented", "body": "text",
            "comments": [
                { "path": "a.rs", "side": "new", "line": 2, "commitId": HEAD, "body": "one" },
                { "path": "a.rs", "side": "new", "line": 3, "startLine": 1, "commitId": HEAD,
                  "body": "range" },
                { "path": "a.rs", "side": "old", "line": 2, "commitId": HEAD, "body": "old" }
            ]
        })
    );
    // With comments, the forge refuses a head that moved at the last moment.
    let req = review(ReviewEvent::Comment, "push").with_expected_head(HEAD);
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(matches!(error, Error::HeadMoved { .. }), "{error:?}");
}

// --- Bitbucket and Azure DevOps: one request per comment -------------------------------------

/// What goes wrong in a forge that takes one request per comment.
#[derive(Clone, Copy, Default)]
struct Trouble {
    /// Number of comments, the text included, that are taken before they fail.
    comments: Option<u64>,
    vote: bool,
    /// Someone pushes after the first comment.
    push: bool,
}

async fn bitbucket(trouble: Trouble) -> Fake {
    let (mut posted, mut head) = (0, HEAD);
    Fake::start("https://bitbucket.org/acme/app", move |verb, path, body| {
        let route = path.strip_prefix("/repositories/acme/app/pullrequests/7")?;
        let refused = || Some((403, json!({ "error": { "message": "no" } })));
        match (verb, route) {
            ("GET", "") => Some((
                200,
                json!({
                    "id": 7, "title": "T", "state": "OPEN",
                    "source": { "branch": { "name": "feat" }, "commit": { "hash": head } },
                    "destination": { "branch": { "name": "main" } }
                }),
            )),
            ("GET", "/diffstat") => Some((
                200,
                json!({ "values": [{ "new": { "path": "a.rs" }, "old": { "path": "a.rs" } }] }),
            )),
            ("POST", "/comments") => {
                if trouble.comments == Some(posted) {
                    return refused();
                }
                posted += 1;
                if trouble.push {
                    head = NEXT;
                }
                Some((
                    201,
                    json!({
                        "id": 100 + posted, "content": { "raw": body["content"]["raw"] },
                        "created_on": "2026-01-03T00:00:00+00:00"
                    }),
                ))
            }
            ("POST", "/approve") if trouble.vote => refused(),
            ("POST", "/approve") => Some((200, json!({ "approved": true }))),
            _ => None,
        }
    })
    .await
}

const AZURE: &str = "/acme/web/_apis/git/repositories/app/pullRequests/7";

async fn azure(trouble: Trouble) -> Fake {
    let (mut posted, mut head) = (0, HEAD);
    Fake::start(
        "https://dev.azure.com/acme/web/_git/app",
        move |verb, path, body| {
            if path == "/acme/_apis/connectionData" {
                return Some((
                    200,
                    json!({ "authenticatedUser": { "id": "me", "providerDisplayName": "Me" } }),
                ));
            }
            if path == "/acme/web/_apis/git/repositories/app/refs" {
                let tip = json!({ "name": "refs/heads/feat", "objectId": head });
                return Some((200, json!({ "value": [tip] })));
            }
            let refused = || Some((403, json!({ "message": "no" })));
            match (verb, path.strip_prefix(AZURE)?) {
                ("GET", "") => Some((
                    200,
                    json!({
                        "pullRequestId": 7, "title": "T", "status": "active",
                        "mergeStatus": "succeeded", "sourceRefName": "refs/heads/feat",
                        "targetRefName": "refs/heads/main",
                        "lastMergeSourceCommit": { "commitId": head }
                    }),
                )),
                ("GET", "/iterations") => Some((
                    200,
                    json!({ "value": [
                    { "id": 1, "sourceRefCommit": { "commitId": BASE } },
                    { "id": 2, "sourceRefCommit": { "commitId": HEAD } }
                ] }),
                )),
                ("GET", "/iterations/2/changes") => Some((
                    200,
                    json!({ "changeEntries": [
                    { "changeTrackingId": 4, "item": { "path": "/a.rs" }, "changeType": "edit" }
                ] }),
                )),
                ("POST", "/threads") => {
                    if trouble.comments == Some(posted) {
                        return refused();
                    }
                    posted += 1;
                    if trouble.push {
                        head = NEXT;
                    }
                    let text = &body["comments"][0]["content"];
                    Some((
                        200,
                        json!({ "id": 100 + posted, "comments": [{ "id": 1, "content": text }] }),
                    ))
                }
                ("PUT", "/reviewers/me") if trouble.vote => refused(),
                ("PUT", "/reviewers/me") => Some((200, json!({ "vote": 10 }))),
                _ => None,
            }
        },
    )
    .await
}

#[tokio::test]
async fn bitbucket_votes_last() {
    let fake = bitbucket(Trouble::default()).await;
    let req = review(ReviewEvent::Approve, "text").with_expected_head(HEAD);
    // The text is the comment to return.
    let posted = fake.repo.submit_pr_review(7, &req).await.unwrap();
    assert_eq!((posted.id.as_str(), posted.body.as_str()), ("104", "text"));
    let writes = fake.writes().await;
    let inline: Vec<&Value> = writes[..3].iter().map(|w| &w.2["inline"]).collect();
    assert_eq!(
        inline,
        [
            &json!({ "path": "a.rs", "to": 2 }),
            &json!({ "path": "a.rs", "to": 3, "start_to": 1 }),
            &json!({ "path": "a.rs", "from": 2 }),
        ]
    );
    assert_eq!(fake.steps().await[3..], ["POST /comments", "POST /approve"]);
}

#[tokio::test]
async fn azure_devops_votes_last() {
    let fake = azure(Trouble::default()).await;
    let req = review(ReviewEvent::Approve, "text").with_expected_head(HEAD);
    let posted = fake.repo.submit_pr_review(7, &req).await.unwrap();
    assert_eq!(
        (posted.id.as_str(), posted.body.as_str()),
        ("104:1", "text")
    );
    let writes = fake.writes().await;
    let contexts: Vec<&Value> = writes[..3].iter().map(|w| &w.2["threadContext"]).collect();
    let spot = |line: u64| json!({ "line": line, "offset": 1 });
    assert_eq!(
        contexts,
        [
            &json!({ "filePath": "/a.rs", "rightFileStart": spot(2), "rightFileEnd": spot(2) }),
            &json!({ "filePath": "/a.rs", "rightFileStart": spot(1), "rightFileEnd": spot(3) }),
            &json!({ "filePath": "/a.rs", "leftFileStart": spot(2), "leftFileEnd": spot(2) }),
        ]
    );
    assert_eq!(
        writes[0].2["pullRequestThreadContext"],
        json!({
            "changeTrackingId": 4,
            "iterationContext": { "firstComparingIteration": 2, "secondComparingIteration": 2 }
        })
    );
    assert_eq!(writes[3].2.get("threadContext"), None);
    assert_eq!(
        fake.steps().await[3..],
        ["POST /threads", "PUT /reviewers/me"]
    );
}

#[tokio::test]
async fn a_failure_in_between_says_what_is_there() {
    for forge in ["bitbucket", "azure"] {
        let start = async |trouble: Trouble| match forge {
            "bitbucket" => bitbucket(trouble).await,
            _ => azure(trouble).await,
        };
        let ids = |n: u64| -> Vec<String> {
            let suffix = if forge == "azure" { ":1" } else { "" };
            (101..101 + n).map(|id| format!("{id}{suffix}")).collect()
        };
        let req = review(ReviewEvent::Approve, "text").with_expected_head(HEAD);
        #[track_caller]
        fn check(error: &Error, posted: Vec<String>, text: bool) {
            let expected = (posted, vec![], 0, Some(text), NO, None);
            assert_eq!(parts(error), expected);
        }

        // Nothing is there yet: a plain error.
        let fake = start(Trouble {
            comments: Some(0),
            ..Default::default()
        })
        .await;
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert!(matches!(error, Error::Auth(_)), "{forge}: {error:?}");

        for taken in [2, 3] {
            let fake = start(Trouble {
                comments: Some(taken),
                ..Default::default()
            })
            .await;
            let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
            check(&error, ids(taken), false);
            assert!(
                !fake
                    .steps()
                    .await
                    .iter()
                    .any(|s| s.contains("approve") || s.contains("reviewers"))
            );
        }

        let fake = start(Trouble {
            vote: true,
            ..Default::default()
        })
        .await;
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        check(&error, ids(3), true);

        // A push while the comments are written: no vote for code that nobody read.
        let fake = start(Trouble {
            push: true,
            ..Default::default()
        })
        .await;
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        check(&error, ids(3), true);
        assert!(
            matches!(&error, Error::PartialReview { source, .. }
                if matches!(**source, Error::HeadMoved { .. })),
            "{forge}: {error:?}"
        );
        assert!(
            !fake
                .steps()
                .await
                .iter()
                .any(|s| s.contains("approve") || s.contains("reviewers"))
        );
    }
}

/// Without an answer, the write may have been carried out.
#[tokio::test]
async fn a_lost_answer_is_not_a_no() {
    let lost = |what: &'static str| {
        Fake::start("https://bitbucket.org/acme/app", move |verb, path, body| {
            let route = path.strip_prefix("/repositories/acme/app/pullrequests/7")?;
            let text = body["content"]["raw"].as_str().unwrap_or(route);
            if verb == "POST" && text == what {
                return Some((502, json!({ "error": { "message": "bad gateway" } })));
            }
            match (verb, route) {
                ("GET", "/diffstat") => {
                    Some((200, json!({ "values": [{ "new": { "path": "a.rs" } }] })))
                }
                ("POST", "/comments") => Some((
                    201,
                    json!({ "id": 1, "created_on": "2026-01-03T00:00:00+00:00" }),
                )),
                _ => None,
            }
        })
    };
    let req = review(ReviewEvent::Approve, "text");
    for (what, expected) in [
        ("one", (vec![], vec![], 1, NO, NO, None)),
        ("text", (ids(&["1"; 3]), vec![], 0, None, NO, None)),
        ("/approve", (ids(&["1"; 3]), vec![], 0, YES, None, None)),
    ] {
        let fake = lost(what).await;
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert_eq!(parts(&error), expected, "{what}");
    }
}

/// A push can take the file out of the diff: that is not the caller's mistake.
#[tokio::test]
async fn bitbucket_names_the_moved_head_before_a_wrong_path() {
    let fake = bitbucket(Trouble::default()).await;
    let mut req = review(ReviewEvent::Approve, "text").with_expected_head(NEXT);
    req.comments[0].path = "b.rs".into();
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(matches!(error, Error::HeadMoved { .. }), "{error:?}");
    assert!(fake.writes().await.is_empty());
}

#[tokio::test]
async fn a_wrong_path_is_found_before_the_first_comment() {
    for fake in [
        bitbucket(Trouble::default()).await,
        azure(Trouble::default()).await,
    ] {
        let mut req = review(ReviewEvent::Approve, "text");
        req.comments[2].path = "b.rs".into();
        let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
        assert!(
            matches!(&error, Error::Validation(m) if m.contains("does not change 'b.rs'")),
            "{error:?}"
        );
        assert!(fake.writes().await.is_empty());
    }
}

#[tokio::test]
async fn line_comments_alone_are_a_review() {
    for (fake, id) in [
        (bitbucket(Trouble::default()).await, "101"),
        (azure(Trouble::default()).await, "101:1"),
    ] {
        let req = review(ReviewEvent::Comment, "");
        let posted = fake.repo.submit_pr_review(7, &req).await.unwrap();
        assert_eq!((posted.id.as_str(), posted.body.as_str()), (id, "one"));
        assert_eq!(fake.writes().await.len(), 3);
    }
}

#[tokio::test]
async fn gitly_has_no_line_comments() {
    let fake = Fake::start("https://gitly.org/acme/app", |_, _, _| None).await;
    let req = review(ReviewEvent::Approve, "");
    let error = fake.repo.submit_pr_review(7, &req).await.unwrap_err();
    assert!(matches!(error, Error::NotSupported { .. }), "{error:?}");
    assert!(fake.server.received_requests().await.unwrap().is_empty());
}
