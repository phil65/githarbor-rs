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
async fn github_finds_an_old_run_that_was_started_again() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    let mocks = async |queued: Vec<Value>, running: Vec<Value>, one: Option<Value>| {
        server.reset().await;
        let list = vec![gh_run(9, "completed", "12:00:00", "12:01:00")];
        for (status, runs) in [
            (None, list),
            (Some("queued"), queued),
            (Some("in_progress"), running),
        ] {
            let mock = Mock::given(method("GET")).and(path(GH_RUNS));
            let mock = match status {
                Some(status) => mock.and(query_param("status", status)),
                None => mock.and(query_param_is_missing("status")),
            };
            let body = json!({"workflow_runs": runs});
            mock.respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;
        }
        if let Some(run) = one {
            add(&server, &format!("{GH_RUNS}/{}", run["id"]), run).await;
        }
    };
    // Queued since weeks, so it never gets a runner.
    let mut stuck = gh_run(1, "queued", "08:00:00", "08:00:00");
    for time in ["created_at", "updated_at", "run_started_at"] {
        stuck[time] = json!("2026-12-01T08:00:00Z");
    }
    mocks(vec![stuck.clone()], vec![], None).await;
    let start = repo.poll_events(&opts(&RUNS, None)).await.unwrap();
    assert_eq!(start.next_poll_secs, 60);

    let now = Utc::now();
    let again = |status: &str| {
        let mut run = gh_run(2, status, "08:00:00", "12:31:00");
        run["run_started_at"] = json!(now.to_rfc3339());
        run["updated_at"] = json!(now.to_rfc3339());
        run
    };
    mocks(vec![stuck.clone(), again("queued")], vec![], None).await;
    let page = repo.poll_events(&opts(&RUNS, Some(&start))).await.unwrap();
    assert!(page.events.is_empty());
    assert_eq!(page.next_poll_secs, 30);
    // Known to be running from the list: not read one by one.
    mocks(vec![stuck.clone()], vec![again("in_progress")], None).await;
    let page = repo.poll_events(&opts(&RUNS, Some(&page))).await.unwrap();
    assert!(page.events.is_empty());
    mocks(vec![stuck], vec![], Some(again("completed"))).await;
    let page = repo.poll_events(&opts(&RUNS, Some(&page))).await.unwrap();
    assert_eq!(ids(&page), [format!("run:2:{}", now.timestamp_millis())]);
    let page = repo.poll_events(&opts(&RUNS, Some(&page))).await.unwrap();
    assert!(page.events.is_empty());
}

