use serde_json::{Value, json};
use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::model::{ClientOptions, ForgeKind};

async fn repo(server: &MockServer, forge: ForgeKind) -> Repository {
    let opts = ClientOptions {
        forge: Some(forge),
        base_url: Some(server.uri()),
        cli_credentials: false,
        ..Default::default()
    };
    crate::open_url("https://git.example.com/o/r", opts).unwrap()
}

/// Replace what a list answers.
async fn serve(server: &MockServer, at: &str, body: Value) {
    server.reset().await;
    add(server, at, body).await;
}

async fn add(server: &MockServer, at: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

fn gh_pr(number: u64, created: &str, updated: &str) -> Value {
    json!({
        "number": number, "title": format!("PR {number}"), "state": "open",
        "head": {"ref": "topic", "sha": "a".repeat(40)}, "base": {"ref": "main"},
        "created_at": format!("2026-12-23T{created}Z"), "updated_at": format!("2026-12-23T{updated}Z"),
    })
}

fn gh_run(id: u64, status: &str, created: &str, updated: &str) -> Value {
    json!({
        "id": id, "workflow_id": 1, "name": "CI", "status": status,
        "conclusion": (status == "completed").then_some("failure"),
        "created_at": format!("2026-12-23T{created}Z"), "updated_at": format!("2026-12-23T{updated}Z"),
        "run_started_at": format!("2026-12-23T{created}Z"),
    })
}

fn opts(kinds: &[EventKind], cursor: Option<&EventPage>) -> PollEventsOpts {
    PollEventsOpts {
        kinds: kinds.to_vec(),
        cursor: cursor.map(|page| page.cursor.clone()),
        limit: None,
    }
}

fn ids(page: &EventPage) -> Vec<&str> {
    page.events.iter().map(|e| e.id.as_str()).collect()
}

fn kinds(page: &EventPage) -> Vec<EventKind> {
    page.events.iter().map(|e| e.kind).collect()
}

const PULLS: [EventKind; 4] = [
    EventKind::PullRequestOpened,
    EventKind::PullRequestUpdated,
    EventKind::PullRequestMerged,
    EventKind::PullRequestClosed,
];
const RUNS: [EventKind; 1] = [EventKind::WorkflowRunCompleted];
const GH_PULLS: &str = "/repos/o/r/pulls";
const GH_RUNS: &str = "/repos/o/r/actions/runs";

#[tokio::test]
async fn life_of_a_pull_request_gives_each_event_once() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    let old = gh_pr(1, "08:00:00", "09:00:00");
    serve(&server, GH_PULLS, json!([old])).await;
    let start = repo.poll_events(&opts(&PULLS, None)).await.unwrap();
    assert!(start.events.is_empty() && !start.has_more && !start.truncated);

    // Nothing new: the same items again.
    let page = repo.poll_events(&opts(&PULLS, Some(&start))).await.unwrap();
    assert!(page.events.is_empty());
    assert_eq!(page.cursor, start.cursor);

    // Opened in the very second of the newest known change.
    let opened = gh_pr(2, "09:00:00", "09:00:00");
    serve(&server, GH_PULLS, json!([opened, old])).await;
    let page = repo.poll_events(&opts(&PULLS, Some(&page))).await.unwrap();
    assert_eq!(ids(&page), ["pr:2:opened"]);
    assert_eq!(page.events[0].pull_request.as_ref().unwrap().number, 2);
    let again = repo.poll_events(&opts(&PULLS, Some(&page))).await.unwrap();
    assert!(again.events.is_empty(), "{again:?}");

    // A comment.
    serve(
        &server,
        GH_PULLS,
        json!([gh_pr(2, "09:00:00", "09:00:20"), old]),
    )
    .await;
    let page = repo.poll_events(&opts(&PULLS, Some(&again))).await.unwrap();
    assert_eq!(kinds(&page), [EventKind::PullRequestUpdated]);

    // Merged, which the forge counts as a change one second later.
    let mut merged = gh_pr(2, "09:00:00", "09:10:01");
    merged["state"] = json!("closed");
    merged["merged_at"] = json!("2026-12-23T09:10:00Z");
    merged["closed_at"] = json!("2026-12-23T09:10:00Z");
    serve(&server, GH_PULLS, json!([merged, old])).await;
    let page = repo.poll_events(&opts(&PULLS, Some(&page))).await.unwrap();
    assert_eq!(ids(&page), ["pr:2:merged"]);
    let page = repo.poll_events(&opts(&PULLS, Some(&page))).await.unwrap();
    assert!(page.events.is_empty(), "{page:?}");

    // Closed without a merge, reopened, closed again.
    let mut last = page;
    for at in ["09:20:00", "09:30:00"] {
        let mut closed = gh_pr(1, "08:00:00", at);
        closed["state"] = json!("closed");
        closed["closed_at"] = json!(format!("2026-12-23T{at}Z"));
        serve(&server, GH_PULLS, json!([closed, merged])).await;
        last = repo.poll_events(&opts(&PULLS, Some(&last))).await.unwrap();
        assert_eq!(kinds(&last), [EventKind::PullRequestClosed]);
    }
}

