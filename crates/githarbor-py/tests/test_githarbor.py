from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import threading
import pytest

import githarbor_rs


class _MockHandler(BaseHTTPRequestHandler):
    def do_GET(self) -> None:
        if self.path.startswith("/repositories/acme/app/pullrequests/5/diffstat"):
            self._send_json(200, {"values": [{"new": {"path": "a.rs"}}]})
            return
        if self.path == "/repos/phil65/githarbor":
            payload = {
                "name": "githarbor",
                "full_name": "phil65/githarbor",
                "owner": {"login": "phil65"},
                "default_branch": "main",
                "stargazers_count": 123,
                "forks_count": 4,
                "open_issues_count": 2,
                "html_url": "https://github.com/phil65/githarbor",
            }
            self._send_json(200, payload)
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/issues":
            payload = [
                {"number": 1, "title": "First issue", "body": "hi", "state": "open"},
                {"number": 2, "title": "PR filtered out", "state": "open", "pull_request": {}},
            ]
            self._send_json(200, payload)
        elif self.path.startswith("/repos/phil65/githarbor/contents/README.md"):
            payload = {
                "path": "README.md",
                "sha": "deadbeef",
                "size": 5,
                "content": "aGVsbG8=",
            }
            self._send_json(200, payload)
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/commits/main/status":
            payload = {
                "sha": "deadbeef",
                "state": "success",
                "statuses": [{"context": "ci/test", "state": "success", "description": "ok"}],
            }
            self._send_json(200, payload)
        elif (
            self.path == "/repos/phil65/githarbor/pulls/5"
            and self.headers.get("Accept") == "application/vnd.github.v3.diff"
        ):
            body = b"--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new\n"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif self.path.split("?", 1)[0] == "/search/issues":
            self._send_json(
                200,
                {
                    "items": [
                        {"number": 9, "title": "Search hit issue", "body": "match", "state": "open"}
                    ]
                },
            )
        elif self.path.split("?", 1)[0] == "/search/code":
            self._send_json(
                200,
                {
                    "items": [
                        {
                            "name": "lib.rs",
                            "path": "src/lib.rs",
                            "sha": "111",
                            "html_url": "https://github.com/phil65/githarbor/blob/main/src/lib.rs",
                            "text_matches": [{"fragment": "pub fn open"}],
                        }
                    ]
                },
            )
        elif self.path == "/repos/phil65/githarbor/releases/tags/v0.2.0":
            host, port = self.server.server_address
            self._send_json(
                200,
                {
                    "id": 99,
                    "upload_url": f"http://{host}:{port}/uploads/releases/99/assets{{?name,label}}",
                    "tag_name": "v0.2.0",
                    "draft": False,
                    "prerelease": False,
                },
            )
        elif self.path.startswith("/repos/phil65/githarbor/issues/comments?sort=created"):
            self._send_json(
                200,
                [
                    {
                        "id": 1,
                        "body": "hi",
                        "user": {"login": "ann"},
                        "created_at": "2026-12-23T08:00:00Z",
                        "html_url": "https://github.com/phil65/githarbor/issues/5#issuecomment-1",
                        "issue_url": "https://api.github.com/repos/phil65/githarbor/issues/5",
                    }
                ],
            )
        elif self.path.startswith("/repos/phil65/githarbor/pulls/comments?sort=created"):
            self._send_json(200, [])
        elif self.path.startswith("/repos/phil65/githarbor/pulls?state=all&sort=updated"):
            self._send_json(
                200,
                [
                    {
                        "number": 7,
                        "title": "PR",
                        "state": "open",
                        "head": {"ref": "topic"},
                        "base": {"ref": "main"},
                        "created_at": "2026-12-23T07:00:00Z",
                        "updated_at": "2026-12-23T08:01:00Z",
                    }
                ],
            )
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/pulls/7/reviews":
            review = {"id": 2, "state": "APPROVED", "submitted_at": "2026-12-23T08:01:00Z"}
            self._send_json(200, [review])
        elif self.path == "/repos/phil65/githarbor/releases?per_page=20":
            self._send_json(
                200,
                [
                    {
                        "id": 9,
                        "tag_name": "v9",
                        "draft": False,
                        "prerelease": False,
                        "published_at": "2026-12-23T08:02:00Z",
                    }
                ],
            )
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/activity":
            self._send_json(
                200,
                [
                    {
                        "id": 3,
                        "activity_type": "force_push",
                        "ref": "refs/heads/main",
                        "before": "a1",
                        "after": "b2",
                        "timestamp": "2026-12-23T08:03:00Z",
                    }
                ],
            )
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/actions/runs":
            self._send_json(
                200,
                {
                    "workflow_runs": [
                        {
                            "id": 501,
                            "workflow_id": 10,
                            "name": "CI",
                            "status": "completed",
                            "conclusion": "failure",
                            "head_branch": "main",
                            "head_sha": "abc123",
                            "run_number": 42,
                            "created_at": "2026-12-23T08:00:00Z",
                            "updated_at": "2026-12-23T08:05:00Z",
                        }
                    ]
                },
            )
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/actions/runs/501/jobs":
            self._send_json(
                200,
                {
                    "jobs": [
                        {
                            "id": 9001,
                            "run_id": 501,
                            "name": "test",
                            "status": "completed",
                            "conclusion": "failure",
                            "runner_name": "ubuntu-latest",
                            "steps": [
                                {
                                    "name": "cargo test",
                                    "status": "completed",
                                    "conclusion": "failure",
                                    "number": 3,
                                }
                            ],
                        }
                    ]
                },
            )
        elif self.path == "/repos/phil65/githarbor/pulls/5" and (
            self.headers.get("Accept") != "application/vnd.github.v3.diff"
        ):
            self._send_json(
                200,
                {
                    "number": 5,
                    "title": "Composite PR",
                    "body": "Body",
                    "state": "open",
                    "draft": False,
                    "head": {"ref": "main", "sha": "a" * 40},
                    "base": {"ref": "main"},
                },
            )
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/pulls/5/files":
            self._send_json(
                200,
                [{"filename": "src/lib.rs", "status": "modified", "additions": 2, "deletions": 1}],
            )
        elif self.path == "/repos/phil65/githarbor/actions/jobs/9001/logs":
            body = b"test math::adds ... FAILED\nerror[E0425]: cannot find value `x`\n##[error]Process completed with exit code 1.\n"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/check-runs/9001/annotations":
            self._send_json(
                200,
                [
                    {
                        "path": ".github",
                        "start_line": 1,
                        "end_line": 1,
                        "annotation_level": "failure",
                        "title": "",
                        "message": "Process completed with exit code 1.",
                    },
                    {
                        "path": "src/lib.rs",
                        "start_line": 10,
                        "end_line": 10,
                        "annotation_level": "failure",
                        "title": "rustc",
                        "message": "cannot find value `x`",
                    },
                ],
            )
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/labels":
            self._send_json(
                200,
                [{"name": "bug", "color": "d73a4a", "description": "Broken"}],
            )
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/milestones":
            self._send_json(
                200,
                [
                    {
                        "number": 3,
                        "title": "v0.3.0",
                        "description": "CI loop",
                        "state": "open",
                        "open_issues": 2,
                        "closed_issues": 5,
                    }
                ],
            )
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/issues/1/reactions":
            self._send_json(
                200,
                [{"id": 77, "content": "+1", "user": {"login": "phil65"}}],
            )
        elif self.path == "/repos/phil65/githarbor/issues/401":
            self._send_json(401, {"message": "Bad credentials"})
        elif self.path == "/repos/phil65/githarbor/issues/429":
            self.send_response(429)
            self.send_header("Content-Type", "application/json")
            self.send_header("Retry-After", "0")
            payload = json.dumps({"message": "API rate limit exceeded"}).encode()
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
        elif self.path == "/repos/phil65/githarbor/issues/422":
            self._send_json(422, {"message": "Validation Failed"})
        elif self.path == "/user":
            self._send_json(200, {"login": "phil65"})
        elif self.path == "/users/phil65":
            self._send_json(200, {"login": "phil65", "name": "Phil", "type": "User"})
        elif self.path.split("?", 1)[0] == "/users/phil65/repos":
            self._send_json(
                200,
                [
                    {
                        "name": "githarbor",
                        "full_name": "phil65/githarbor",
                        "owner": {"login": "phil65"},
                        "default_branch": "main",
                        "html_url": "https://github.com/phil65/githarbor",
                    }
                ],
            )
        elif self.path == "/projects/org%2Fsub%2Fapp":
            assert self.headers.get("PRIVATE-TOKEN") == "glpat-py"
            self._send_json(
                200,
                {
                    "name": "app",
                    "path_with_namespace": "org/sub/app",
                    "namespace": {"full_path": "org/sub"},
                    "default_branch": "main",
                    "star_count": 7,
                    "forks_count": 1,
                    "open_issues_count": 0,
                    "web_url": "https://gitlab.com/org/sub/app",
                },
            )
        elif self.path == "/repos/forgejo/forgejo":
            assert self.headers.get("Authorization") == "token gt-py"
            self._send_json(
                200,
                {
                    "name": "forgejo",
                    "full_name": "forgejo/forgejo",
                    "owner": {"login": "forgejo"},
                    "default_branch": "forgejo",
                    "stars_count": 55,
                    "html_url": "https://codeberg.org/forgejo/forgejo",
                },
            )
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/issues/comments/500/reactions":
            self._send_json(
                200,
                [{"id": 91, "content": "eyes", "user": {"login": "phil65"}}],
            )
        elif self.path.split("?", 1)[0] == "/repos/phil65/githarbor/actions/runs/501/artifacts":
            self._send_json(
                200,
                {
                    "artifacts": [
                        {
                            "id": 777,
                            "name": "wheels-linux",
                            "size_in_bytes": 6,
                            "expired": False,
                        }
                    ]
                },
            )
        elif self.path == "/repos/phil65/githarbor/actions/artifacts/777/zip":
            body = b"zipbin"
            self.send_response(200)
            self.send_header("Content-Type", "application/zip")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            self._send_json(404, {"message": "Not Found"})

    def do_POST(self) -> None:
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        if self.path.split("?", 1)[0] == "/uploads/releases/99/assets":
            self._send_json(
                201,
                {
                    "name": "pkg.bin",
                    "browser_download_url": "https://github.com/phil65/githarbor/releases/download/v0.2.0/pkg.bin",
                    "size": len(body),
                    "download_count": 0,
                    "content_type": self.headers.get("Content-Type"),
                },
            )
        elif self.path == "/repos/phil65/githarbor/actions/workflows/ci.yml/dispatches":
            self._send_json(
                200,
                {
                    "workflow_run_id": 502,
                    "html_url": "https://github.com/phil65/githarbor/actions/runs/502",
                },
            )
        elif self.path in (
            "/repos/phil65/githarbor/actions/runs/501/rerun-failed-jobs",
            "/repos/phil65/githarbor/actions/runs/501/cancel",
        ):
            self.send_response(204)
            self.send_header("Content-Length", "0")
            self.end_headers()
        elif self.path == "/repos/phil65/githarbor/labels":
            data = json.loads(body)
            self._send_json(
                201,
                {
                    "name": data["name"],
                    "color": data["color"],
                    "description": data.get("description", ""),
                },
            )
        elif self.path == "/repos/phil65/githarbor/milestones":
            data = json.loads(body)
            self._send_json(
                201,
                {
                    "number": 4,
                    "title": data["title"],
                    "description": data.get("description", ""),
                    "state": "open",
                    "open_issues": 0,
                    "closed_issues": 0,
                    "due_on": data.get("due_on"),
                },
            )
        elif self.path == "/repos/phil65/githarbor/issues/1/reactions":
            data = json.loads(body)
            self._send_json(
                201,
                {"id": 88, "content": data["content"], "user": {"login": "phil65"}},
            )
        elif self.path == "/repos/phil65/githarbor/issues":
            data = json.loads(body)
            self._send_json(
                201,
                {"number": 42, "title": data["title"], "body": data.get("body", ""), "state": "open"},
            )
        elif self.path == "/repositories/acme/app/pullrequests/5/comments":
            if json.loads(body)["inline"]["to"] == 2:
                self._send_json(403, {"error": {"message": "no"}})
            else:
                created = "2026-01-03T00:00:00+00:00"
                self._send_json(201, {"id": 101, "created_on": created})
        elif self.path == "/repos/phil65/githarbor/pulls/5/reviews":
            data = json.loads(body)
            self._send_json(
                200,
                {
                    "id": 77,
                    "body": json.dumps(data["comments"])
                    if data.get("body") == "ECHO"
                    else data.get("body", ""),
                    "user": {"login": "reviewer"},
                    "submitted_at": "2026-12-06T12:00:00Z",
                },
            )
        elif self.path == "/user/repos":
            data = json.loads(body)
            self._send_json(
                201,
                {
                    "name": data["name"],
                    "full_name": f"phil65/{data['name']}",
                    "owner": {"login": "phil65"},
                    "default_branch": "main",
                    "private": data.get("private", False),
                    "html_url": f"https://github.com/phil65/{data['name']}",
                },
            )
        elif self.path == "/repos/phil65/githarbor/issues/comments/500/reactions":
            data = json.loads(body)
            self._send_json(
                201,
                {"id": 92, "content": data["content"], "user": {"login": "phil65"}},
            )
        elif self.path == "/graphql":
            text = body.decode()
            if "addPullRequestReviewThreadReply" in text:
                self._send_json(
                    200,
                    {
                        "data": {
                            "addPullRequestReviewThreadReply": {
                                "comment": {
                                    "databaseId": 701,
                                    "id": "PRRC_701",
                                    "body": "Fixed!",
                                    "createdAt": "2026-01-02T00:00:00Z",
                                    "author": {"login": "phil65"},
                                }
                            }
                        }
                    },
                )
            elif "resolveReviewThread" in text:
                self._send_json(
                    200,
                    {"data": {"resolveReviewThread": {"thread": {"isResolved": True}}}},
                )
            else:
                self._send_json(
                    200,
                    {
                        "data": {
                            "repository": {
                                "pullRequest": {
                                    "reviewThreads": {
                                        "nodes": [
                                            {
                                                "id": "PRRT_1",
                                                "isResolved": False,
                                                "isOutdated": False,
                                                "path": "src/lib.rs",
                                                "line": 10,
                                                "comments": {
                                                    "nodes": [
                                                        {
                                                            "databaseId": 700,
                                                            "id": "PRRC_700",
                                                            "body": "nit",
                                                            "createdAt": "2026-01-01T00:00:00Z",
                                                            "author": {"login": "reviewer"},
                                                        }
                                                    ]
                                                },
                                            }
                                        ]
                                    }
                                }
                            }
                        }
                    },
                )
        else:
            self._send_json(404, {"message": "Not Found"})

    def do_PATCH(self) -> None:
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        if self.path == "/repos/phil65/githarbor/issues/42":
            data = json.loads(body)
            self._send_json(
                200,
                {
                    "number": 42,
                    "title": data.get("title", "Updated"),
                    "body": "",
                    "state": data.get("state", "closed"),
                },
            )
        elif self.path == "/repos/phil65/githarbor/issues/comments/500":
            data = json.loads(body)
            self._send_json(
                200,
                {
                    "id": 500,
                    "body": data["body"],
                    "user": {"login": "phil65"},
                    "created_at": "2026-01-01T00:00:00Z",
                },
            )
        else:
            self._send_json(404, {"message": "Not Found"})

    def do_PUT(self) -> None:
        length = int(self.headers.get("Content-Length", "0"))
        data = json.loads(self.rfile.read(length) or b"{}")
        moved = data.get("sha", "a" * 40) != "a" * 40
        if self.path == "/repos/phil65/githarbor/pulls/5/merge" and moved:
            self._send_json(409, {"message": "Head branch was modified. Review and try again."})
        elif self.path == "/repos/phil65/githarbor/pulls/5/merge":
            self._send_json(200, {"merged": True})
        else:
            self._send_json(404, {"message": "Not Found"})

    def do_DELETE(self) -> None:
        if self.path in (
            "/repos/phil65/githarbor/labels/triage",
            "/repos/phil65/githarbor/issues/1/reactions/77",
            "/repos/phil65/githarbor/issues/1/reactions/88",
            "/repos/phil65/newpkg",
            "/repos/phil65/githarbor/issues/comments/500",
            "/repos/phil65/githarbor/issues/comments/500/reactions/91",
        ):
            self.send_response(204)
            self.send_header("Content-Length", "0")
            self.end_headers()
        else:
            self._send_json(404, {"message": "Not Found"})

    def _send_json(self, code: int, data: object) -> None:
        body = json.dumps(data).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, format: str, *args: object) -> None:
        return