/// Answers copied from Gitea 28.5 and Forgejo 17, second repository of the server.
#[tokio::test]
async fn gitea_and_forgejo_find_an_old_run_that_was_started_again_and_ended() {
    for forgejo in [false, true] {
        let server = MockServer::start().await;
        let repo = repo(&server, ForgeKind::Gitea).await;
        let web = |id: u64, number: u64| {
            let last = if forgejo { number } else { id };
            format!("https://git.example.com/o/r/actions/runs/{last}")
        };
        let run = |id: u64, number: u64, start: &str, end: &str| {
            let at = |time: &str| format!("2026-12-23T{time}Z");
            if forgejo {
                json!({"id": id, "workflow_id": "ci.yml", "title": "Fix", "status": "success",
                       "index_in_repo": number, "html_url": web(id, number),
                       "created": at("08:00:00"), "started": at(start), "stopped": at(end)})
            } else {
                json!({"id": id, "path": "ci.yml@refs/heads/main", "status": "completed",
                       "conclusion": "success", "run_number": number, "html_url": web(id, number),
                       "created_at": at("08:00:00"), "started_at": at(start), "completed_at": at(end)})
            }
        };
        let task = |id: u64, run: u64, number: u64, at: &str| {
            json!({"id": id, "run_number": number, "url": web(run, number), "status": "success",
                   "created_at": format!("2026-12-23T{at}Z")})
        };
        let mocks = async |tasks: Vec<Value>, old: Option<Value>| {
            server.reset().await;
            if let Some(old) = old {
                add(&server, &format!("{GH_RUNS}/6"), old.clone()).await;
                // Gitea does not know this filter.
                if forgejo {
                    Mock::given(method("GET"))
                        .and(path(GH_RUNS))
                        .and(query_param("run_number", "1"))
                        .respond_with(
                            ResponseTemplate::new(200)
                                .set_body_json(json!({"workflow_runs": [old]})),
                        )
                        .mount(&server)
                        .await;
                }
            }
            let list = json!({"workflow_runs": [run(9, 4, "12:00:00", "12:01:00")]});
            add(&server, GH_RUNS, list).await;
            let tasks = json!({"workflow_runs": tasks});
            add(&server, "/repos/o/r/actions/tasks", tasks).await;
        };
        let first = [
            task(12, 9, 4, "12:00:00"),
            task(11, 7, 2, "08:00:20"),
            task(10, 6, 1, "08:00:00"),
        ];
        mocks(first.to_vec(), None).await;
        let start = repo.poll_events(&opts(&RUNS, None)).await.unwrap();
        assert!(start.events.is_empty());
        let mut tasks = vec![task(13, 6, 1, "12:30:00")];
        tasks.extend(first);
        mocks(tasks, Some(run(6, 1, "12:30:00", "12:30:05"))).await;
        let page = repo.poll_events(&opts(&RUNS, Some(&start))).await.unwrap();
        assert_eq!(ids(&page), ["run:6:1798029000000"], "forgejo: {forgejo}");
        let last = repo.poll_events(&opts(&RUNS, Some(&page))).await.unwrap();
        assert!(last.events.is_empty());
        // Nothing new in the list of runs, but it need not be read again.
        let state: Value = serde_json::from_str(&last.cursor).unwrap();
        assert_eq!(state["runs"]["newest"], json!("2026-12-23T12:30:00Z"));
        // Done before the start, which is not news.
        let start = repo.poll_events(&opts(&RUNS, None)).await.unwrap();
        let page = repo.poll_events(&opts(&RUNS, Some(&start))).await.unwrap();
        assert!(page.events.is_empty(), "forgejo: {forgejo}, {page:?}");
    }
}

/// Forgejo sends everything when no page is given, and has no `Link` header here.
#[tokio::test]
async fn forgejo_runs_are_read_by_page_number() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::Gitea).await;
    let all: Vec<Value> = (1..=120)
        .rev()
        .map(|id| {
            json!({"id": id, "workflow_id": "ci.yml", "title": "Fix", "status": "success",
                   "index_in_repo": id, "created": "2026-12-23T10:00:00Z",
                   "started": "2026-12-23T10:00:00Z", "stopped": "2026-12-23T10:01:00Z"})
        })
        .collect();
    for (i, runs) in all.chunks(50).enumerate() {
        Mock::given(method("GET"))
            .and(path(GH_RUNS))
            .and(query_param("page", (i + 1).to_string()))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"total_count": 120, "workflow_runs": runs})),
            )
            .expect(if i == 2 { 1 } else { 2 })
            .mount(&server)
            .await;
    }
    for (limit, count) in [(None, 120), (Some(60), 60)] {
        let opts = crate::ListWorkflowRunsOpts {
            limit,
            ..Default::default()
        };
        let runs = repo.list_workflow_runs(&opts).await.unwrap();
        assert_eq!(runs.len(), count);
    }
    server.verify().await;
}