#[tokio::test]
async fn other_kinds_are_left_out_but_not_delivered_as_something_else() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    serve(&server, GH_PULLS, json!([])).await;
    let only = [EventKind::PullRequestMerged, EventKind::PullRequestUpdated];
    let start = repo.poll_events(&opts(&only, None)).await.unwrap();
    // The first pull request of an empty repository.
    serve(&server, GH_PULLS, json!([gh_pr(1, "09:00:00", "09:00:05")])).await;
    let page = repo.poll_events(&opts(&only, Some(&start))).await.unwrap();
    assert!(page.events.is_empty());
    let page = repo.poll_events(&opts(&only, Some(&page))).await.unwrap();
    assert!(page.events.is_empty(), "{page:?}");
    // Asking for all kinds now does not bring up what was handled.
    let page = repo.poll_events(&opts(&PULLS, Some(&page))).await.unwrap();
    assert!(page.events.is_empty(), "{page:?}");
}

#[tokio::test]
async fn limit_splits_a_backlog_without_loss_or_repeats() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    serve(&server, GH_PULLS, json!([gh_pr(1, "08:00:00", "08:00:00")])).await;
    let mut page = repo.poll_events(&opts(&PULLS, None)).await.unwrap();
    // Some in the same second, some far apart.
    let times = ["09:00:00", "09:00:00", "09:00:00", "09:30:00", "10:00:00"];
    let list: Vec<Value> = times
        .iter()
        .enumerate()
        .rev()
        .map(|(i, at)| gh_pr(i as u64 + 2, at, at))
        .collect();
    serve(&server, GH_PULLS, json!(list)).await;
    let mut got = Vec::new();
    for round in 0..3 {
        let mut o = opts(&PULLS, Some(&page));
        o.limit = Some(2);
        page = repo.poll_events(&o).await.unwrap();
        got.extend(ids(&page).into_iter().map(String::from));
        assert_eq!(page.has_more, round < 2);
    }
    let want: Vec<String> = (2..7).map(|n| format!("pr:{n}:opened")).collect();
    assert_eq!(got, want);
    let page = repo.poll_events(&opts(&PULLS, Some(&page))).await.unwrap();
    assert!(page.events.is_empty(), "{page:?}");
}

#[tokio::test]
async fn a_long_run_is_reported_even_when_the_list_no_longer_has_it() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    let runs = |runs: Vec<Value>| json!({"workflow_runs": runs});
    let done = gh_run(1, "completed", "08:00:00", "08:05:00");
    let slow = gh_run(2, "in_progress", "08:01:00", "08:01:10");
    serve(&server, GH_RUNS, runs(vec![slow, done.clone()])).await;
    let start = repo.poll_events(&opts(&RUNS, None)).await.unwrap();
    assert!(start.events.is_empty());
    assert_eq!(start.next_poll_secs, 30);

    // Newer runs pushed the slow one off the list. It ended before the newest known change.
    let newer = gh_run(3, "completed", "12:00:00", "12:01:00");
    serve(&server, GH_RUNS, runs(vec![newer.clone()])).await;
    let slow = gh_run(2, "in_progress", "08:01:00", "08:01:10");
    add(&server, "/repos/o/r/actions/runs/2", slow).await;
    let page = repo.poll_events(&opts(&RUNS, Some(&start))).await.unwrap();
    assert_eq!(ids(&page), ["run:3:1798027200000"]);
    let run = page.events[0].workflow_run.as_ref().unwrap();
    assert_eq!(run.conclusion.as_deref(), Some("failure"));

    serve(&server, GH_RUNS, runs(vec![newer.clone()])).await;
    let ended = gh_run(2, "completed", "08:01:00", "11:00:00");
    add(&server, "/repos/o/r/actions/runs/2", ended).await;
    let page = repo.poll_events(&opts(&RUNS, Some(&page))).await.unwrap();
    assert_eq!(page.events.len(), 1);
    assert!(page.events[0].id.starts_with("run:2:"));
    assert_eq!(page.next_poll_secs, 60);

    // Not asked for again. The first run is started once more: same run, new event.
    let mut again = gh_run(1, "completed", "08:00:00", "12:30:00");
    again["run_started_at"] = json!("2026-12-23T12:29:00Z");
    serve(&server, GH_RUNS, runs(vec![newer, again])).await;
    let page = repo.poll_events(&opts(&RUNS, Some(&page))).await.unwrap();
    assert_eq!(page.events.len(), 1);
    assert_ne!(page.events[0].id, "run:1:1798012800000");
}