@pytest.fixture
def mock_server() -> str:
    server = HTTPServer(("127.0.0.1", 0), _MockHandler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    yield f"http://127.0.0.1:{port}"
    server.shutdown()


async def test_github_info_issues_and_file(mock_server: str) -> None:
    repo = githarbor_rs.open(
        "https://github.com/phil65/githarbor",
        base_url=mock_server,
        token="test-tok",
    )
    assert repo.forge == "github"
    assert repo.owner == "phil65"
    assert repo.name == "githarbor"
    assert repo.capabilities.workflows is True

    info = await repo.get_info()
    assert info.stars == 123
    assert info.default_branch == "main"
    assert info.to_dict()["stars"] == 123

    issues = await repo.list_issues()
    assert len(issues) == 1
    assert issues[0].title == "First issue"

    file = await repo.get_file("README.md")
    assert file.text() == "hello"
    assert file.content == b"hello"

    status = await repo.get_commit_status("main")
    assert status.state == "success"
    assert status.checks[0].context == "ci/test"

    diff = await repo.get_pr_diff(5)
    assert "+new" in diff

    raw = await repo.request_json("GET", "/repos/phil65/githarbor")
    assert raw["stargazers_count"] == 123

    assert repo.capabilities.code_search is True
    found_issues = await repo.search_issues("hit", state="open")
    assert len(found_issues) == 1
    assert found_issues[0].number == 9

    code_hits = await repo.search_code("open", extension="rs")
    assert len(code_hits) == 1
    assert code_hits[0].path == "src/lib.rs"
    assert code_hits[0].snippet == "pub fn open"

    asset = await repo.upload_release_asset(
        "v0.2.0", "pkg.bin", b"hello-bin", label="Binary", content_type="application/octet-stream"
    )
    assert asset.name == "pkg.bin"
    assert asset.size == 9

    runs = await repo.list_workflow_runs(branch="main", status="completed", limit=5)
    assert len(runs) == 1
    assert runs[0].id == "501"
    assert runs[0].conclusion == "failure"

    assert "workflow_run.completed" in repo.event_kinds
    start = await repo.poll_events(["workflow_run.completed"])
    assert (start.events, start.has_more, start.next_poll_secs) == ([], False, 60)
    page = await repo.poll_events(["workflow_run.completed"], cursor=start.cursor)
    assert page.events == []
    # A cursor from when the repository had no runs yet.
    empty = json.dumps(json.loads(start.cursor) | {"runs": {}})
    page = await repo.poll_events(["workflow_run.completed"], cursor=empty)
    assert [e.kind for e in page.events] == ["workflow_run.completed"]
    assert page.events[0].workflow_run is not None
    assert page.events[0].workflow_run.conclusion == "failure"
    assert page.events[0].pull_request is None
    # Comments, a review and a push, all new to a cursor of an empty repository.
    kinds: list[githarbor_rs.EventKind] = []
    kinds = ["issue.commented", "pull_request.reviewed", "release.published", "branch.pushed"]
    assert set(kinds) <= set(repo.event_kinds)
    lists = {name: {} for name in ("comments", "reviews", "releases", "pushes")}
    empty = json.dumps(json.loads(start.cursor) | lists)
    page = await repo.poll_events(kinds, cursor=empty)
    commented, reviewed, released, pushed = page.events
    assert commented.comment is not None
    assert (commented.number, commented.comment.author.username) == (5, "ann")
    assert reviewed.review is not None
    assert (reviewed.number, reviewed.review.state) == (7, "approved")
    assert released.release is not None
    assert released.release.tag_name == "v9"
    assert pushed.push is not None
    assert (pushed.push.branch, pushed.push.before, pushed.push.forced) == ("main", "a1", True)
    with pytest.raises(githarbor_rs.ValidationError):
        await repo.poll_events(["nope"])  # type: ignore[list-item]

    jobs = await repo.list_workflow_jobs("501")
    assert len(jobs) == 1
    assert jobs[0].id == "9001"
    assert jobs[0].steps[0].name == "cargo test"
    assert jobs[0].to_dict()["runner_name"] == "ubuntu-latest"

    logs = await repo.get_job_logs("9001")
    assert "E0425" in logs

    anns = await repo.list_job_annotations("9001")
    assert len(anns) == 2
    assert anns[1].path == "src/lib.rs"

    dispatched = await repo.dispatch_workflow("ci.yml", "main", inputs={"env": "staging"})
    assert dispatched.run_id == "502"
    assert dispatched.url == "https://github.com/phil65/githarbor/actions/runs/502"
    await repo.rerun_workflow_run("501", failed_only=True)
    await repo.cancel_workflow_run("501")

    labels = await repo.list_labels()
    assert len(labels) == 1
    assert labels[0].name == "bug"

    created_label = await repo.create_label("triage", "ededed", description="Needs review")
    assert created_label.name == "triage"
    assert created_label.color == "ededed"
    await repo.delete_label("triage")

    milestones = await repo.list_milestones(state="open")
    assert len(milestones) == 1
    assert milestones[0].title == "v0.3.0"

    created_ms = await repo.create_milestone(
        "v0.4.0", description="Next", due_on="2026-12-31T00:00:00Z"
    )
    assert created_ms.number == 4
    assert created_ms.title == "v0.4.0"
    assert created_ms.to_dict()["state"] == "open"

    reactions = await repo.list_issue_reactions(1)
    assert len(reactions) == 1
    assert reactions[0].content == "+1"
    assert reactions[0].to_dict()["id"] == "77"

    added_rx = await repo.add_pr_reaction(1, "rocket")
    assert added_rx.id == "88"
    assert added_rx.content == "rocket"
    await repo.remove_issue_reaction(1, "+1")
    await repo.remove_pr_reaction(1, "88")

    edited = await repo.update_issue_comment(1, "500", "updated body")
    assert edited.body == "updated body"
    await repo.delete_issue_comment(1, "500")

    crx = await repo.list_comment_reactions(1, "500")
    assert crx[0].content == "eyes"
    added_crx = await repo.add_comment_reaction(1, "500", "+1")
    assert added_crx.id == "92"
    await repo.remove_comment_reaction(1, "500", "eyes")

    threads = await repo.list_pr_review_threads(5)
    assert len(threads) == 1
    assert threads[0].id == "PRRT_1"
    assert threads[0].is_resolved is False
    assert threads[0].to_dict()["path"] == "src/lib.rs"
    reply = await repo.reply_pr_review_thread(5, "PRRT_1", "Fixed!")
    assert reply.id == "701"
    await repo.resolve_pr_review_thread(5, "PRRT_1", resolved=True)

    artifacts = await repo.list_workflow_artifacts("501")
    assert len(artifacts) == 1
    assert artifacts[0].id == "777"
    assert artifacts[0].name == "wheels-linux"
    assert await repo.download_workflow_artifact("777") == b"zipbin"

    triage = await repo.ci_triage(branch="main", log_mode="error")
    assert triage.total_jobs == 1
    assert triage.failed_job_count == 1
    assert triage.failed_jobs[0].failed_steps == ["cargo test"]
    assert triage.failed_jobs[0].runner_failed is False
    assert triage.failed_jobs[0].failed_tests == ["math::adds"]
    assert len(triage.failed_jobs[0].annotations) == 1
    assert triage.failed_jobs[0].annotations[0].message == "cannot find value `x`"
    assert "E0425" in (triage.failed_jobs[0].log_excerpt or "")

    pr_ctx = await repo.pr_context(5, max_diff_bytes=4096)
    assert pr_ctx.pr.number == 5
    assert len(pr_ctx.files) == 1
    assert len(pr_ctx.review_threads) == 1
    assert pr_ctx.review_threads[0].id == "PRRT_1"
    assert pr_ctx.diff is not None


async def test_not_found_raises_typed_error(mock_server: str) -> None:
    repo = githarbor_rs.open("https://github.com/phil65/githarbor", base_url=mock_server)
    with pytest.raises(githarbor_rs.NotFoundError):
        await repo.get_issue(999)
    with pytest.raises(githarbor_rs.AuthError):
        await repo.get_issue(401)
    with pytest.raises(githarbor_rs.RateLimitError):
        await repo.get_issue(429)
    with pytest.raises(githarbor_rs.ValidationError):
        await repo.get_issue(422)


async def test_multi_forge_owner_and_write_mutations(mock_server: str) -> None:
    gh = githarbor_rs.open(
        "https://github.com/phil65/githarbor", base_url=mock_server, token="test-tok"
    )
    created = await gh.create_issue("Py bug", "Body")
    assert created.number == 42
    updated = await gh.update_issue(42, state="closed")
    assert updated.state == "closed"
    review = await gh.submit_pr_review(5, "approve", "Ship it")
    assert review.body == "Ship it"
    await gh.merge_pull_request(5, method="squash")
    await gh.merge_pull_request(5, expected_head_sha="a" * 12)
    with pytest.raises(githarbor_rs.HeadMovedError, match="Read the pull request") as moved:
        await gh.merge_pull_request(5, expected_head_sha="b" * 40)
    assert moved.value.expected == "b" * 40
    assert moved.value.actual == "a" * 40
    with pytest.raises(githarbor_rs.ValidationError):
        await gh.submit_pr_review(5, "approve", expected_head_sha="main")

    comments = [
        githarbor_rs.ReviewLineComment("src/lib.rs", 3, "range", start_line=1),
        githarbor_rs.ReviewLineComment("src/lib.rs", 2, "gone", side="old"),
    ]
    review = await gh.submit_pr_review(5, "comment", "ECHO", comments=comments)
    assert json.loads(review.body) == [
        {
            "path": "src/lib.rs", "line": 3, "side": "RIGHT", "body": "range",
            "start_line": 1, "start_side": "RIGHT",
        },
        {"path": "src/lib.rs", "line": 2, "side": "LEFT", "body": "gone"},
    ]
    with pytest.raises(githarbor_rs.ValidationError, match="diff side"):
        githarbor_rs.ReviewLineComment("a", 1, "x", side="left")  # type: ignore[arg-type]
    with pytest.raises(githarbor_rs.ValidationError, match="line comment 1"):
        bad = githarbor_rs.ReviewLineComment("a", 1, "x", start_line=2)
        await gh.submit_pr_review(5, "comment", comments=[bad])

    bb = githarbor_rs.open(
        "https://bitbucket.org/acme/app", base_url=mock_server, token="test-tok"
    )
    comments = [githarbor_rs.ReviewLineComment("a.rs", n, f"line {n}") for n in (1, 2)]
    with pytest.raises(githarbor_rs.PartialReviewError, match="1 of 2") as partial:
        await bb.submit_pr_review(5, "approve", comments=comments)
    assert partial.value.posted == ["101"]
    assert (partial.value.total, partial.value.verdict) == (2, False)
    assert (partial.value.summary, partial.value.draft_review) == (False, None)
    assert (partial.value.drafts, partial.value.unknown) == ([], 0)
    assert isinstance(partial.value.__cause__, githarbor_rs.AuthError)

    owner = githarbor_rs.open_owner(
        "https://github.com/phil65", base_url=mock_server, token="test-tok"
    )
    assert (await owner.get_user()).username == "phil65"
    assert len(await owner.list_repositories()) == 1
    new_repo = await owner.create_repository("newpkg", description="desc", private=True)
    assert new_repo.private is True
    await owner.delete_repository("newpkg")

    gl = githarbor_rs.open(
        "https://gitlab.com/org/sub/app", base_url=mock_server, token="glpat-py"
    )
    assert gl.forge == "gitlab"
    assert (await gl.get_info()).owner == "org/sub"

    gt = githarbor_rs.open(
        "https://codeberg.org/forgejo/forgejo", base_url=mock_server, token="gt-py"
    )
    assert gt.forge == "gitea"
    assert gt.capabilities.code_search is False
    assert (await gt.get_info()).stars == 55
    with pytest.raises(githarbor_rs.NotSupportedError):
        await gt.search_code("main")

    cafe = githarbor_rs.open(
        "https://git.cafe/alice/demo/pull/3", base_url=mock_server, token="cafe-py"
    )
    assert cafe.forge == "gitcafe"
    assert (cafe.owner, cafe.name) == ("alice", "demo")
    assert cafe.capabilities.languages is False
    with pytest.raises(githarbor_rs.NotSupportedError):
        await cafe.get_languages()

    azure = githarbor_rs.open(
        "https://dev.azure.com/contoso/My%20Project/_git/web%20app/pullrequest/3",
        base_url=mock_server,
        token="azure-py",
    )
    assert azure.forge == "azure-devops"
    assert (azure.owner, azure.name) == ("contoso/My Project", "web app")
    assert azure.capabilities.releases is False
    with pytest.raises(githarbor_rs.NotSupportedError):
        await azure.list_releases()

    origin = githarbor_rs.open(
        "https://cursor.com/codebase/alice/demo/pull/3", base_url=mock_server, token="origin-py"
    )
    assert origin.forge == "cursor-origin"
    assert (origin.owner, origin.name) == ("alice", "demo")
    assert origin.capabilities.releases is False
    with pytest.raises(githarbor_rs.NotSupportedError):
        await origin.list_issues()

    source = githarbor_rs.open(
        "https://source.tanstack.com/@alice/demo/pull/3", base_url=mock_server, token="src-py"
    )
    assert source.forge == "tanstack-source"
    assert (source.owner, source.name) == ("alice", "demo")
    assert source.capabilities.languages is False
    with pytest.raises(githarbor_rs.NotSupportedError):
        await source.get_languages()

    bitbucket = githarbor_rs.open(
        "https://bitbucket.org/alice/demo/pull-requests/3",
        base_url=mock_server,
        token="me@example.com:bb-py",
    )
    assert bitbucket.forge == "bitbucket"
    assert (bitbucket.owner, bitbucket.name) == ("alice", "demo")
    assert bitbucket.capabilities.releases is False
    with pytest.raises(githarbor_rs.NotSupportedError):
        await bitbucket.list_issues()


def test_resolve_local_remote(tmp_path: Path) -> None:
    git_dir = tmp_path / ".git"
    git_dir.mkdir()
    (git_dir / "config").write_text(
        '[remote "origin"]\n\turl = git@github.com:phil65/githarbor-rs.git\n'
    )
    assert githarbor_rs.resolve_local_remote(str(tmp_path)) == "git@github.com:phil65/githarbor-rs.git"


def test_open_workspace_on_current_repo() -> None:
    repo_root = Path(__file__).resolve().parents[3]
    ws = githarbor_rs.open_workspace(str(repo_root))
    assert ws.remote.forge == "github"
    assert ws.remote.name == "githarbor-rs"
    st = ws.status()
    assert st.head_sha is not None
    assert isinstance(ws.local_branches(), list)


class _CommitHandler(BaseHTTPRequestHandler):
    """A GitHub repository whose branch `main` is at `head`."""

    head = "a" * 40
    writes: dict[str, dict]

    def _answer(self) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(length)) if length else None
        route = self.path.removeprefix("/repos/phil65/notes")
        if body is not None:
            type(self).writes[route] = body
        answers = {
            "/branches/main": {
                "name": "main",
                "commit": {"sha": self.head, "commit": {"message": "Start"}},
            },
            f"/git/commits/{self.head}": {
                "sha": self.head,
                "message": "Start",
                "tree": {"sha": "root"},
            },
            "/git/trees/root": {
                "tree": [{"path": "old.md", "mode": "100644", "type": "blob", "sha": "b1"}]
            },
            "/git/blobs": {"sha": "blob"},
            "/git/trees": {"sha": "tree"},
            "/git/commits": {
                "sha": "c" * 40,
                "message": "Sync",
                "tree": {"sha": "tree"},
                "parents": [{"sha": self.head}],
            },
            "/git/refs/heads/main": {"ref": "refs/heads/main", "object": {"sha": "c" * 40}},
        }
        data = json.dumps(answers.get(route, {"message": "Not Found"})).encode()
        self.send_response(200 if route in answers else 404)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = do_PATCH = _answer

    def log_message(self, format: str, *args: object) -> None:
        return