#[tokio::test]
async fn gitea_and_forgejo_start_with_old_runs_that_are_running() {
    for (names, status) in [("running", "running"), ("in_progress", "in_progress")] {
        let server = MockServer::start().await;
        let repo = repo(&server, ForgeKind::Gitea).await;
        let run = |id: u64, status: &str| {
            json!({"id": id, "run_number": id, "path": "ci.yml", "status": status,
                   "created_at": "2026-12-23T08:00:00Z"})
        };
        let answer = |code: u16, runs: Vec<Value>| {
            ResponseTemplate::new(code).set_body_json(json!({"workflow_runs": runs}))
        };
        Mock::given(path(GH_RUNS))
            .and(query_param_is_missing("status"))
            .respond_with(answer(200, vec![run(90, "success")]))
            .mount(&server)
            .await;
        Mock::given(path(GH_RUNS))
            .and(query_param("status", names))
            .respond_with(answer(200, vec![run(2, status)]))
            .mount(&server)
            .await;
        // The names of the other forge.
        Mock::given(path(GH_RUNS))
            .respond_with(answer(400, vec![]))
            .mount(&server)
            .await;
        let start = repo.poll_events(&opts(&RUNS, None)).await.unwrap();
        let state: Value = serde_json::from_str(&start.cursor).unwrap();
        assert_eq!(state["runs"]["pending"], json!(["2"]), "{names}");
    }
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

const COMMENTS: [EventKind; 2] = [EventKind::IssueCommented, EventKind::PullRequestCommented];
const GH_COMMENTS: &str = "/repos/o/r/issues/comments";
const GH_DIFF_COMMENTS: &str = "/repos/o/r/pulls/comments";
const GL_EVENTS: &str = "/projects/o%2Fr/events";

fn at(time: &str) -> String {
    format!("2026-12-23T{time}Z")
}

fn gh_comment(id: u64, page: &str, number: u64, time: &str) -> Value {
    json!({
        "id": id, "body": "hi", "user": {"login": "ann"}, "created_at": at(time), "updated_at": at(time),
        "html_url": format!("https://git.example.com/o/r/{page}/{number}#issuecomment-{id}"),
        "issue_url": format!("https://api.example.com/repos/o/r/issues/{number}"),
    })
}

fn gh_diff_comment(id: u64, number: u64, time: &str) -> Value {
    json!({
        "id": id, "body": "typo", "created_at": at(time), "in_reply_to_id": 1,
        "html_url": format!("https://git.example.com/o/r/pull/{number}#discussion_r{id}"),
        "pull_request_url": format!("https://api.example.com/repos/o/r/pulls/{number}"),
    })
}

#[tokio::test]
async fn github_comments_come_from_two_lists() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    let old = gh_comment(1, "issues", 5, "09:00:00");
    serve(&server, GH_COMMENTS, json!([old])).await;
    add(&server, GH_DIFF_COMMENTS, json!([])).await;
    let start = repo.poll_events(&opts(&COMMENTS, None)).await.unwrap();
    assert!(start.events.is_empty());

    // Both lists count their ids on their own.
    let talk = json!([
        gh_comment(3, "pull", 7, "09:01:00"),
        gh_comment(2, "issues", 5, "09:00:00"),
        old
    ]);
    serve(&server, GH_COMMENTS, talk).await;
    let diff = json!([gh_diff_comment(3, 7, "09:00:30")]);
    add(&server, GH_DIFF_COMMENTS, diff).await;
    let page = repo
        .poll_events(&opts(&COMMENTS, Some(&start)))
        .await
        .unwrap();
    assert_eq!(ids(&page), ["comment:2", "diff_comment:3", "comment:3"]);
    assert_eq!(
        kinds(&page),
        [
            EventKind::IssueCommented,
            EventKind::PullRequestCommented,
            EventKind::PullRequestCommented
        ]
    );
    let numbers: Vec<_> = page.events.iter().map(|e| e.number.unwrap()).collect();
    assert_eq!(numbers, [5, 7, 7]);
    let comment = page.events[1].comment.as_ref().unwrap();
    assert_eq!(comment.reply_to.as_deref(), Some("1"));
    let again = repo
        .poll_events(&opts(&COMMENTS, Some(&page)))
        .await
        .unwrap();
    assert!(again.events.is_empty(), "{again:?}");

    // Started with issues only: a comment on a diff from before is no news when that kind is added.
    serve(&server, GH_COMMENTS, json!([old])).await;
    let diff = json!([gh_diff_comment(3, 7, "10:00:00")]);
    add(&server, GH_DIFF_COMMENTS, diff).await;
    let only = [EventKind::IssueCommented];
    let start = repo.poll_events(&opts(&only, None)).await.unwrap();
    let page = repo
        .poll_events(&opts(&COMMENTS, Some(&start)))
        .await
        .unwrap();
    assert!(page.events.is_empty(), "{page:?}");

    // The repository can have the name of a page.
    let mut comment = gh_comment(9, "issues", 5, "11:00:00");
    comment["html_url"] = json!("https://git.example.com/o/pull/issues/5#issuecomment-9");
    serve(&server, GH_COMMENTS, json!([comment])).await;
    add(&server, GH_DIFF_COMMENTS, json!([])).await;
    let page = repo
        .poll_events(&opts(&COMMENTS, Some(&page)))
        .await
        .unwrap();
    assert_eq!(kinds(&page), [EventKind::IssueCommented]);
}