#[tokio::test]
async fn an_unfinished_run_stays_known_when_its_event_has_to_wait_or_it_was_deleted() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    let runs = |runs: Vec<Value>| json!({"workflow_runs": runs});
    let open = |id| gh_run(id, "queued", "08:00:00", "08:00:00");
    serve(&server, GH_RUNS, runs(vec![open(3), open(2), open(1)])).await;
    let start = repo.poll_events(&opts(&RUNS, None)).await.unwrap();

    // 3 is gone, 1 and 2 ended long before the newest change.
    let newest = gh_run(4, "in_progress", "12:00:00", "12:00:00");
    serve(&server, GH_RUNS, runs(vec![newest])).await;
    for id in [1, 2] {
        let ended = gh_run(id, "completed", "08:00:00", &format!("{:02}:00:00", 8 + id));
        add(&server, &format!("{GH_RUNS}/{id}"), ended).await;
    }
    let mut o = opts(&RUNS, Some(&start));
    o.limit = Some(1);
    let first = repo.poll_events(&o).await.unwrap();
    assert!(first.has_more && first.events[0].id.starts_with("run:1:"));
    let second = repo.poll_events(&opts(&RUNS, Some(&first))).await.unwrap();
    assert_eq!(second.events.len(), 1);
    assert!(second.events[0].id.starts_with("run:2:"));
    let state: Value = serde_json::from_str(&second.cursor).unwrap();
    assert_eq!(state["runs"]["pending"], json!(["4"]));
}

#[tokio::test]
async fn gitlab_asks_for_changes_since_the_cursor() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitLab).await;
    let pipeline = |id: u64, status: &str, at: &str| {
        json!({"id": id, "status": status, "ref": "main", "created_at": "2026-12-23T08:00:00.000Z",
               "updated_at": format!("2026-12-23T{at}Z")})
    };
    let mr = |number: u64, at: &str| {
        json!({"iid": number, "title": "MR", "state": "opened", "source_branch": "a",
               "target_branch": "main", "created_at": format!("2026-12-23T{at}Z"),
               "updated_at": format!("2026-12-23T{at}Z")})
    };
    let mocks = async |since: Option<&str>, pipelines: Value, mrs: Value| {
        server.reset().await;
        for (at, body) in [("pipelines", pipelines), ("merge_requests", mrs)] {
            let mock = Mock::given(method("GET"))
                .and(path(format!("/projects/o%2Fr/{at}")))
                .and(query_param("order_by", "updated_at"))
                .and(query_param("sort", "desc"));
            let mock = match since {
                Some(since) => mock.and(query_param("updated_after", since)),
                None => mock.and(query_param_is_missing("updated_after")),
            };
            mock.respond_with(ResponseTemplate::new(200).set_body_json(body))
                .expect(1)
                .mount(&server)
                .await;
        }
    };
    mocks(
        None,
        json!([pipeline(1, "running", "08:30:00.500")]),
        json!([mr(1, "08:30:00.500")]),
    )
    .await;
    let start = repo.poll_events(&opts(&[], None)).await.unwrap();
    assert!(start.events.is_empty());
    mocks(
        Some("2026-12-23T08:30:00.500Z"),
        json!([pipeline(1, "success", "08:40:00.000")]),
        json!([mr(2, "08:35:00.000")]),
    )
    .await;
    let page = repo.poll_events(&opts(&[], Some(&start))).await.unwrap();
    assert_eq!(
        kinds(&page),
        [
            EventKind::PullRequestOpened,
            EventKind::WorkflowRunCompleted
        ]
    );
    server.verify().await;
}

