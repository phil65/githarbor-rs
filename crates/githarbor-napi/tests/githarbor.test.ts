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
