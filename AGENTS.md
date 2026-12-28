# AGENTS.md (`githarbor-rs`)

## Overview

`githarbor-rs` is a unified async Rust client for Git hosting forges (**GitHub**, **GitLab**,
**Gitea / Forgejo / Codeberg**, and optional **Gitly**, **GitCafe**, **Azure DevOps**, **Cursor Origin**, **TanStack Source** and **Bitbucket Cloud**) with native bindings for **Python**
(`pyo3`, async-only) and **TypeScript / Bun / Node** (`napi-rs`), plus a single-binary **CLI &
MCP server**. See [SPEC.md](SPEC.md) and [PLAN.md](PLAN.md) for the full design and milestones.

The docs site (`docs/`, `zensical.toml`, published by `docs.yml` to <https://phil65.github.io/githarbor-rs/>)
includes sections of the README (`<!-- --8<-- [start:name] -->` markers): edit the text there.
Preview with `uvx zensical serve`. Links between README sections use the site's URL.

## Layout

- `crates/githarbor/` — core Rust library (`error`, `model`, `url`, `local`, `http`, `traits`,
  `repository`, `owner`, `composite`, `diff`, `events` (see [EVENTS_PLAN.md](EVENTS_PLAN.md)), `workspace`, and feature-gated
  `providers/{github,gitlab,gitea,gitly,gitcafe,azure_devops,cursor_origin,tanstack_source,bitbucket}/`).
- `crates/githarbor-cli/` — `githarbor` CLI binary + `githarbor mcp` stdio MCP server (`rmcp`,
  in `src/mcp/`).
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

`.repodeck.toml` has the upstreams with their pins (`[[watch]]`) and the recurring jobs with their steps
(`[[tasks]]`, e.g. `check-rust`): look there before a sync.

Pin the upstream API version / commit whenever updating a provider or protocol surface so future
syncs can diff directly against upstream.

| Spec | URL | Targets (pinned) | Code | Update check |
|---|---|---|---|---|
| GitHub REST API | https://docs.github.com/en/rest | REST v3 (`X-GitHub-Api-Version: 2022-11-28`, checked `2026-12-23`), `Link` pagination, `/repos/{o}/{r}/*`, `/users/*`, `/orgs/*`, GraphQL review threads | `crates/githarbor/src/providers/github/` | https://docs.github.com/en/rest/about-the-rest-api/api-versions |
| GitLab REST API | https://docs.gitlab.com/api/rest/ | REST v4 (`/api/v4`, checked `2026-12-23` with 19.7; `merge_status` is deprecated but stays until v5 and says only whether there are conflicts, unlike `detailed_merge_status`), URL-encoded `{namespace}%2F{repo}`, `x-next-page` pagination, `/projects/{id}/*`, `/users/*`, `/groups/*` | `crates/githarbor/src/providers/gitlab/` | https://docs.gitlab.com/api/rest/ |
| Gitea / Forgejo API | https://gitea.com/api/swagger | REST v1 (`/api/v1`), Gitea `v28.5.0` (`2026-12-17`, same swagger as `v28.4.0`) & Forgejo `17.0.0-178-4e13368+gitea-1.22.0` (`2026-12-23`; thread replies and `resolve` only on its development branch, for 18; reviews and `head_commit_id` in the server sources of `2026-12-13`, `extra_lines_count` since Forgejo 16), `Link` pagination, `/repos/{o}/{r}/*`, `/users/*`, `/orgs/*` | `crates/githarbor/src/providers/gitea/` | `gh api repos/go-gitea/gitea/releases/latest --jq .tag_name` & `curl -s https://codeberg.org/api/v1/version` |
| Gitly REST API | https://github.com/gitlylabs/gitly | REST v1 (`/api/v1`, optional `gitly` feature), pinned to `gitlylabs/gitly@5caafe986aa6` (`5caafe986aa6445e9b76b422435e8945cad76742`, `2026-12-05`); Bearer auth, form-encoded POST writes | `crates/githarbor/src/providers/gitly/` | `gh api repos/gitlylabs/gitly/commits/master --jq .sha` & diff `api_v1_routes.v`, `repo/branch_routes.v`, `label_routes.v`, `repository_management_routes.v` |
| GitCafe REST API | https://git.cafe/api/openapi/json | Unversioned REST (`/api`, OpenAPI 3.1 `info.version` `0.0.0`, optional `gitcafe` feature), spec downloaded `2026-12-25` (sha256 `817f497252c65a14c998f12055d80bde40f0a89799022c2bdf603dfc8bb0aff6`), every path the provider uses compared with it (it has no body schema for `refs/creations` and `changesets`); Bearer auth, cursor pagination (`after` + body `next`), async push jobs (`refs/creations`, `refs/deletions`, `changesets`), merge operations | `crates/githarbor/src/providers/gitcafe/` | re-download `https://git.cafe/api/openapi/json`, compare its sha256 and diff the `paths` / `components.schemas` used by the provider |
| Azure DevOps REST API | https://learn.microsoft.com/en-us/rest/api/azure/devops/ | REST `7.1` (optional `azure_devops` feature; the newest released version, `7.2` is a preview; docs view `azure-devops-rest-7.1`, checked `2026-12-23`), preview resources `policy/evaluations` `7.1-preview.1`, `wit/.../comments` `7.1-preview.4`, comment reactions, `projectanalysis/languagemetrics` and `connectionData` `7.1-preview.1`; Basic (PAT) / Bearer (Entra) auth, `x-ms-continuationtoken` or `$top` / `$skip` pagination, code search on `almsearch.dev.azure.com` | `crates/githarbor/src/providers/azure_devops/` | `curl -s -X OPTIONS https://dev.azure.com/dnceng-public/_apis/ \| jq '[.value[] \| select(.area=="git") \| .releasedVersion] \| max'` (the resource list of the live service; a value above `7.1` is a new release); docs as Markdown: `curl -L -H 'accept: text/markdown' <page>?view=azure-devops-rest-7.1` |
| Cursor Origin API | https://cursor.com/docs/api/origin/openapi.yaml | Early beta `v1alpha1` (`https://api.cursor.com/v1/origin`, optional `cursor_origin` feature), spec downloaded `2026-12-25` (sha256 `efa931b61db2195d421fa1c65550d56e563ac48eaa359473819a7ebc1a08691b`; reference and changelog up to `2026-12-17` at https://docs.grok.com/build/agents-window/api/origin.md, whose own `openapi.yaml` is older than the deployed routes); Bearer auth, `pageToken` / `nextPageToken` pagination, int64 as JSON strings | `crates/githarbor/src/providers/cursor_origin/` | re-download the spec, compare its sha256, diff the `paths` / `components.schemas` used by the provider, and read `…/api/origin/changelog.md` from `2026-12-17` on |
| TanStack Source REST API | https://source.tanstack.com/llms.txt | REST v1 (`/api/v1`, private beta, no OpenAPI spec, optional `tanstack_source` feature); `/llms.txt` of `2026-12-27` (sha256 `38163de88111978efad15d4947b3c5f6d36eceab896c572f9da8ce314944b2a8`) and `/docs/rest`, shapes checked against live anonymous answers; details from the `src` CLI bundle `/cli/src-main.mjs` of `2026-12-13` (sha256 `19de8e025c03920728224345a5e5dada9ba5872825438b761b785dfd3d76a87b`; milestones and the new base of a pull request from the one of `2026-12-27`, sha256 `3326f55c1d0e87416e07eda5a75fd07e41ccb9df8441a213f510e6257666e734`, and `/docs/pull-requests-stacks-create`; `/llms.txt` does not name `base` for `PATCH /pulls/{n}`); Bearer auth, `cursor` + body `next` pagination, refs from Git smart HTTP (`info/refs`) | `crates/githarbor/src/providers/tanstack_source/` | `curl -s https://source.tanstack.com/llms.txt \| sha256sum`; on a change diff the sections `Releases`, `REST` and `CI REST`, then run the live test (`live_tanstack_source_public_repos`) |
| Bitbucket Cloud REST API | https://api.bitbucket.org/swagger.json | REST 2.0 (`/2.0`, Swagger 2.0, optional `bitbucket` feature), spec downloaded `2026-12-23` (sha256 `d93bf2cecf5159b205974c178647fc03d5c22dac605fb477a9dd53c4ea82e04d`), changelog read up to `2026-12-16`; Bearer or Basic (`email:token`) auth, body `next` pagination, `q` filters, merge tasks; no issue tracker (removed `2026-08-20`, CHANGE-3071); Data Center / Server (`/rest/api/1.0`) is refused | `crates/githarbor/src/providers/bitbucket/` | re-download the spec, compare its sha256 and diff the paths used by the provider; read https://developer.atlassian.com/cloud/bitbucket/changelog/ for removals |
| MCP | https://modelcontextprotocol.io/specification/latest | Spec `2026-07-28` via `rmcp 3.17.0` (stdio transport, tools, resources, prompts, progress notifications) | `crates/githarbor-cli/src/mcp/` | `gh api repos/modelcontextprotocol/modelcontextprotocol/releases/latest --jq .tag_name` & `crates.io` `rmcp` |
