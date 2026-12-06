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
    expect(version()).toBe("0.1.0");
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
    expect(st.branch).toBe("main");
    expect(st.headSha).toBeTruthy();
    expect(ws.localBranches()).toContain("main");
  });
});
