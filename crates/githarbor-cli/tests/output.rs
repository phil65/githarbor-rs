//! The program itself, with something else than a patient reader at the other end of its output.

use std::process::{Command, Stdio};

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const REPO: &str = "https://github.com/o/r";

async fn server() -> MockServer {
    let server = MockServer::start().await;
    let issue = |number: u64| {
        let title = "x".repeat(200);
        serde_json::json!({ "number": number, "title": title, "state": "open" })
    };
    let issues: Vec<_> = (1..=100).map(issue).collect();
    let run = serde_json::json!({
        "id": 5, "name": "ci", "status": "completed", "conclusion": "failure"
    });
    for (route, body) in [
        ("issues", serde_json::json!(issues)),
        ("actions/runs/5", run),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/o/r/{route}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    server
}

fn githarbor(server: &MockServer, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_githarbor"));
    command
        .args(["--no-cli-credentials", "--base-url", &server.uri()])
        .args(args);
    command
}

#[tokio::test]
async fn a_reader_that_is_gone_is_no_crash() {
    let server = server().await;
    for (args, code) in [
        (&["issues", REPO][..], 0),
        (&["--json", "issues", REPO], 0),
        (&["completions", "bash"], 0),
        // The exit code still says that the run failed.
        (&["watch-run", "5", "--repo", REPO], 1),
    ] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut command = githarbor(&server, args);
        command.stdout(writer).stderr(Stdio::piped());
        let ended = tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap();
        let said = String::from_utf8_lossy(&ended.stderr);
        assert_eq!(ended.status.code(), Some(code), "{args:?}: {said}");
        assert!(!said.contains("panicked"), "{args:?}: {said}");
    }
}
