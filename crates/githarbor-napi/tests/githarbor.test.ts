import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { open, openWorkspace, resolveLocalRemote, version } from "../index.js";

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
      if (url.pathname === "/repos/phil65/githarbor/issues") {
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
      if (url.pathname === "/repos/phil65/githarbor/pulls/7") {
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
        return new Response("FAIL test/foo.test.ts\n");
      }
      if (
        req.method === "POST" &&
        (url.pathname === "/repos/phil65/githarbor/actions/workflows/ci.yml/dispatches" ||
          url.pathname === "/repos/phil65/githarbor/actions/runs/501/rerun-failed-jobs" ||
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
          url.pathname === "/repos/phil65/githarbor/issues/1/reactions/88")
      ) {
        return new Response(null, { status: 204 });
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
    expect(version()).toBe("0.3.0");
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

    const jobs = await repo.listWorkflowJobs("501");
    expect(jobs.length).toBe(1);
    expect(jobs[0]!.id).toBe("9001");
    expect(jobs[0]!.steps[0]!.name).toBe("bun test");

    const logs = await repo.getJobLogs("9001");
    expect(logs).toContain("FAIL test/foo.test.ts");

    await repo.dispatchWorkflow({
      workflowId: "ci.yml",
      gitRef: "main",
      inputs: { env: "staging" },
    });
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
});