#[tokio::test]
async fn github_reviews_are_read_from_the_changed_pull_requests() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    let only = [EventKind::PullRequestReviewed];
    let review = |id: u64, state: &str, time: Option<&str>| {
        json!({"id": id, "state": state, "body": "", "user": {"login": "ann"},
               "commit_id": "abc", "submitted_at": time.map(at)})
    };
    let reviews_of = |number: u64| format!("{GH_PULLS}/{number}/reviews");
    // Reviewed in the second it starts: that is of the past.
    let old = gh_pr(1, "08:00:00", "09:00:00");
    serve(&server, GH_PULLS, json!([old])).await;
    let first = review(1, "COMMENTED", Some("09:00:00"));
    add(&server, &reviews_of(1), json!([first])).await;
    let start = repo.poll_events(&opts(&only, None)).await.unwrap();

    // Another one in the same second, and the draft of the caller.
    serve(&server, GH_PULLS, json!([old])).await;
    let all = json!([
        first,
        review(2, "APPROVED", Some("09:00:00")),
        review(3, "PENDING", None)
    ]);
    add(&server, &reviews_of(1), all).await;
    let page = repo.poll_events(&opts(&only, Some(&start))).await.unwrap();
    assert_eq!(ids(&page), ["review:2"]);
    let found = page.events[0].review.as_ref().unwrap();
    assert_eq!(
        (found.state.as_str(), page.events[0].number),
        ("approved", Some(1))
    );
    let page = repo.poll_events(&opts(&only, Some(&page))).await.unwrap();
    assert!(page.events.is_empty() && !page.has_more);

    // More than one poll reads, two reviews each, many in the same second.
    let count = MAX_REVIEW_READS as u64 * 2 + 5;
    server.reset().await;
    let mut prs = Vec::new();
    for i in 0..count {
        let number = 100 + i;
        let time = if i < 30 { "10:00:00" } else { "10:30:00" };
        prs.insert(0, gh_pr(number, "08:00:00", time));
        // One is from long before the last change of the pull request.
        let both = json!([
            review(number * 10, "COMMENTED", Some("09:30:00")),
            review(number * 10 + 1, "CHANGES_REQUESTED", Some(time))
        ]);
        add(&server, &reviews_of(number), both).await;
    }
    add(&server, GH_PULLS, json!(prs)).await;
    let (mut seen, mut last, mut polls) = (HashSet::new(), page, 0);
    loop {
        let mut o = opts(&only, Some(&last));
        o.limit = Some(33);
        last = repo.poll_events(&o).await.unwrap();
        for event in &last.events {
            assert!(seen.insert(event.id.clone()), "{} twice", event.id);
        }
        polls += 1;
        assert!(polls < 20);
        if !last.has_more {
            break;
        }
    }
    assert_eq!(seen.len(), count as usize * 2);
    assert!(!last.truncated);
}

#[tokio::test]
async fn github_releases_and_pushes() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    let release = |id: u64, draft: bool, published: Option<&str>| {
        json!({"id": id, "tag_name": format!("v{id}"), "draft": draft, "prerelease": false,
               "created_at": at("01:00:00"), "published_at": published.map(at)})
    };
    let push = |id: u64, kind: &str, git_ref: &str, before: &str, time: &str| {
        json!({"id": id, "activity_type": kind, "ref": git_ref, "before": before, "after": "b1",
               "timestamp": at(time), "actor": {"login": "ann"}})
    };
    let (releases, activity) = ("/repos/o/r/releases", "/repos/o/r/activity");
    let only = [EventKind::ReleasePublished, EventKind::BranchPushed];
    let old_push = push(1, "push", "refs/heads/main", "a0", "09:00:00");
    serve(
        &server,
        releases,
        json!([release(1, false, Some("09:00:00"))]),
    )
    .await;
    add(&server, activity, json!([old_push])).await;
    let start = repo.poll_events(&opts(&only, None)).await.unwrap();

    // A release is not where its time would put it.
    let list = json!([
        release(4, true, None),
        release(1, false, Some("09:00:00")),
        release(3, false, Some("09:10:00"))
    ]);
    serve(&server, releases, list).await;
    let zeros = "0".repeat(40);
    let log = json!([
        push(6, "push", "refs/tags/v3", "a0", "09:09:00"),
        push(5, "branch_deletion", "refs/heads/old", "a0", "09:08:00"),
        push(4, "force_push", "refs/heads/topic", "a1", "09:07:00"),
        push(3, "branch_creation", "refs/heads/topic", &zeros, "09:06:00"),
        push(2, "pr_merge", "refs/heads/main", "a0", "09:05:00"),
        old_push
    ]);
    add(&server, activity, log).await;
    let page = repo.poll_events(&opts(&only, Some(&start))).await.unwrap();
    assert_eq!(ids(&page), ["push:2", "push:3", "push:4", "release:3"]);
    let pushes: Vec<_> = page.events.iter().filter_map(|e| e.push.clone()).collect();
    let seen: Vec<_> = pushes
        .iter()
        .map(|p| (p.branch.as_deref().unwrap(), p.before.as_deref(), p.forced))
        .collect();
    assert_eq!(
        seen,
        [
            ("main", Some("a0"), Some(false)),
            ("topic", None, Some(false)),
            ("topic", Some("a1"), Some(true))
        ]
    );
    assert_eq!(page.events[3].release.as_ref().unwrap().tag_name, "v3");
    let page = repo.poll_events(&opts(&only, Some(&page))).await.unwrap();
    assert!(page.events.is_empty(), "{page:?}");
}

