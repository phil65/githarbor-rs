# `githarbor-rs`

Unified async Rust client for **GitHub**, **GitLab**, and **Gitea / Forgejo / Codeberg**, with
native bindings for **Python** (`pyo3`, async-only) and **TypeScript / Bun / Node** (`napi-rs`),
plus a single-binary **CLI & MCP server**.

## Highlights

- **One shared core** across Rust (`githarbor`), Python (`githarbor-rs`), TypeScript/Bun
  (`githarbor-rs`), and CLI/MCP (`githarbor-cli`).
- **Thin `reqwest` (`rustls`) + `serde` clients** — no heavy vendor SDKs, no Pydantic schema bloat.
  Python `import githarbor_rs` loads in **< 1 ms** (vs. ~600 ms with eager Python forge SDKs).
- **Local checkout augmentation**: pass `"."` (or `open_local(".")`) to automatically resolve the
  remote URL from `.git/config` (supporting worktrees, submodules, HTTPS, and SSH URLs).
- **Self-hosted & subgroup first-class**: GitHub Enterprise, self-hosted GitLab (including nested
  subgroups `org/team/repo`), Codeberg, and self-hosted Gitea/Forgejo—with safe token handling that
  never sends default env tokens to custom hosts.
- **Cross-forge `create_pull_request_from_diff`**: pure-Rust unified diff parsing and application
  working identically across GitHub, GitLab, and Gitea/Forgejo.

## Workspace layout

| Crate | Purpose |
|---|---|
| `crates/githarbor` | Core async Rust library (`github`, `gitlab`, `gitea`, `diff`, `schema` features) |
| `crates/githarbor-cli` | `githarbor` CLI (`--json`) + stdio MCP server (`githarbor mcp` via `rmcp`) |
| `crates/githarbor-py` | Async-only PyO3 Python bindings (`_githarbor_rs` + `.pyi` stubs, Python >= 3.14) |
| `crates/githarbor-napi` | `napi-rs` native bindings for Bun / Node with auto-generated `index.d.ts` |

## Quickstart

### Rust

```rust
use githarbor::{ClientOptions, ListIssuesOpts, open};

#[tokio::main]
async fn main() -> githarbor::Result<()> {
    let repo = open("https://github.com/phil65/githarbor", ClientOptions::default())?;
    let info = repo.get_info().await?;
    let issues = repo.list_issues(&ListIssuesOpts::default()).await?;
    println!("{} ({} stars, {} open issues)", info.full_name, info.stars, issues.len());
    Ok(())
}
```

### Python (async-only)

```python
import asyncio
import githarbor_rs

async def main() -> None:
    repo = githarbor_rs.open("https://github.com/phil65/githarbor")
    info = await repo.get_info()
    issues = await repo.list_issues(state="open")
    print(info.full_name, info.stars, len(issues))

asyncio.run(main())
```

### TypeScript / Bun

```ts
import { open } from "githarbor-rs";

const repo = open("https://github.com/phil65/githarbor");
const info = await repo.getInfo();
const issues = await repo.listIssues({ state: "open" });
console.log(info.fullName, info.stars, issues.length);
```

### CLI & MCP server

```bash
githarbor info                                   # resolves `.` from .git/config
githarbor issues https://github.com/phil65/githarbor --json
githarbor compare main feat --repo .
githarbor mcp --repo .                           # stdio MCP server
```

## Development

```bash
# Rust workspace
mbx fmt --all --check
mbx clippy --workspace --all-targets -- -D warnings
mbx test --workspace

# Python bindings
cd crates/githarbor-py && uv sync && uv run pytest -q

# TypeScript / Bun bindings
cd crates/githarbor-napi && bun install && bun run build && bun test
```

See [SPEC.md](SPEC.md) and [PLAN.md](PLAN.md) for architecture and roadmap details.