#[tokio::test]
async fn gitea_and_forgejo_runs() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::Gitea).await;
    let gitea = json!({
        "id": 7, "path": "ci.yml@refs/heads/main", "display_title": "Fix", "status": "completed",
        "conclusion": "success", "head_branch": "main", "head_sha": "abc", "run_number": 3,
        "started_at": "2026-12-23T10:00:00+01:00", "completed_at": "2026-12-23T10:05:00+01:00",
    });
    let forgejo = json!({
        "id": 8, "workflow_id": "ci.yml", "title": "Fix", "status": "running", "prettyref": "main",
        "commit_sha": "abc", "index_in_repo": 4, "created": "2026-12-23T10:00:00+01:00",
        "updated": "2026-12-23T10:01:00+01:00", "started": "2026-12-23T10:00:10+01:00",
        "stopped": "1970-01-01T01:00:00+01:00",
    });
    let runs = |runs: Vec<Value>| json!({"total_count": 2, "workflow_runs": runs});
    serve(&server, GH_RUNS, runs(vec![forgejo.clone(), gitea.clone()])).await;
    let start = repo.poll_events(&opts(&RUNS, None)).await.unwrap();
    assert!(start.events.is_empty());
    assert_eq!(start.next_poll_secs, 30);

    let mut failed = forgejo;
    failed["status"] = json!("failure");
    failed["stopped"] = json!("2026-12-23T10:09:00+01:00");
    failed["updated"] = json!("2026-12-23T10:09:01+01:00");
    serve(&server, GH_RUNS, runs(vec![failed, gitea])).await;
    let page = repo.poll_events(&opts(&RUNS, Some(&start))).await.unwrap();
    assert_eq!(page.events.len(), 1);
    let run = page.events[0].workflow_run.as_ref().unwrap();
    assert_eq!(run.conclusion.as_deref(), Some("failure"));
    assert_eq!(
        (run.run_number, run.branch.as_deref()),
        (Some(4), Some("main"))
    );
    assert_eq!(
        page.events[0].timestamp.to_rfc3339(),
        "2026-12-23T09:09:00+00:00"
    );

    let listed = repo
        .list_workflow_runs(&crate::ListWorkflowRunsOpts {
            workflow_id: Some("ci.yml".into()),
            status: Some("success".into()),
            limit: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].id.as_str(), listed[0].name.as_str()),
        ("7", "Fix")
    );
}

#[tokio::test]
async fn reads_pages_only_as_far_as_needed_and_says_when_it_stopped_early() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    serve(&server, GH_PULLS, json!([gh_pr(1, "08:00:00", "08:00:00")])).await;
    let start = repo.poll_events(&opts(&PULLS, None)).await.unwrap();

    let link = |n: u32| format!("<{}{GH_PULLS}?page={n}>; rel=\"next\"", server.uri());
    server.reset().await;
    let pages = [
        gh_pr(3, "10:00:00", "10:00:00"),
        gh_pr(1, "08:00:00", "08:00:00"),
        gh_pr(0, "07:00:00", "07:00:00"),
    ];
    for (i, pr) in pages.into_iter().enumerate() {
        let mock = Mock::given(method("GET")).and(path(GH_PULLS));
        let mock = match i {
            0 => mock.and(query_param_is_missing("page")),
            _ => mock.and(query_param("page", i.to_string())),
        };
        let last_read = i == 2;
        mock.respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", link(i as u32 + 1).as_str())
                .set_body_json(json!([pr])),
        )
        // The page with the known pull request still is in the overlap, the next is too old.
        .expect(1)
        .named(format!("page {i}, last: {last_read}"))
        .mount(&server)
        .await;
    }
    let page = repo.poll_events(&opts(&PULLS, Some(&start))).await.unwrap();
    assert_eq!(ids(&page), ["pr:3:opened"]);
    assert!(!page.truncated);
    server.verify().await;

    let full: Vec<Value> = (0..MAX_ITEMS as u64)
        .map(|i| gh_pr(i + 10, "11:00:00", "11:00:00"))
        .collect();
    server.reset().await;
    Mock::given(method("GET"))
        .and(path(GH_PULLS))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", link(9).as_str())
                .set_body_json(json!(full)),
        )
        .mount(&server)
        .await;
    let page = repo.poll_events(&opts(&PULLS, Some(&page))).await.unwrap();
    assert!(page.truncated && page.has_more);
    assert_eq!(page.events.len(), DEFAULT_LIMIT);
}

