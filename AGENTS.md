# AGENTS.md (`githarbor-rs`)

## Overview

`githarbor-rs` is a unified async Rust client for Git hosting forges (**GitHub**, **GitLab**,
**Gitea / Forgejo / Codeberg**) with native bindings for **Python** (`pyo3`, async-only) and
**TypeScript / Bun / Node** (`napi-rs`), plus a single-binary **CLI & MCP server**. See
[SPEC.md](SPEC.md) and [PLAN.md](PLAN.md) for the full design and milestones.

## Layout

- `crates/githarbor/` — core Rust library (`error`, `model`, `url`, `local`, `http`, `traits`,
  `repository`, `owner`, `diff`, and feature-gated `providers/{github,gitlab,gitea}`).
- `crates/githarbor-cli/` — `githarbor` CLI binary + `githarbor mcp` stdio MCP server (`rmcp`).
- `crates/githarbor-py/` — async-only PyO3 bindings (`_githarbor_rs` + typed Python wrapper & stubs).
- `crates/githarbor-napi/` — `napi-rs` native bindings for Bun / Node with generated `index.d.ts`.

## Commands

Always build through `mbx` (`mr_boxington`) for the shared target cache — never mix plain `cargo`
and `mbx` in the same checkout:

```bash
mbx fmt --all --check
mbx clippy --workspace --all-targets -- -D warnings
mbx test --workspace
```

Python bindings:
```bash
cd crates/githarbor-py && uv sync && uv run pytest -q
uv sync --reinstall-package githarbor-rs   # after Rust changes
```

TypeScript / Bun bindings:
```bash
cd crates/githarbor-napi && bun test
```

## Conventions

- Rust edition 2024, `resolver = "3"`, MSRV 1.95.
- Thin `reqwest 0.13` (`rustls`) + `serde` clients per forge — no vendor forge SDK crates.
- All remote providers share the same `HttpClient` (retries on 429/5xx, rate limits, pagination,
  error mapping).
- Local Git checkouts augment remote forges via `.git/config` remote discovery (`open_local`),
  never as a half-implemented forge provider.
- Secrets use `secrecy::SecretString` and are never logged, debug-printed, or serialized. Never
  send default env tokens (`GITHUB_TOKEN`, `GITLAB_TOKEN`, etc.) to custom `base_url` hosts.

## Specs

| Spec | URL | Targets | Code | Update check |
|---|---|---|---|---|
| GitHub REST API | https://docs.github.com/en/rest | REST v3 (`X-GitHub-Api-Version: 2022-11-28`), `Link` pagination, `/repos/{o}/{r}/*`, `/users/*`, `/orgs/*` | `crates/githarbor/src/providers/github.rs` | same URL |
| GitLab REST API | https://docs.gitlab.com/api/rest/ | REST v4 (`/api/v4`), URL-encoded `{namespace}%2F{repo}`, `x-next-page` pagination, `/projects/{id}/*`, `/users/*`, `/groups/*` | `crates/githarbor/src/providers/gitlab.rs` | same URL |
| Gitea / Forgejo API | https://gitea.com/api/swagger | REST v1 (`/api/v1`), `Link` pagination, `/repos/{o}/{r}/*`, `/users/*`, `/orgs/*` | `crates/githarbor/src/providers/gitea.rs` | https://codeberg.org/api/swagger |
| MCP | https://modelcontextprotocol.io/specification/latest | stdio MCP server via `rmcp` | `crates/githarbor-cli/src/mcp.rs` | same URL |