#[tokio::test]
async fn gitlab_comments_and_pushes_are_in_its_feed() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitLab).await;
    assert!(!repo.event_kinds().contains(&EventKind::PullRequestReviewed));
    let releases = "/projects/o%2Fr/releases";
    let note = |id: u64, kind: &str, time: &str| {
        json!({"id": id + 1000, "created_at": at(time), "note": {
            "id": id, "body": "hi", "author": {"username": "ann"}, "created_at": at(time),
            "noteable_type": kind, "noteable_iid": (kind != "Commit").then_some(4), "system": false}})
    };
    let push = |id: u64, data: Value, time: &str| json!({"id": id, "created_at": at(time), "author": {"username": "ann"}, "push_data": data});
    let branch = |action: &str| {
        json!({"action": action, "ref_type": "branch", "ref": "main",
               "commit_from": "a", "commit_to": "b"})
    };
    let release = |tag: &str, time: &str| json!({"tag_name": tag, "created_at": at(time), "released_at": "2020-01-01T00:00:00Z"});
    let feed = async |action: &str, after: Option<&'static str>, pages: Vec<Value>| {
        let count = pages.len();
        for (i, body) in pages.into_iter().enumerate() {
            let next = if i + 1 < count {
                (i + 2).to_string()
            } else {
                String::new()
            };
            Mock::given(method("GET"))
                .and(path(GL_EVENTS))
                .and(query_param("action", action))
                .and(query_param("page", (i + 1).to_string()))
                .and(move |request: &wiremock::Request| {
                    let mut query = request.url.query_pairs();
                    let day = query.find(|(key, _)| key == "after").map(|(_, day)| day);
                    day.as_deref() == after
                })
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("x-next-page", next.as_str())
                        .set_body_json(body),
                )
                .mount(&server)
                .await;
        }
    };
    let only = [
        EventKind::IssueCommented,
        EventKind::PullRequestCommented,
        EventKind::ReleasePublished,
        EventKind::BranchPushed,
    ];
    feed(
        "commented",
        None,
        vec![json!([note(1, "Issue", "09:00:00")])],
    )
    .await;
    let old = json!([push(10, branch("pushed"), "09:00:00")]);
    feed("pushed", None, vec![old]).await;
    add(&server, releases, json!([release("v1", "09:00:00")])).await;
    let start = repo.poll_events(&opts(&only, None)).await.unwrap();
    assert!(start.events.is_empty());

    server.reset().await;
    // An entry came while the pages were read, so one of them is on both.
    let first = json!([
        note(4, "Commit", "09:04:00"),
        note(3, "MergeRequest", "09:03:00")
    ]);
    let second = json!([
        note(3, "MergeRequest", "09:03:00"),
        note(2, "Issue", "09:02:00")
    ]);
    let third = json!([note(1, "Issue", "09:00:00"), note(0, "Issue", "08:00:00")]);
    feed(
        "commented",
        Some("2026-12-21"),
        vec![first, second, third, json!([])],
    )
    .await;
    let bulk = json!({"action": "pushed", "ref_type": "branch", "ref": null, "ref_count": 9});
    let tag = json!({"action": "created", "ref_type": "tag", "ref": "v2"});
    let pushes = json!([
        push(14, bulk, "09:14:00"),
        push(13, tag, "09:13:00"),
        push(12, branch("removed"), "09:12:00"),
        push(11, branch("pushed"), "09:11:00"),
    ]);
    feed("pushed", Some("2026-12-21"), vec![pushes]).await;
    let list = json!([release("v2", "09:20:00"), release("v1", "09:00:00")]);
    add(&server, releases, list).await;
    let page = repo.poll_events(&opts(&only, Some(&start))).await.unwrap();
    let release_id = format!(
        "release:v2:{}",
        at("09:20:00")
            .parse::<DateTime<Utc>>()
            .unwrap()
            .timestamp_millis()
    );
    assert_eq!(
        ids(&page),
        [
            "comment:2",
            "comment:3",
            "push:11",
            "push:14",
            release_id.as_str()
        ]
    );
    assert_eq!(
        page.events[1].comment.as_ref().unwrap().url.as_deref(),
        Some("https://git.example.com/o/r/-/merge_requests/4#note_3")
    );
    let push = |i: usize| page.events[i].push.as_ref().unwrap();
    assert_eq!(push(2).branch.as_deref(), Some("main"));
    assert_eq!((push(3).branch.as_ref(), push(3).forced), (None, None));
    let page = repo.poll_events(&opts(&only, Some(&page))).await.unwrap();
    assert!(page.events.is_empty(), "{page:?}");
}