#[tokio::test]
async fn an_unchanged_list_is_answered_from_the_cache() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    Mock::given(method("GET"))
        .and(header("if-none-match", "\"v1\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"v1\"")
                .set_body_json(json!([gh_pr(1, "08:00:00", "08:00:00")])),
        )
        .expect(1)
        .mount(&server)
        .await;
    let start = repo.poll_events(&opts(&PULLS, None)).await.unwrap();
    repo.poll_events(&opts(&PULLS, Some(&start))).await.unwrap();
    server.verify().await;
}

#[tokio::test]
async fn wrong_cursors_kinds_and_limits_are_errors() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    for cursor in [
        "",
        "nonsense",
        r#"{"v":1,"repo":"other/repo"}"#,
        r#"{"v":2,"repo":"o/r"}"#,
    ] {
        let mut o = opts(&PULLS, None);
        o.cursor = Some(cursor.into());
        let got = repo.poll_events(&o).await;
        assert!(
            matches!(got, Err(Error::Validation(_))),
            "{cursor}: {got:?}"
        );
    }
    // Same name on another host.
    let other = MockServer::start().await;
    serve(&other, GH_PULLS, json!([])).await;
    let opts_there = ClientOptions {
        forge: Some(ForgeKind::GitHub),
        base_url: Some(other.uri()),
        cli_credentials: false,
        ..Default::default()
    };
    let there = crate::open_url("https://other.example.com/o/r", opts_there).unwrap();
    let page = there.poll_events(&opts(&PULLS, None)).await.unwrap();
    let got = repo.poll_events(&opts(&PULLS, Some(&page))).await;
    assert!(matches!(got, Err(Error::Validation(_))), "{got:?}");
    let mut o = opts(&PULLS, None);
    o.limit = Some(0);
    assert!(matches!(
        repo.poll_events(&o).await,
        Err(Error::Validation(_))
    ));
    assert!("pull_request.exploded".parse::<EventKind>().is_err());
    for kind in EventKind::ALL {
        assert_eq!(kind.as_str().parse::<EventKind>().unwrap(), kind);
        assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
    }
}

#[tokio::test]
async fn a_backlog_of_runs_loses_neither_runs_nor_the_unfinished_ones() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    let slow: Vec<Value> = (1..=20)
        .map(|id| gh_run(id, "in_progress", "08:00:00", "08:00:00"))
        .collect();
    serve(&server, GH_RUNS, json!({"workflow_runs": slow})).await;
    let mut page = repo.poll_events(&opts(&RUNS, None)).await.unwrap();

    // 260 runs in pages of 50, those created last end last.
    let burst: Vec<Value> = (101..=360)
        .rev()
        .map(|id| match id {
            ..=200 => gh_run(id, "completed", "09:00:00", "09:05:00"),
            _ => gh_run(id, "completed", "09:01:00", "09:06:00"),
        })
        .collect();
    let add_burst = async || {
        for (i, runs) in burst.chunks(50).enumerate() {
            let mock = Mock::given(method("GET")).and(path(GH_RUNS));
            let mock = match i {
                0 => mock.and(query_param_is_missing("page")),
                _ => mock.and(query_param("page", i.to_string())),
            };
            let mut answer =
                ResponseTemplate::new(200).set_body_json(json!({"workflow_runs": runs}));
            if i < 5 {
                let next = format!("<{}{GH_RUNS}?page={}>; rel=\"next\"", server.uri(), i + 1);
                answer = answer.insert_header("link", next.as_str());
            }
            mock.respond_with(answer).mount(&server).await;
        }
    };
    server.reset().await;
    add_burst().await;
    for id in 1..=20 {
        let run = gh_run(id, "in_progress", "08:00:00", "08:00:00");
        add(&server, &format!("{GH_RUNS}/{id}"), run).await;
    }
    let mut got = HashSet::new();
    for has_more in [true, true, false] {
        page = repo.poll_events(&opts(&RUNS, Some(&page))).await.unwrap();
        assert_eq!((page.has_more, page.truncated), (has_more, false));
        for event in &page.events {
            assert!(got.insert(event.id.clone()), "{} twice", event.id);
        }
    }
    assert_eq!(got.len(), 260);

    // Now the slow ones end, 10 are read per poll.
    server.reset().await;
    add_burst().await;
    for id in 1..=20 {
        let run = gh_run(id, "completed", "08:00:00", "09:10:00");
        add(&server, &format!("{GH_RUNS}/{id}"), run).await;
    }
    for _ in 0..2 {
        page = repo.poll_events(&opts(&RUNS, Some(&page))).await.unwrap();
        assert_eq!(page.events.len(), 10);
    }
    let page = repo.poll_events(&opts(&RUNS, Some(&page))).await.unwrap();
    assert!(page.events.is_empty());
}