async def test_commit_files() -> None:
    _CommitHandler.writes = {}
    server = HTTPServer(("127.0.0.1", 0), _CommitHandler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_address[1]}"
    repo = githarbor_rs.open("https://github.com/phil65/notes", base_url=url, token="test-tok")
    try:
        commit = await repo.commit_files(
            "main",
            "a" * 40,
            "Sync",
            write={"b.bin": b"\xff", "a.md": "# Ä\n"},
            delete=["old.md"],
        )
        assert commit.sha == "c" * 40
        assert commit.parents == ["a" * 40]
        files = {file["path"]: file for file in _CommitHandler.writes["/git/trees"]["tree"]}
        assert files["a.md"]["content"] == "# Ä\n"
        assert files["b.bin"]["sha"] == "blob"
        assert files["old.md"]["sha"] is None
        assert _CommitHandler.writes["/git/blobs"]["content"] == "/w=="

        _CommitHandler.writes = {}
        with pytest.raises(githarbor_rs.HeadMovedError, match="the branch") as moved:
            await repo.commit_files("main", "b" * 40, "Sync", write={"a.md": ""})
        assert moved.value.actual == "a" * 40
        with pytest.raises(githarbor_rs.ValidationError):
            await repo.commit_files("main", "a" * 40, "Sync")
        with pytest.raises(TypeError):
            await repo.commit_files("main", "a" * 40, "Sync", write={"a.md": 1})
        assert _CommitHandler.writes == {}
    finally:
        server.shutdown()


async def test_paths_and_names_stay_in_the_repository() -> None:
    # Nobody listens there: a request would be another error.
    for host in ("github", "gitlab"):
        repo = githarbor_rs.open(f"https://{host}.com/o/r", base_url="http://127.0.0.1:1", token="t")
        diff = "--- /dev/null\n+++ b/../pulls/17/merge\n@@ -0,0 +1 @@\n+x\n"
        with pytest.raises(githarbor_rs.ValidationError, match="pulls/17/merge"):
            await repo.create_pull_request_from_diff(title="t", body="", base_branch="main", diff=diff)
        with pytest.raises(githarbor_rs.ValidationError, match="another endpoint"):
            await repo.delete_label("..")
        with pytest.raises(githarbor_rs.ValidationError, match="out of the repository"):
            await repo.get_file("../../x")
        with pytest.raises(githarbor_rs.ValidationError, match="another endpoint"):
            await repo.request_json("DELETE", "/projects/1/labels/%2e%2E")
