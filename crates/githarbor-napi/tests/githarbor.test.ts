import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { open, openOwner, openWorkspace, resolveLocalRemote, version } from "../index.js";
import pkg from "../package.json" with { type: "json" };

let server: ReturnType<typeof Bun.serve>;
let baseUrl: string;

beforeAll(() => {
  server = Bun.serve({
    port: 0,
    fetch(req) {
      const url = new URL(req.url);
      if (url.pathname === "/repos/phil65/githarbor") {
        return Response.json({
          name: "githarbor",
          full_name: "phil65/githarbor",
          owner: { login: "phil65" },
          default_branch: "main",
          stargazers_count: 77,
          forks_count: 3,
          open_issues_count: 1,
          html_url: "https://github.com/phil65/githarbor",
        });
      }
      if (req.method === "GET" && url.pathname === "/repos/phil65/githarbor/issues") {
        return Response.json([
          { number: 1, title: "Bun test issue", body: "works!", state: "open" },
          { number: 2, title: "Filtered PR", state: "open", pull_request: {} },
        ]);
      }
      if (url.pathname === "/repos/phil65/githarbor/contents/README.md") {
        return Response.json({
          path: "README.md",
          sha: "abc",
          size: 5,
          content: "aGVsbG8=",
        });
      }
      if (url.pathname === "/repos/phil65/githarbor/commits/main/status") {
        return Response.json({
          sha: "abc123",
          state: "success",
          statuses: [{ context: "ci/bun", state: "success", description: "green" }],
        });
      }
      if (
        req.method === "GET" &&
        url.pathname === "/repos/phil65/githarbor/pulls/7" &&
        req.headers.get("accept") === "application/vnd.github.v3.diff"
      ) {
        return new Response("--- a/x.ts\n+++ b/x.ts\n@@ -1 +1 @@\n-a\n+b\n");
      }
      if (url.pathname === "/search/issues") {
        return Response.json({
          items: [{ number: 11, title: "Bun search hit", body: "found", state: "open" }],
        });
      }
      if (url.pathname === "/search/code") {
        return Response.json({
          items: [
            {
              name: "index.ts",
              path: "src/index.ts",
              sha: "xyz",
              text_matches: [{ fragment: "export function open" }],
            },
          ],
        });
      }
      if (url.pathname === "/repos/phil65/githarbor/releases/tags/v0.2.0") {
        return Response.json({
          id: 55,
          upload_url: `${baseUrl}/uploads/releases/55/assets{?name,label}`,
          tag_name: "v0.2.0",
          draft: false,
          prerelease: false,
        });
      }
      if (req.method === "POST" && url.pathname === "/uploads/releases/55/assets") {
        return req.arrayBuffer().then((buf) =>
          Response.json(
            {
              name: "bun.bin",
              browser_download_url:
                "https://github.com/phil65/githarbor/releases/download/v0.2.0/bun.bin",
              size: buf.byteLength,
              download_count: 0,
            },
            { status: 201 },
          ),
        );
      }
      if (
        req.method === "GET" &&
        url.pathname === "/repos/phil65/githarbor/pulls/7" &&
        req.headers.get("accept") !== "application/vnd.github.v3.diff"
      ) {
        return Response.json({
          number: 7,
          title: "Composite PR",
          body: "Details",
          state: "open",
          draft: false,
          head: { ref: "main", sha: "a".repeat(40) },
          base: { ref: "main" },
        });
      }
      if (req.method === "GET" && url.pathname === "/repos/phil65/githarbor/pulls/7/files") {
        return Response.json([
          { filename: "src/index.ts", status: "modified", additions: 4, deletions: 1 },
        ]);
      }
      const listed: Record<string, object> = {
        "/issues/comments": {
          id: 1,
          body: "hi",
          user: { login: "ann" },
          created_at: "2026-12-23T08:00:00Z",
          html_url: "https://github.com/phil65/githarbor/issues/5#issuecomment-1",
          issue_url: "https://api.github.com/repos/phil65/githarbor/issues/5",
        },
        "/pulls": {
          number: 7,
          title: "PR",
          state: "open",
          head: { ref: "topic" },
          base: { ref: "main" },
          created_at: "2026-12-23T07:00:00Z",
          updated_at: "2026-12-23T08:01:00Z",
        },
        "/pulls/7/reviews": {
          id: 2,
          state: "APPROVED",
          submitted_at: "2026-12-23T08:01:00Z",
        },
        "/releases": {
          id: 9,
          tag_name: "v9",
          draft: false,
          prerelease: false,
          published_at: "2026-12-23T08:02:00Z",
        },
        "/activity": {
          id: 3,
          activity_type: "force_push",
          ref: "refs/heads/main",
          before: "a1",
          after: "b2",
          timestamp: "2026-12-23T08:03:00Z",
        },
      };
      const item = listed[url.pathname.replace("/repos/phil65/githarbor", "")];
      if (req.method === "GET" && item) {
        return Response.json([item]);
      }
      if (url.pathname === "/repos/phil65/githarbor/pulls/comments" && req.method === "GET") {
        return Response.json([]);
      }
      if (req.method === "GET" && url.pathname === "/repos/phil65/githarbor/actions/runs") {
        return Response.json({
          workflow_runs: [
            {
              id: 501,
              workflow_id: 10,
              name: "CI",
              status: "completed",
              conclusion: "failure",
              head_branch: "main",
              head_sha: "abc123",
              run_number: 42,
              created_at: "2026-12-23T08:00:00Z",
              updated_at: "2026-12-23T08:05:00Z",
            },
          ],
        });
      }
      if (
        req.method === "GET" &&
        url.pathname === "/repos/phil65/githarbor/actions/runs/501/jobs"
      ) {
        return Response.json({
          jobs: [
            {
              id: 9001,
              run_id: 501,
              name: "test",
              status: "completed",
              conclusion: "failure",
              runner_name: "ubuntu-latest",
              steps: [
                { name: "bun test", status: "completed", conclusion: "failure", number: 2 },
              ],
            },
          ],
        });
      }
      if (
        req.method === "GET" &&
        url.pathname === "/repos/phil65/githarbor/actions/jobs/9001/logs"
      ) {
        return new Response("(fail) suite > adds numbers [1.2ms]\n##[error]Process completed with exit code 1.\n");
      }
      if (
        req.method === "GET" &&
        url.pathname === "/repos/phil65/githarbor/check-runs/9001/annotations"
      ) {
        return Response.json([
          {
            path: ".github",
            start_line: 1,
            end_line: 1,
            annotation_level: "failure",
            title: "",
            message: "Process completed with exit code 1.",
          },
          {
            path: "src/lib.rs",
            start_line: 10,
            end_line: 10,
            annotation_level: "failure",
            title: "clippy",
            message: "unused variable",
          },
        ]);
      }
      if (
        req.method === "GET" &&
        url.pathname === "/repos/phil65/githarbor/actions/runs/501/artifacts"
      ) {
        return Response.json({
          artifacts: [{ id: 777, name: "napi-linux", size_in_bytes: 6, expired: false }],
        });
      }
      if (
        req.method === "GET" &&
        url.pathname === "/repos/phil65/githarbor/actions/artifacts/777/zip"
      ) {
        return new Response(new Uint8Array([122, 105, 112, 98, 105, 110]));
      }
      if (
        req.method === "POST" &&
        url.pathname === "/repos/phil65/githarbor/actions/workflows/ci.yml/dispatches"
      ) {
        return Response.json({
          workflow_run_id: 502,
          html_url: "https://github.com/phil65/githarbor/actions/runs/502",
        });
      }
      if (
        req.method === "POST" &&
        (url.pathname === "/repos/phil65/githarbor/actions/runs/501/rerun-failed-jobs" ||
          url.pathname === "/repos/phil65/githarbor/actions/runs/501/cancel")
      ) {
        return new Response(null, { status: 204 });
      }
      if (req.method === "GET" && url.pathname === "/repos/phil65/githarbor/labels") {
        return Response.json([{ name: "bug", color: "d73a4a", description: "Broken" }]);
      }
      if (req.method === "POST" && url.pathname === "/repos/phil65/githarbor/labels") {
        return req.json().then((body) =>
          Response.json(
            {
              name: body.name,
              color: body.color,
              description: body.description ?? "",
            },
            { status: 201 },
          ),
        );
      }
      if (req.method === "DELETE" && url.pathname === "/repos/phil65/githarbor/labels/triage") {
        return new Response(null, { status: 204 });
      }
      if (req.method === "GET" && url.pathname === "/repos/phil65/githarbor/milestones") {
        return Response.json([
          {
            number: 3,
            title: "v0.3.0",
            description: "CI loop",
            state: "open",
            open_issues: 2,
            closed_issues: 5,
          },
        ]);
      }
      if (req.method === "POST" && url.pathname === "/repos/phil65/githarbor/milestones") {
        return req.json().then((body) =>
          Response.json(
            {
              number: 4,
              title: body.title,
              description: body.description ?? "",
              state: "open",
              open_issues: 0,
              closed_issues: 0,
              due_on: body.due_on ?? null,
            },
            { status: 201 },
          ),
        );
      }
      if (req.method === "GET" && url.pathname === "/repos/phil65/githarbor/issues/1/reactions") {
        return Response.json([{ id: 77, content: "+1", user: { login: "phil65" } }]);
      }
      if (req.method === "POST" && url.pathname === "/repos/phil65/githarbor/issues/1/reactions") {
        return req.json().then((body) =>
          Response.json(
            { id: 88, content: body.content, user: { login: "phil65" } },
            { status: 201 },
          ),
        );
      }
      if (
        req.method === "DELETE" &&
        (url.pathname === "/repos/phil65/githarbor/issues/1/reactions/77" ||
          url.pathname === "/repos/phil65/githarbor/issues/1/reactions/88" ||
          url.pathname === "/repos/phil65/githarbor/issues/comments/500" ||
          url.pathname === "/repos/phil65/githarbor/issues/comments/500/reactions/91")
      ) {
        return new Response(null, { status: 204 });
      }
      if (req.method === "POST" && url.pathname === "/repos/phil65/githarbor/issues") {
        return req.json().then((body) =>
          Response.json(
            {
              number: 42,
              title: body.title,
              body: body.body ?? "",
              state: "open",
              user: { login: "phil65" },
              labels: (body.labels ?? []).map((name: string) => ({ name })),
              assignees: [],
              created_at: "2026-01-01T00:00:00Z",
              updated_at: "2026-01-01T00:00:00Z",
              closed_at: null,
              html_url: "https://github.com/phil65/githarbor/issues/42",
            },
            { status: 201 },
          ),
        );
      }
      if (req.method === "PATCH" && url.pathname === "/repos/phil65/githarbor/issues/42") {
        return req.json().then((body) =>
          Response.json({
            number: 42,
            title: body.title ?? "Updated",
            body: body.body ?? "",
            state: body.state ?? "closed",
            user: { login: "phil65" },
            labels: [],
            assignees: [],
            created_at: "2026-01-01T00:00:00Z",
            updated_at: "2026-01-02T00:00:00Z",
            closed_at: "2026-01-02T00:00:00Z",
            html_url: "https://github.com/phil65/githarbor/issues/42",
          }),
        );
      }
      if (req.method === "POST" && url.pathname === "/repos/phil65/githarbor/pulls/7/reviews") {
        return req.json().then((body) =>
          Response.json(
            {
              id: 303,
              body: body.body === "ECHO" ? JSON.stringify(body.comments) : (body.body ?? ""),
              user: { login: "phil65" },
              submitted_at: "2026-01-02T00:00:00Z",
              html_url: "https://github.com/phil65/githarbor/pull/7#pullrequestreview-303",
            },
            { status: 200 },
          ),
        );
      }
      if (req.method === "PUT" && url.pathname === "/repos/phil65/githarbor/pulls/7/merge") {
        return req.json().then((body) =>
          body.sha !== undefined && body.sha !== "a".repeat(40)
            ? Response.json({ message: "Head branch was modified." }, { status: 409 })
            : Response.json({ merged: true, sha: "deadbeef" }),
        );
      }
      if (req.method === "GET" && url.pathname === "/repos/phil65/githarbor/issues/401") {
        return Response.json({ message: "Bad credentials" }, { status: 401 });
      }
      if (req.method === "GET" && url.pathname === "/repos/phil65/githarbor/issues/429") {
        return Response.json({ message: "API rate limit exceeded" }, { status: 429 });
      }
      if (req.method === "GET" && url.pathname === "/user") {
        return Response.json({ login: "phil65" });
      }
      if (req.method === "GET" && url.pathname === "/users/phil65") {
        return Response.json({
          login: "phil65",
          name: "Phil",
          email: "phil@example.com",
          avatar_url: "https://avatars/phil65",
          html_url: "https://github.com/phil65",
        });
      }
      if (req.method === "GET" && url.pathname === "/users/phil65/repos") {
        return Response.json([
          {
            owner: { login: "phil65" },
            name: "githarbor",
            full_name: "phil65/githarbor",
            description: "Harbor",
            default_branch: "main",
            private: false,
            fork: false,
            archived: false,
            stargazers_count: 77,
            forks_count: 3,
            open_issues_count: 1,
            language: "Rust",
            html_url: "https://github.com/phil65/githarbor",
          },
        ]);
      }
      if (req.method === "POST" && url.pathname === "/user/repos") {
        return req.json().then((body) =>
          Response.json(
            {
              owner: { login: "phil65" },
              name: body.name,
              full_name: `phil65/${body.name}`,
              description: body.description ?? "",
              default_branch: "main",
              private: Boolean(body.private),
              fork: false,
              archived: false,
              stargazers_count: 0,
              forks_count: 0,
              open_issues_count: 0,
              language: null,
              html_url: `https://github.com/phil65/${body.name}`,
            },
            { status: 201 },
          ),
        );
      }
      if (req.method === "DELETE" && url.pathname === "/repos/phil65/newpkg") {
        return new Response(null, { status: 204 });
      }
      if (req.method === "GET" && url.pathname === "/projects/org%2Fsub%2Fapp") {
        if (req.headers.get("private-token") !== "glpat-bun") {
          return Response.json({ message: "401 Unauthorized" }, { status: 401 });
        }
        return Response.json({
          id: 99,
          name: "app",
          path: "app",
          path_with_namespace: "org/sub/app",
          namespace: { full_path: "org/sub" },
          description: "Nested GitLab project",
          default_branch: "main",
          visibility: "private",
          archived: false,
          star_count: 12,
          forks_count: 1,
          open_issues_count: 2,
          web_url: "https://gitlab.com/org/sub/app",
        });
      }
      if (req.method === "GET" && url.pathname === "/repos/forgejo/forgejo") {
        if (req.headers.get("authorization") !== "token gt-bun") {
          return Response.json({ message: "unauthorized" }, { status: 401 });
        }
        return Response.json({
          owner: { login: "forgejo" },
          name: "forgejo",
          full_name: "forgejo/forgejo",
          description: "Codeberg repo",
          default_branch: "forgejo",
          private: false,
          fork: false,
          archived: false,
          stars_count: 55,
          forks_count: 9,
          open_issues_count: 4,
          language: "Go",
          html_url: "https://codeberg.org/forgejo/forgejo",
        });
      }
      if (req.method === "PATCH" && url.pathname === "/repos/phil65/githarbor/issues/comments/500") {
        return req.json().then((body) =>
          Response.json({
            id: 500,
            body: body.body,
            user: { login: "phil65" },
            created_at: "2026-01-01T00:00:00Z",
          }),
        );
      }
      if (
        req.method === "GET" &&
        url.pathname === "/repos/phil65/githarbor/issues/comments/500/reactions"
      ) {
        return Response.json([{ id: 91, content: "eyes", user: { login: "phil65" } }]);
      }
      if (
        req.method === "POST" &&
        url.pathname === "/repos/phil65/githarbor/issues/comments/500/reactions"
      ) {
        return req.json().then((body) =>
          Response.json(
            { id: 92, content: body.content, user: { login: "phil65" } },
            { status: 201 },
          ),
        );
      }
      if (req.method === "POST" && url.pathname === "/graphql") {
        return req.text().then((text) => {
          if (text.includes("addPullRequestReviewThreadReply")) {
            return Response.json({
              data: {
                addPullRequestReviewThreadReply: {
                  comment: {
                    databaseId: 701,
                    id: "PRRC_701",
                    body: "Fixed!",
                    createdAt: "2026-01-02T00:00:00Z",
                    author: { login: "phil65" },
                  },
                },
              },
            });
          }
          if (text.includes("resolveReviewThread")) {
            return Response.json({
              data: { resolveReviewThread: { thread: { isResolved: true } } },
            });
          }
          return Response.json({
            data: {
              repository: {
                pullRequest: {
                  reviewThreads: {
                    nodes: [
                      {
                        id: "PRRT_1",
                        isResolved: false,
                        isOutdated: false,
                        path: "src/lib.rs",
                        line: 10,
                        comments: {
                          nodes: [
                            {
                              databaseId: 700,
                              id: "PRRC_700",
                              body: "nit",
                              createdAt: "2026-01-01T00:00:00Z",
                              author: { login: "reviewer" },
                            },
                          ],
                        },
                      },
                    ],
                  },
                },
              },
            },
          });
        });
      }
      return Response.json({ message: "Not Found" }, { status: 404 });
    },
  });
  baseUrl = `http://127.0.0.1:${server.port}`;
});