#[tokio::test]
async fn a_list_that_is_not_asked_for_keeps_its_position() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    let both = async |pr: Value, run: Value| {
        serve(&server, GH_PULLS, json!([pr])).await;
        add(&server, GH_RUNS, json!({"workflow_runs": [run]})).await;
    };
    let pr = gh_pr(1, "08:00:00", "08:00:00");
    both(pr.clone(), gh_run(1, "queued", "08:00:00", "08:00:00")).await;
    let start = repo.poll_events(&opts(&[], None)).await.unwrap();
    both(pr, gh_run(1, "completed", "08:00:00", "09:00:00")).await;
    let page = repo.poll_events(&opts(&PULLS, Some(&start))).await.unwrap();
    assert!(page.events.is_empty());
    let page = repo.poll_events(&opts(&[], Some(&page))).await.unwrap();
    assert_eq!(kinds(&page), RUNS);
}

#[tokio::test]
async fn items_that_move_between_pages_and_those_before_the_start_do_not_count_twice() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    let old = gh_pr(1, "08:00:00", "08:00:30");
    serve(&server, GH_PULLS, json!([old])).await;
    let start = repo.poll_events(&opts(&PULLS, None)).await.unwrap();
    // The second one was there already, only not among those read for the first cursor.
    let missed = gh_pr(2, "08:00:10", "08:00:10");
    let new = gh_pr(3, "08:01:00", "08:01:00");
    serve(&server, GH_PULLS, json!([new, new, old, missed])).await;
    let page = repo.poll_events(&opts(&PULLS, Some(&start))).await.unwrap();
    assert_eq!(ids(&page), ["pr:3:opened"]);
}

#[tokio::test]
async fn a_touched_gitlab_pipeline_keeps_its_event_id_and_a_stuck_one_is_let_go() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitLab).await;
    let pipelines = |list: &[(u64, &str, &str)]| {
        let one = |(id, status, at): &(u64, &str, &str)| {
            json!({"id": id, "status": status, "created_at": "2026-12-23T08:00:00Z",
                   "updated_at": format!("2026-12-23T{at}Z")})
        };
        Value::from_iter(list.iter().map(one))
    };
    let at = "/projects/o%2Fr/pipelines";
    serve(&server, at, pipelines(&[(9, "manual", "08:00:00")])).await;
    let start = repo.poll_events(&opts(&RUNS, None)).await.unwrap();
    assert_eq!(start.next_poll_secs, 30);
    serve(&server, at, pipelines(&[(1, "success", "09:00:00")])).await;
    let first = repo.poll_events(&opts(&RUNS, Some(&start))).await.unwrap();
    assert_eq!(first.next_poll_secs, 60);
    serve(&server, at, pipelines(&[(1, "success", "10:00:00")])).await;
    let quiet = repo.poll_events(&opts(&RUNS, Some(&first))).await.unwrap();
    assert!(quiet.events.is_empty());
    // By now the cursor has forgotten it.
    serve(&server, at, pipelines(&[(1, "success", "11:00:00")])).await;
    let again = repo.poll_events(&opts(&RUNS, Some(&quiet))).await.unwrap();
    assert_eq!(ids(&first), ["run:1:success"]);
    assert_eq!(ids(&again), ids(&first));
}

#[cfg(feature = "bitbucket")]
#[tokio::test]
async fn forges_without_events_say_so() {
    let repo = crate::open_url("https://bitbucket.org/o/r", ClientOptions::default()).unwrap();
    assert!(repo.event_kinds().is_empty());
    let got = repo.poll_events(&PollEventsOpts::default()).await;
    assert!(matches!(
        got,
        Err(Error::NotSupported {
            feature: "events",
            ..
        })
    ));
}
