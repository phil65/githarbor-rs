import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { open, resolveLocalRemote, version } from "../index.js";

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
});
