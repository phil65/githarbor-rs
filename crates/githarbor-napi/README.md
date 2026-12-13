# `githarbor-rs` (TypeScript / Bun / Node)

Native `napi-rs` bindings for [`githarbor-rs`](https://github.com/phil65/githarbor-rs) — unified
async client for **GitHub**, **GitLab**, **Gitea / Forgejo / Codeberg**, Gitly, GitCafe, Azure DevOps,
Bitbucket Cloud, Cursor Origin, and TanStack Source
([what is tested](https://github.com/phil65/githarbor-rs#forges)), plus pure-Rust (`gix`) local workspace augmentation and host-scoped `gh`/`glab`/`tea` CLI credential discovery.

## Installation

```bash
bun add githarbor-rs
# or
npm install githarbor-rs
```

## Quickstart

```ts
import { openAuto, openWorkspace } from "githarbor-rs";

const repo = await openAuto("https://github.com/phil65/githarbor-rs");
const info = await repo.getInfo();
const issues = await repo.searchIssues("Gitly");
const hits = await repo.searchCode("resolve_token", { extension: "rs" });
console.log(info.fullName, info.stars, issues.length, hits.length);

// Upload a release asset from disk or Buffer:
// await repo.uploadReleaseAssetFile({ tagName: "v0.2.0", filePath: "dist/app.tar.gz" });

// Agent-native composite views (parallel fan-out, token-budgeted):
// const ctx = await repo.prContext(42);       // PR + CI status + files + unresolved threads + diff
// const triage = await repo.ciTriage();       // failing jobs + failed steps + ANSI-stripped log tails

// Local checkout paired with its remote forge (via pure-Rust gix):
const ws = openWorkspace(".");
const brief = await ws.brief(); // local status + open PR + CI status + unresolved threads + CI triage
console.log(brief.status, brief.pr);
```
