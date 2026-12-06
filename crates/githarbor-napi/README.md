# `githarbor-rs` (TypeScript / Bun / Node)

Native `napi-rs` bindings for [`githarbor-rs`](https://github.com/phil65/githarbor-rs) — unified
async client for **GitHub**, **GitLab**, and **Gitea / Forgejo / Codeberg**, plus pure-Rust
(`gix`) local workspace augmentation.

## Quickstart

```ts
import { open, openWorkspace } from "githarbor-rs";

const repo = open("https://github.com/phil65/githarbor-rs");
const info = await repo.getInfo();
const issues = await repo.listIssues({ state: "open" });
console.log(info.fullName, info.stars, issues.length);

// Local checkout paired with its remote forge (via pure-Rust gix):
const ws = openWorkspace(".");
console.log(ws.status());
const pr = await ws.currentPr();
console.log(pr);
```