fn gt_comment(id: u64, pull: bool, created: &str) -> Value {
    gt_edited_comment(id, pull, created, created)
}

fn gt_edited_comment(id: u64, pull: bool, created: &str, updated: &str) -> Value {
    let (issue, pr) = match pull {
        false => ("https://git.example.com/o/r/issues/5", ""),
        true => ("", "https://git.example.com/o/r/pulls/7"),
    };
    json!({"id": id, "body": "hi", "created_at": at(created), "updated_at": at(updated),
           "issue_url": issue, "pull_request_url": pr})
}

#[tokio::test]
async fn gitea_comments_start_at_the_end_of_the_list() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::Gitea).await;
    let list = GH_COMMENTS;
    let answer = |body: Value, total: usize| {
        ResponseTemplate::new(200)
            .insert_header("x-total-count", total.to_string().as_str())
            .set_body_json(body)
    };
    let get = || Mock::given(method("GET")).and(path(list));
    get()
        .and(query_param("limit", "1"))
        .and(query_param_is_missing("page"))
        .respond_with(answer(json!([gt_comment(1, false, "01:00:00")]), 4))
        .mount(&server)
        .await;
    // The last one was deleted after they were counted.
    for (page, body) in [
        ("4", json!([])),
        ("3", json!([gt_comment(3, false, "09:00:00")])),
    ] {
        get()
            .and(query_param("limit", "1"))
            .and(query_param("page", page))
            .respond_with(answer(body, 3))
            .mount(&server)
            .await;
    }
    let same_second = [
        gt_comment(2, false, "09:00:00"),
        gt_comment(3, false, "09:00:00"),
    ];
    get()
        .and(query_param("since", at("09:00:00")))
        .respond_with(answer(json!(same_second), 2))
        .mount(&server)
        .await;
    let start = repo.poll_events(&opts(&COMMENTS, None)).await.unwrap();
    assert!(start.events.is_empty());

    // An old one was edited, and there are 320 new ones over some minutes.
    let mut all = vec![gt_edited_comment(1, false, "01:00:00", "09:30:00")];
    all.extend(same_second);
    for i in 0..320u64 {
        let time = format!("09:{:02}:{:02}", 1 + i / 60, i % 60);
        all.push(gt_comment(100 + i, i % 2 == 0, &time));
    }
    let (mut last, mut seen, mut polls) = (start, Vec::new(), 0);
    loop {
        server.reset().await;
        // What the server would find for the cursor. It filters by the last edit, so nothing is out.
        for (i, page) in all.chunks(50).enumerate() {
            get()
                .and(query_param("page", (i + 1).to_string()))
                .respond_with(answer(json!(page), all.len()))
                .mount(&server)
                .await;
        }
        let mut o = opts(&COMMENTS, Some(&last));
        o.limit = Some(150);
        last = repo.poll_events(&o).await.unwrap();
        seen.extend(last.events.iter().map(|e| e.id.clone()));
        polls += 1;
        assert!(polls < 9 && !last.truncated);
        if !last.has_more {
            break;
        }
    }
    let expected: Vec<_> = (100..420).map(|id| format!("comment:{id}")).collect();
    assert_eq!(seen, expected);
    // The edit counts, so it is not read again and again.
    let cursor: Value = serde_json::from_str(&last.cursor).unwrap();
    assert_eq!(cursor["comments"]["newest"], at("09:30:00"));

    // A repository without any: all that come later are new.
    let page_of = |body: Value, total| get().respond_with(answer(body, total)).mount(&server);
    server.reset().await;
    page_of(json!([]), 0).await;
    let start = repo.poll_events(&opts(&COMMENTS, None)).await.unwrap();
    server.reset().await;
    page_of(json!([gt_comment(1, true, "01:00:00")]), 1).await;
    let page = repo
        .poll_events(&opts(&COMMENTS, Some(&start)))
        .await
        .unwrap();
    assert_eq!(kinds(&page), [EventKind::PullRequestCommented]);
    assert_eq!(page.events[0].number, Some(7));
}