afterAll(() => {
  server.stop(true);
});

describe("githarbor-napi", () => {
  test("exports version", () => {
    expect(version()).toBe(pkg.version);
  });

  test("fetches repo info, filtered issues, and file content via Bun", async () => {
    const repo = open("https://github.com/phil65/githarbor", {
      baseUrl,
      token: "tok",
    });
    expect(repo.forge).toBe("github");
    expect(repo.owner).toBe("phil65");
    expect(repo.name).toBe("githarbor");
    expect(repo.capabilities.workflows).toBe(true);

    const info = await repo.getInfo();
    expect(info.stars).toBe(77);
    expect(info.defaultBranch).toBe("main");

    const issues = await repo.listIssues();
    expect(issues.length).toBe(1);
    expect(issues[0]!.title).toBe("Bun test issue");

    const file = await repo.getFile("README.md");
    expect(file.text).toBe("hello");

    const status = await repo.getCommitStatus("main");
    expect(status.state).toBe("success");
    expect(status.checks[0]!.context).toBe("ci/bun");

    const diff = await repo.getPrDiff(7);
    expect(diff).toContain("+b");

    const raw = (await repo.requestJson("GET", "/repos/phil65/githarbor")) as {
      stargazers_count: number;
    };
    expect(raw.stargazers_count).toBe(77);

    expect(repo.capabilities.codeSearch).toBe(true);
    const foundIssues = await repo.searchIssues("Bun", { state: "open" });
    expect(foundIssues.length).toBe(1);
    expect(foundIssues[0]!.number).toBe(11);

    const codeHits = await repo.searchCode("open", { extension: "ts" });
    expect(codeHits.length).toBe(1);
    expect(codeHits[0]!.path).toBe("src/index.ts");
    expect(codeHits[0]!.snippet).toBe("export function open");

    const asset = await repo.uploadReleaseAsset({
      tagName: "v0.2.0",
      name: "bun.bin",
      data: Buffer.from("hello-bun"),
    });
    expect(asset.name).toBe("bun.bin");
    expect(asset.size).toBe(9);

    const runs = await repo.listWorkflowRuns({ branch: "main", status: "completed", limit: 5 });
    expect(runs.length).toBe(1);
    expect(runs[0]!.id).toBe("501");
    expect(runs[0]!.conclusion).toBe("failure");

    expect(repo.eventKinds).toContain("workflow_run.completed");
    const start = await repo.pollEvents({ kinds: ["workflow_run.completed"] });
    expect(start.events).toEqual([]);
    expect(start.nextPollSecs).toBe(60);
    // A cursor from when the repository had no runs yet.
    const page = await repo.pollEvents({
      kinds: ["workflow_run.completed"],
      cursor: JSON.stringify({ ...JSON.parse(start.cursor), runs: {} }),
    });
    expect(page.events.map((e) => e.kind)).toEqual(["workflow_run.completed"]);
    expect(page.events[0]!.workflowRun!.conclusion).toBe("failure");
    await expect(repo.pollEvents({ kinds: ["nope"] })).rejects.toThrow("unknown event kind");
    const named = await repo.pollEvents({
      kinds: ["issue.commented", "pull_request.reviewed", "release.published", "branch.pushed"],
      cursor: JSON.stringify({
        ...JSON.parse(start.cursor),
        comments: {},
        reviews: {},
        releases: {},
        pushes: {},
      }),
    });
    const [commented, reviewed, released, pushed] = named.events;
    expect([commented!.number, commented!.comment!.author.username]).toEqual([5, "ann"]);
    expect([reviewed!.number, reviewed!.review!.state]).toEqual([7, "approved"]);
    expect(released!.release!.tagName).toBe("v9");
    expect([pushed!.push!.branch, pushed!.push!.before, pushed!.push!.forced]).toEqual([
      "main",
      "a1",
      true,
    ]);

    const jobs = await repo.listWorkflowJobs("501");
    expect(jobs.length).toBe(1);
    expect(jobs[0]!.id).toBe("9001");
    expect(jobs[0]!.steps[0]!.name).toBe("bun test");

    const logs = await repo.getJobLogs("9001");
    expect(logs).toContain("(fail) suite > adds numbers");
    const anns = await repo.listJobAnnotations("9001");
    expect(anns.length).toBe(2);
    expect(anns[1]!.path).toBe("src/lib.rs");

    const artifacts = await repo.listWorkflowArtifacts("501");
    expect(artifacts.length).toBe(1);
    expect(artifacts[0]!.id).toBe("777");
    const zipBytes = await repo.downloadWorkflowArtifact("777");
    expect(zipBytes.toString("utf8")).toBe("zipbin");

    const dispatched = await repo.dispatchWorkflow({
      workflowId: "ci.yml",
      gitRef: "main",
      inputs: { env: "staging" },
    });
    expect(dispatched.runId).toBe("502");
    expect(dispatched.url).toBe("https://github.com/phil65/githarbor/actions/runs/502");
    await repo.rerunWorkflowRun("501", true);
    await repo.cancelWorkflowRun("501");

    const labels = await repo.listLabels();
    expect(labels.length).toBe(1);
    expect(labels[0]!.name).toBe("bug");

    const createdLabel = await repo.createLabel({
      name: "triage",
      color: "ededed",
      description: "Needs review",
    });
    expect(createdLabel.name).toBe("triage");
    await repo.deleteLabel("triage");

    const milestones = await repo.listMilestones("open");
    expect(milestones.length).toBe(1);
    expect(milestones[0]!.title).toBe("v0.3.0");

    const createdMs = await repo.createMilestone({
      title: "v0.4.0",
      description: "Next",
      dueOn: "2026-12-31T00:00:00Z",
    });
    expect(createdMs.number).toBe(4);
    expect(createdMs.title).toBe("v0.4.0");

    const reactions = await repo.listIssueReactions(1);
    expect(reactions.length).toBe(1);
    expect(reactions[0]!.content).toBe("+1");

    const addedRx = await repo.addPrReaction(1, "rocket");
    expect(addedRx.id).toBe("88");
    expect(addedRx.content).toBe("rocket");
    await repo.removeIssueReaction(1, "+1");
    await repo.removePrReaction(1, "88");

    const edited = await repo.updateIssueComment(1, "500", "updated body");
    expect(edited.body).toBe("updated body");
    await repo.deleteIssueComment(1, "500");

    const crx = await repo.listCommentReactions(1, "500");
    expect(crx[0]!.content).toBe("eyes");
    const addedCrx = await repo.addCommentReaction(1, "500", "+1");
    expect(addedCrx.id).toBe("92");
    await repo.removeCommentReaction(1, "500", "eyes");

    const threads = await repo.listPrReviewThreads(7);
    expect(threads.length).toBe(1);
    expect(threads[0]!.id).toBe("PRRT_1");
    expect(threads[0]!.isResolved).toBe(false);
    const reply = await repo.replyPrReviewThread(7, "PRRT_1", "Fixed!");
    expect(reply.id).toBe("701");
    await repo.resolvePrReviewThread(7, "PRRT_1", true);

    const triage = await repo.ciTriage({ branch: "main", logMode: "error" });
    expect(triage.totalJobs).toBe(1);
    expect(triage.failedJobCount).toBe(1);
    expect(triage.failedJobs[0]!.failedSteps).toEqual(["bun test"]);
    expect(triage.failedJobs[0]!.runnerFailed).toBe(false);
    expect(triage.failedJobs[0]!.failedTests).toEqual(["suite > adds numbers"]);
    expect(triage.failedJobs[0]!.annotations.length).toBe(1);
    expect(triage.failedJobs[0]!.logExcerpt).toContain("adds numbers");

    const prCtx = await repo.prContext(7, { maxDiffBytes: 4096 });
    expect(prCtx.pr.number).toBe(7);
    expect(prCtx.files.length).toBe(1);
    expect(prCtx.reviewThreads.length).toBe(1);
    expect(prCtx.reviewThreads[0]!.id).toBe("PRRT_1");
    expect(prCtx.diff).toContain("+b");
  });

  test("resolves local .git/config remote", () => {
    const dir = mkdtempSync(join(tmpdir(), "githarbor-napi-"));
    try {
      mkdirSync(join(dir, ".git"));
      writeFileSync(
        join(dir, ".git", "config"),
        '[remote "origin"]\n\turl = git@github.com:phil65/githarbor-rs.git\n',
      );
      expect(resolveLocalRemote(dir)).toBe("git@github.com:phil65/githarbor-rs.git");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("opens gix-backed workspace on this checkout", () => {
    const ws = openWorkspace("../..");
    expect(ws.remote.forge).toBe("github");
    expect(ws.remote.name).toBe("githarbor-rs");
    const st = ws.status();
    expect(st.headSha).toBeTruthy();
    expect(Array.isArray(ws.localBranches())).toBe(true);
  });

  test("supports multi-forge, Owner CRUD, write mutations, and rejected errors", async () => {
    const gh = open("https://github.com/phil65/githarbor", {
      baseUrl,
      token: "tok",
    });

    const created = await gh.createIssue({
      title: "Bun write issue",
      body: "created from bun",
      labels: ["bug"],
    });
    expect(created.number).toBe(42);
    expect(created.title).toBe("Bun write issue");
    expect(created.labels.map((l) => l.name)).toEqual(["bug"]);

    const closed = await gh.updateIssue(42, { state: "closed", title: "Done" });
    expect(closed.state).toBe("closed");
    expect(closed.title).toBe("Done");

    const review = await gh.submitPrReview(7, "approve", "LGTM");
    expect(review.id).toBe("303");
    expect(review.body).toBe("LGTM");

    await gh.mergePullRequest(7, { method: "squash", commitTitle: "Ship #7" });
    await gh.mergePullRequest(7, { expectedHeadSha: "a".repeat(12) });
    await expect(gh.mergePullRequest(7, { expectedHeadSha: "b".repeat(40) })).rejects.toMatchObject({
      code: "Cancelled",
      message: expect.stringContaining("Read the pull request again"),
    });
    await expect(
      gh.submitPrReview(7, "approve", "", { expectedHeadSha: "main" }),
    ).rejects.toThrow(/expected_head_sha/);

    const echoed = await gh.submitPrReview(7, "comment", "ECHO", {
      comments: [
        { path: "a.ts", line: 3, startLine: 1, body: "range" },
        { path: "a.ts", line: 2, side: "old", body: "gone" },
      ],
    });
    expect(JSON.parse(echoed.body)).toEqual([
      { path: "a.ts", line: 3, side: "RIGHT", body: "range", start_line: 1, start_side: "RIGHT" },
      { path: "a.ts", line: 2, side: "LEFT", body: "gone" },
    ]);
    await expect(
      gh.submitPrReview(7, "comment", "", {
        comments: [{ path: "a.ts", line: 2, side: "left", body: "x" }],
      }),
    ).rejects.toThrow(/diff side/);

    // Async API errors must reject the JS Promise rather than resolving to an Error.
    await expect(gh.getIssue(401)).rejects.toThrow(/Bad credentials|auth/i);
    await expect(gh.getIssue(429)).rejects.toThrow(/rate limit/i);
    await expect(gh.getIssue(999)).rejects.toThrow(/not found/i);

    // Owner CRUD
    const owner = openOwner("https://github.com/phil65", {
      baseUrl,
      token: "tok",
    });
    expect(owner.forge).toBe("github");
    expect(owner.name).toBe("phil65");
    const user = await owner.getUser();
    expect(user.username).toBe("phil65");
    const repos = await owner.listRepositories(5);
    expect(repos.length).toBe(1);
    expect(repos[0]!.name).toBe("githarbor");
    const newRepo = await owner.createRepository("newpkg", "desc", true);
    expect(newRepo.name).toBe("newpkg");
    expect(newRepo.private).toBe(true);
    await owner.deleteRepository("newpkg");

    // GitLab nested subgroup
    const gl = open("https://gitlab.com/org/sub/app", {
      baseUrl,
      token: "glpat-bun",
    });
    expect(gl.forge).toBe("gitlab");
    expect(gl.owner).toBe("org/sub");
    expect(gl.name).toBe("app");
    const glInfo = await gl.getInfo();
    expect(glInfo.stars).toBe(12);
    expect(glInfo.private).toBe(true);

    // Codeberg / Gitea + NotSupported rejection
    const gt = open("https://codeberg.org/forgejo/forgejo", {
      baseUrl,
      token: "gt-bun",
    });
    expect(gt.forge).toBe("gitea");
    expect(gt.capabilities.codeSearch).toBe(false);
    const gtInfo = await gt.getInfo();
    expect(gtInfo.stars).toBe(55);
    await expect(gt.searchCode("main")).rejects.toThrow(/not supported/i);

    // GitCafe (optional `gitcafe` feature, enabled via `all`)
    const cafe = open("https://git.cafe/alice/demo/pull/3", {
      baseUrl,
      token: "cafe-bun",
    });
    expect(cafe.forge).toBe("gitcafe");
    expect(cafe.owner).toBe("alice");
    expect(cafe.name).toBe("demo");
    expect(cafe.capabilities.languages).toBe(false);
    await expect(cafe.getLanguages()).rejects.toThrow(/not supported/i);

    // Azure DevOps (optional `azure_devops` feature, enabled via `all`)
    const azure = open(
      "https://dev.azure.com/contoso/My%20Project/_git/web%20app/pullrequest/3",
      { baseUrl, token: "azure-bun" },
    );
    expect(azure.forge).toBe("azure-devops");
    expect(azure.owner).toBe("contoso/My Project");
    expect(azure.name).toBe("web app");
    expect(azure.capabilities.releases).toBe(false);
    await expect(azure.listReleases()).rejects.toThrow(/not supported/i);

    // Cursor Origin (optional `cursor_origin` feature, enabled via `all`)
    const origin = open("https://cursor.com/codebase/alice/demo/pull/3", {
      baseUrl,
      token: "origin-bun",
    });
    expect(origin.forge).toBe("cursor-origin");
    expect(origin.owner).toBe("alice");
    expect(origin.name).toBe("demo");
    expect(origin.capabilities.releases).toBe(false);
    await expect(origin.listIssues()).rejects.toThrow(/not supported/i);

    // TanStack Source (optional `tanstack_source` feature, enabled via `all`)
    const source = open("https://source.tanstack.com/@alice/demo/pull/3", {
      baseUrl,
      token: "src-bun",
    });
    expect(source.forge).toBe("tanstack-source");
    expect(source.owner).toBe("alice");
    expect(source.name).toBe("demo");
    expect(source.capabilities.languages).toBe(false);
    await expect(source.getLanguages()).rejects.toThrow(/not supported/i);

    // Bitbucket Cloud (optional `bitbucket` feature, enabled via `all`)
    const bitbucket = open("https://bitbucket.org/alice/demo/pull-requests/3", {
      baseUrl,
      token: "me@example.com:bb-bun",
    });
    expect(bitbucket.forge).toBe("bitbucket");
    expect(bitbucket.owner).toBe("alice");
    expect(bitbucket.name).toBe("demo");
    expect(bitbucket.capabilities.releases).toBe(false);
    await expect(bitbucket.listIssues()).rejects.toThrow(/not supported/i);
  });
});

test("commitFiles writes and deletes files in one commit", async () => {
  const head = "a".repeat(40);
  const done = "c".repeat(40);
  const writes: Record<string, any> = {};
  const forge = Bun.serve({
    port: 0,
    async fetch(req) {
      const route = new URL(req.url).pathname.replace("/repos/phil65/notes", "");
      if (req.method !== "GET") writes[route] = await req.json();
      const answers: Record<string, unknown> = {
        "/branches/main": { name: "main", commit: { sha: head, commit: { message: "Start" } } },
        [`/git/commits/${head}`]: { sha: head, message: "Start", tree: { sha: "root" } },
        "/git/trees/root": {
          tree: [{ path: "old.md", mode: "100644", type: "blob", sha: "b1" }],
        },
        "/git/blobs": { sha: "blob" },
        "/git/trees": { sha: "tree" },
        "/git/commits": { sha: done, message: "Sync", tree: { sha: "tree" }, parents: [{ sha: head }] },
        "/git/refs/heads/main": { ref: "refs/heads/main", object: { sha: done } },
      };
      const answer = answers[route];
      return answer
        ? Response.json(answer)
        : Response.json({ message: "Not Found" }, { status: 404 });
    },
  });
  try {
    const repo = open("https://github.com/phil65/notes", {
      baseUrl: `http://127.0.0.1:${forge.port}`,
      token: "test-tok",
    });
    const input = { branch: "main", expectedHeadSha: head, message: "Sync" };
    const commit = await repo.commitFiles({
      ...input,
      write: { "b.bin": Buffer.from([0xff]), "a.md": "# Ä\n" },
      delete: ["old.md"],
    });
    expect(commit.sha).toBe(done);
    expect(commit.parents).toEqual([head]);
    expect(writes["/git/blobs"].content).toBe("/w==");
    expect(writes["/git/trees"].tree).toEqual([
      { path: "a.md", mode: "100644", type: "blob", content: "# Ä\n" },
      { path: "b.bin", mode: "100644", type: "blob", sha: "blob" },
      { path: "old.md", mode: "100644", type: "blob", sha: null },
    ]);

    await expect(
      repo.commitFiles({ ...input, expectedHeadSha: "b".repeat(40), write: { "a.md": "" } }),
    ).rejects.toMatchObject({ code: "Cancelled", message: expect.stringContaining("the branch") });
    await expect(repo.commitFiles(input)).rejects.toThrow();
  } finally {
    forge.stop(true);
  }
});

test("searchCommits says that it cannot filter by author", async () => {
  const repo = open("https://github.com/phil65/notes", { baseUrl: "http://127.0.0.1:1" });
  await expect(
    // @ts-expect-error: for callers without types
    repo.searchCommits("fix", { author: "alice" }),
  ).rejects.toMatchObject({ code: "InvalidArg", message: expect.stringContaining("listCommits") });
});

test("paths and names stay in the repository", async () => {
  // Nobody listens there: a request would be another error.
  const repo = open("https://gitlab.com/o/r", { baseUrl: "http://127.0.0.1:1", token: "t" });
  const diff = "--- /dev/null\n+++ b/../pulls/17/merge\n@@ -0,0 +1 @@\n+x\n";
  const input = { title: "t", baseBranch: "main", diff };
  const refused = { code: "InvalidArg", message: expect.stringContaining("..") };
  await expect(repo.createPullRequestFromDiff(input)).rejects.toMatchObject(refused);
  await expect(repo.deleteLabel("..")).rejects.toMatchObject(refused);
  await expect(repo.deleteIssueComment(5, "../..")).rejects.toMatchObject(refused);
  await expect(repo.getFile("../../x")).rejects.toMatchObject(refused);
});