#[tokio::test]
async fn gitea_releases_are_known_by_id_and_reviews_by_their_last_change() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::Gitea).await;
    assert!(!repo.event_kinds().contains(&EventKind::BranchPushed));
    let got = repo
        .poll_events(&opts(&[EventKind::BranchPushed], None))
        .await;
    assert!(matches!(got, Err(Error::NotSupported { .. })), "{got:?}");

    let only = [EventKind::ReleasePublished];
    let release = |id: u64, time: &str| {
        json!({"id": id, "tag_name": format!("v{id}"), "draft": false, "prerelease": false,
               "created_at": at(time), "published_at": at(time)})
    };
    let list = async |releases: Value, total: &str| {
        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r/releases"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-total-count", total)
                    .set_body_json(releases),
            )
            .mount(&server)
            .await;
    };
    list(json!([release(3, "09:00:00"), release(2, "08:00:00")]), "3").await;
    let start = repo.poll_events(&opts(&only, None)).await.unwrap();
    // For a tag that is older than the newest release by far more than the overlap. The time of the
    // newest one does not move.
    let both = json!([
        release(3, "09:00:00"),
        release(5, "08:50:00"),
        release(4, "08:40:00")
    ]);
    list(both, "5").await;
    let mut o = opts(&only, Some(&start));
    o.limit = Some(1);
    let page = repo.poll_events(&o).await.unwrap();
    assert_eq!((ids(&page), page.has_more), (vec!["release:4"], true));
    let page = repo.poll_events(&opts(&only, Some(&page))).await.unwrap();
    assert_eq!(ids(&page), ["release:5"]);
    // One was deleted, so an old one moved up.
    list(
        json!([
            release(3, "09:00:00"),
            release(4, "08:40:00"),
            release(2, "08:00:00")
        ]),
        "4",
    )
    .await;
    let page = repo.poll_events(&opts(&only, Some(&page))).await.unwrap();
    assert!(page.events.is_empty() && !page.truncated, "{page:?}");
    // Another one was deleted, and the oldest now is on the page, which has all there are.
    list(
        json!([
            release(3, "09:00:00"),
            release(2, "08:00:00"),
            release(1, "07:00:00")
        ]),
        "3",
    )
    .await;
    let page = repo.poll_events(&opts(&only, Some(&page))).await.unwrap();
    assert!(page.events.is_empty(), "{page:?}");
    // All are known, so one with any time is new.
    list(
        json!([
            release(3, "09:00:00"),
            release(2, "08:00:00"),
            release(1, "07:00:00"),
            release(6, "06:00:00")
        ]),
        "4",
    )
    .await;
    let page = repo.poll_events(&opts(&only, Some(&page))).await.unwrap();
    assert_eq!(ids(&page), ["release:6"]);
    // Two of the same time, one per page, that push the oldest off.
    let mut o = opts(&only, None);
    o.cursor = Some(
        json!({"v": 1, "repo": "https://git.example.com/o/r", "releases": {"partial": true,
               "seen": {"release:1": at("07:00:00"), "release:3": at("09:00:00")}}})
        .to_string(),
    );
    list(
        json!([
            release(3, "09:00:00"),
            release(8, "08:00:00"),
            release(7, "08:00:00")
        ]),
        "9",
    )
    .await;
    o.limit = Some(1);
    let first = repo.poll_events(&o).await.unwrap();
    let second = repo.poll_events(&opts(&only, Some(&first))).await.unwrap();
    assert_eq!(
        (ids(&first), ids(&second)),
        (vec!["release:7"], vec!["release:8"])
    );
    // Nothing on the page is known.
    list(json!([release(9, "12:00:00")]), "9").await;
    let page = repo.poll_events(&opts(&only, Some(&page))).await.unwrap();
    assert!(page.truncated);

    let only = [EventKind::PullRequestReviewed];
    let review = |id: u64, state: &str, started: &str, updated: &str, dismissed: bool| {
        json!({"id": id, "state": state, "dismissed": dismissed, "submitted_at": at(started),
               "updated_at": at(updated)})
    };
    serve(&server, GH_PULLS, json!([])).await;
    let start = repo.poll_events(&opts(&only, None)).await.unwrap();
    let mut cursor: Value = serde_json::from_str(&start.cursor).unwrap();
    cursor["reviews"] = json!({"newest": at("10:00:00"), "start": at("10:00:00")});
    let mut o = opts(&only, None);
    o.cursor = Some(cursor.to_string());
    let changed = json!([{"number": 7, "title": "PR", "state": "open", "created_at": at("08:00:00"),
        "updated_at": at("10:40:00"), "head": {"ref": "a"}, "base": {"ref": "main"}}]);
    serve(&server, GH_PULLS, changed).await;
    let all = json!([
        review(1, "APPROVED", "07:00:00", "07:00:00", false),
        review(2, "APPROVED", "07:00:00", "10:40:00", true),
        review(3, "REQUEST_REVIEW", "10:40:00", "10:40:00", false),
        review(4, "PENDING", "10:40:00", "10:40:00", false),
        review(5, "REQUEST_CHANGES", "09:00:00", "10:40:00", false)
    ]);
    add(&server, "/repos/o/r/pulls/7/reviews", all).await;
    let page = repo.poll_events(&o).await.unwrap();
    assert_eq!(ids(&page), ["review:5"]);
    let found = page.events[0].review.as_ref().unwrap();
    assert_eq!(found.state, "changes_requested");
}

#[tokio::test]
async fn an_old_cursor_starts_the_new_lists_now_and_no_kinds_means_the_first_ones() {
    let server = MockServer::start().await;
    let repo = repo(&server, ForgeKind::GitHub).await;
    // As the first version wrote it.
    let old = PollEventsOpts {
        cursor: Some(format!(
            r#"{{"v":1,"repo":"https://git.example.com/o/r","pulls":{{"start":"{0}","newest":"{0}","seen":{{}}}},"runs":{{"newest":null,"seen":{{}}}}}}"#,
            at("08:00:00")
        )),
        ..Default::default()
    };
    // Any request to another list would be a 404.
    serve(&server, GH_PULLS, json!([gh_pr(2, "09:00:00", "09:00:00")])).await;
    add(&server, GH_RUNS, json!({"workflow_runs": []})).await;
    let page = repo.poll_events(&old).await.unwrap();
    assert_eq!(ids(&page), ["pr:2:opened"]);
    assert_eq!(page.events[0].number, Some(2));

    let talk = json!([gh_comment(1, "issues", 5, "08:59:00")]);
    add(&server, GH_COMMENTS, talk).await;
    add(&server, GH_DIFF_COMMENTS, json!([])).await;
    let mixed = PollEventsOpts {
        kinds: vec![EventKind::PullRequestOpened, EventKind::IssueCommented],
        ..old
    };
    let page = repo.poll_events(&mixed).await.unwrap();
    assert_eq!(ids(&page), ["pr:2:opened"], "the comment is of the past");
    serve(
        &server,
        GH_COMMENTS,
        json!([gh_comment(2, "issues", 5, "09:30:00")]),
    )
    .await;
    add(&server, GH_DIFF_COMMENTS, json!([])).await;
    let only = [EventKind::IssueCommented];
    let page = repo.poll_events(&opts(&only, Some(&page))).await.unwrap();
    assert_eq!(ids(&page), ["comment:2"]);
}
