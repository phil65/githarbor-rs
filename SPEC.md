# `githarbor-rs` — Technical Specification

> **Status:** Draft v0.1 (2026-12-06)
> **What it is:** a unified async Rust client for Git hosting forges (**GitHub**, **GitLab**,
> **Gitea / Forgejo**), with native bindings for **Python** (PyO3, async-only) and
> **TypeScript / Bun / Node** (`napi-rs`), plus a single-binary **CLI & MCP server**.
> **What it is not:** a 1:1 port of Python `githarbor` or a kitchen-sink wrapper around heavy forge
> SDKs. Models and methods are redesigned cleanly; what a forge has no equivalent for returns
> `NotSupported` instead of an approximation, and local Git checkouts *augment* remote forges
> rather than pretending to be one.

---

## 1. Goals

1. **One clean async core for Rust, Python, and TypeScript.** Single implementation per forge,
   async-first (`tokio` + `reqwest`), exposed idiomatically to Rust (`async fn`), Python
   (`async def` via PyO3 + `pyo3-async-runtimes`), and Bun/Node (`Promise<T>` via `napi-rs`).
2. **Fast import and startup times.** Zero Python SDK / Pydantic schema overhead: `import githarbor`
   in Python loads a native module in milliseconds instead of ~600 ms of eager SDK imports.
3. **Thin `reqwest` + `serde` providers — no vendor SDK crates.** Every forge uses one shared HTTP
   layer (retries, rate-limit headers, pagination, TLS via `rustls`, error mapping) and private
   minimal `serde` response structs that map directly into `githarbor`'s normalized models.
4. **High conceptual alignment across providers.** Only target forges that share the core
   repository model (GitHub, GitLab, Gitea/Forgejo/Codeberg), so nearly every method works across
   all providers instead of returning `NotSupported`.
5. **Local Git as an augmenter, not a forge.** Reading `.git/config` to resolve a local checkout
   directory (`"."`) to its remote forge repository is built in with zero extra dependencies.
   Optional deeper local-checkout helpers (e.g., via `gix`) live beside the forge API, never as a
   half-implemented `Repository` provider.
6. **Self-hosted & SSH first-class.** Full support for HTTPS and SSH URLs, GitLab nested subgroups,
   and self-hosted instances (GitHub Enterprise, self-hosted GitLab, Codeberg, self-hosted
   Gitea/Forgejo) with explicit provider/host configuration and safe token handling.

---

## 2. Toolchain

- Rust edition 2024, `resolver = "3"`, MSRV `1.95` (matching `docler-rs` / `agentpool-rs`).
- Builds through `mbx` (`mbx fmt`, `mbx clippy`, `mbx test`) for the shared target cache.
- Shared core dependencies: `reqwest 0.13` (`rustls`, `json`, `query`), `tokio 1`, `serde 1`,
  `serde_json 1`, `chrono 0.4`, `thiserror 2`, `secrecy 0.10`, `url 2`, `tracing 0.1`,
  `schemars 1` (optional).
- Python bindings: `pyo3 0.30` (`abi3-py314`) + `pyo3-async-runtimes`, built with `maturin`.
- TypeScript / Bun bindings: `napi 3` + `napi-derive 3` (`napi-rs`), auto-generating `.d.ts`.
- CI: `fmt`, `clippy --workspace --all-targets -- -D warnings`, `test --workspace`, feature-matrix
  checks (each forge feature alone), plus Python (`pytest`) and Bun (`bun test`) binding suites.

---

## 3. Workspace Layout

```text
githarbor-rs/
├── Cargo.toml                  # workspace
├── SPEC.md
├── PLAN.md
├── crates/
│   ├── githarbor/              # core Rust crate: models, traits, HTTP layer, providers, local resolver
│   ├── githarbor-cli/          # `githarbor` binary: CLI subcommands + MCP server (`rmcp`)
│   ├── githarbor-py/           # PyO3 async-only Python package (`_githarbor_rs` + typed stubs)
│   └── githarbor-napi/         # napi-rs native addon for Bun / Node (+ generated `.d.ts`)
└── tests/fixtures/             # recorded sanitized REST responses for wiremock tests
```

### Core Crate Features (`githarbor`)

| Feature | Provides | Default |
|---|---|:---:|
| `github` | GitHub & GitHub Enterprise REST v3 provider | yes |
| `gitlab` | GitLab & self-hosted GitLab REST v4 provider | yes |
| `gitea` | Gitea / Forgejo / Codeberg REST v1 provider | yes |
| `gitly` | Gitly REST v1 provider | no |
| `gitcafe` | GitCafe (`git.cafe`) REST provider | no |
| `azure_devops` | Azure DevOps REST 7.1 provider (`dev.azure.com`, Azure DevOps Server) | no |
| `cursor_origin` | Cursor Origin (`origin.cursor.com`) REST provider | no |
| `tanstack_source` | TanStack Source (`source.tanstack.com`) REST v1 provider (beta API) | no |
| `bitbucket` | Bitbucket Cloud (`bitbucket.org`) REST 2.0 provider | no |
| `diff` | Unified diff parsing + `create_pull_request_from_diff` orchestration | yes |
| `schema` | `schemars::JsonSchema` derives on public models and options | no |
| `all` | `github`, `gitlab`, `gitea`, `gitly`, `gitcafe`, `azure_devops`, `cursor_origin`, `tanstack_source`, `bitbucket`, `diff`, `local`, `schema` | — |

### Evaluated and Left Out (v0.1)

- **Forge SDK crates (`octocrab`, `gitlab`, `gitea-sdk-rs`, `forgejo-api`)**: Rejected in favor of
  a shared `reqwest` + `serde` client. Avoids multiple HTTP stacks, large generated model trees,
  compile-time bloat, and version drift across Gitea/Forgejo instances.
- **Azure DevOps & Bitbucket**: left out of v0.1 for their mismatched concepts. Azure DevOps was
  added later as an optional provider: its owner is `organization/project`, work items, tags and
  iterations stand in for issues, labels and milestones (shared by all repositories of the
  project), and releases are `NotSupported`.
  Bitbucket Cloud followed as the optional `bitbucket` provider, without issues, releases and
  languages. Bitbucket Data Center / Server has a different API and stays out of scope.
- **Local `gix` provider as a `Repository` impl**: Local checkouts lack issues, PRs, releases,
  workflows, and owners. Instead, v0.1 includes a zero-dep `.git/config` remote resolver, and
  optional `gix`-backed local augmentation (e.g. local diff → remote PR) is deferred to v0.2+.

---

## 4. URL Resolution, Auth & Local Checkout Discovery

### `RepoRef` & `OwnerRef`

Parsed cleanly from HTTPS, SSH, or explicit construction:

- `https://github.com/owner/repo` / `https://github.com/owner/repo.git`
- `git@github.com:owner/repo.git` / `ssh://git@github.com/owner/repo.git`
- `https://gitlab.com/group/subgroup/repo` (arbitrary nested namespaces on GitLab)
- `https://codeberg.org/owner/repo` (auto-detected as `ForgeKind::Gitea`)
- Self-hosted instances via explicit `ClientConfig` (`ForgeKind::GitHub | GitLab | Gitea` +
  `base_url`), or optional host-to-forge mapping.

```rust
pub enum ForgeKind {
    GitHub,
    GitLab,
    Gitea, // covers Gitea, Forgejo, Codeberg
}
```

### Local Checkout Augmentation (Zero-Dep)

```rust
/// Walks up from `path` to find `.git` (handles normal repos, worktrees, submodules),
/// reads the remote URL (`remote` defaults to `"origin"`, falling back to the first remote),
/// and opens the corresponding remote `Repository`.
pub fn open_local(path: impl AsRef<Path>, opts: ClientOptions) -> Result<Repository>;
pub fn resolve_local_remote(path: impl AsRef<Path>, remote: Option<&str>) -> Result<String>;
```

### Authentication & Token Safety

- Explicit `token: Option<SecretString>` always wins.
- When no token is passed and the target is a **known default host**, fall back to standard env
  vars:
  - `github.com` → `GITHUB_TOKEN` (then `GH_TOKEN`)
  - `gitlab.com` → `GITLAB_TOKEN`
  - `codeberg.org` → `CODEBERG_TOKEN` (then `GITEA_TOKEN`)
- **Custom `base_url` safety rule** (same as `docler-rs`): never silently send `GITHUB_TOKEN` /
  `GITLAB_TOKEN` to an arbitrary custom host; custom hosts require an explicit token (or
  anonymous public access).
- Secrets are wrapped in `secrecy::SecretString` and never appear in `Debug`, logs, or serialized
  config.

---

## 5. Data Model

All models derive `Debug, Clone, Serialize, Deserialize` (and `schemars::JsonSchema` when
`feature = "schema"` is enabled). Timestamps use `chrono::DateTime<Utc>`.

- **`RepoInfo`**: `owner`, `name`, `full_name`, `description`, `default_branch`, `private`,
  `archived`, `fork`, `stars`, `forks`, `open_issues_count`, `language`, `topics`, `license`,
  `html_url`, `clone_url`, `edit_base_uri`, `created_at`, `updated_at`, `pushed_at`.
- **`User`**: `username`, `name`, `email`, `avatar_url`, `bio`, `location`, `company`, `blog`,
  `url`, `is_admin`, `followers`, `following`, `public_repos`, `created_at`.
- **`Label`**: `name`, `color`, `description`, `url`.
- **`Comment`**: `id`, `body`, `author`, `created_at`, `updated_at`, `reply_to`, `url`.
- **`Branch`**: `name`, `sha`, `protected`, `default`, `last_commit_date`, `last_commit_message`,
  `last_commit_author`.
- **`Tag`**: `name`, `sha`, `message`, `created_at`, `author`, `url`, `verified`.
- **`Commit`**: `sha`, `message`, `author`, `committer`, `created_at`, `parents`, `url`,
  `verified`, `stats: Option<CommitStats>`, `files_changed: Vec<String>`.
- **`CompareResult`**: `base`, `head`, `ahead_by`, `behind_by`, `commits: Vec<Commit>`,
  `files: Vec<DiffFile>` (`path`, `status`, `additions`, `deletions`, `patch`), `total_additions`,
  `total_deletions`.
- **`FileEntry`**: `path`, `name`, `kind` (`File | Dir | Symlink | Submodule`), `sha`, `size`,
  `download_url`.
- **`FileContent`**: `path`, `sha`, `size`, `encoding`, `bytes: Vec<u8>` (with `.text()` helper).
- **`Issue`**: `number`, `title`, `body`, `state` (`Open | Closed`), `author`, `assignees`,
  `labels`, `milestone`, `comments_count`, `created_at`, `updated_at`, `closed_at`, `url`, `visibility`.
- **`PullRequest`**: `number`, `title`, `body`, `state` (`Open | Closed | Merged`), `draft`,
  `source_branch`, `target_branch`, `head_sha`, `head_repo`, `from_fork`, `author`, `assignees`, `labels`, `merged_by`, `mergeable`,
  `commits_count`, `review_comments_count`, `additions`, `deletions`, `changed_files`,
  `created_at`, `updated_at`, `merged_at`, `closed_at`, `url`, `visibility`.
- **`Release`**: `tag_name`, `name`, `body`, `draft`, `prerelease`, `target_commitish`, `author`,
  `assets: Vec<Asset>`, `created_at`, `published_at`, `url`.
- **`Asset`**: `name`, `url`, `size`, `download_count`, `content_type`, `created_at`, `updated_at`.
- **`Workflow`**: `id`, `name`, `path`, `state`, `badge_url`, `created_at`, `updated_at`.
- **`WorkflowRun`**: `id`, `workflow_id`, `name`, `status`, `conclusion`, `branch`, `commit_sha`,
  `run_number`, `url`, `logs_url`, `created_at`, `updated_at`, `started_at`, `completed_at`.
- **`RateLimit`**: `limit`, `remaining`, `reset_at`.
- **`Capabilities`**: boolean flags declaring what a provider supports (e.g. `workflows`,
  `commit_search`, `review_comments`), so callers can inspect instead of catching `NotSupported`.

---

## 6. Core API Contract

### `Repository` (unified handle, cheap `Clone` via `Arc`)

Opened via `githarbor::open(url_or_path, opts)` or `Repository::builder(url)...build()`.
All network operations are `async fn` and accept typed option structs (with `Default` + builder
methods) instead of long positional argument lists.

| Group | Methods |
|---|---|
| **Metadata & inspection** | `forge()`, `owner()`, `name()`, `capabilities()`, `get_info()`, `get_owner_user()`, `get_languages()`, `get_contributors(opts)`, `get_rate_limit()`, `get_commit_status(git_ref)` |
| **Branches & tags** | `get_branch(name)`, `list_branches()`, `create_branch(name, base_commit)`, `compare_branches(base, head)`, `get_tag(name)`, `list_tags()` |
| **Commits** | `get_commit(sha)`, `list_commits(opts)`, `search_commits(query, opts)` |
| **Files & downloads** | `get_file(path, git_ref)`, `list_tree(path, git_ref, recursive)`, `download(path, dest, opts)` |
| **Issues** | `get_issue(number)`, `list_issues(opts)`, `create_issue(req)`, `update_issue(number, req)`, `list_issue_comments(number)`, `add_issue_comment(number, body)` |
| **Pull / Merge Requests** | `get_pull_request(number)`, `list_pull_requests(opts)`, `create_pull_request(req)`, `update_pull_request(number, req)`, `create_pull_request_from_diff(req)`, `list_pr_files(number)`, `get_pr_diff(number)`, `list_pr_comments(number)`, `add_pr_comment(number, body)`, `add_pr_review_comment(req)`, `submit_pr_review(number, req)`, `merge_pull_request(number, req)` |
| **Line comments** | `comments: Vec<ReviewLineComment>` (`path`, `line`, `start_line`, `side: New \| Old`, `body`) in `submit_pr_review`; `start_line` and `side` in `add_pr_review_comment`. Checked completely before the first write; `Error::PartialReview` (posted, drafts, unknown) when a forge that takes several requests fails in between |
| **Pinning** | `get_pr_head_sha(number)` (tip of the branch), `get_pr_diff_head_sha(number)` (head of files and diff, `None` when not known; `get_pull_request` reports it as `head_sha`, lists need not), `PrContext.diff_head_sha`; `expected_head_sha` in `submit_pr_review` and `merge_pull_request`: nothing is written unless the head is that commit, else `Error::HeadMoved { expected, actual }` |
| **Releases** | `get_release(tag)`, `get_latest_release(opts)`, `list_releases(opts)`, `create_release(req)` |
| **CI / Workflows** | `list_workflows()`, `get_workflow(id)`, `get_workflow_run(id)` |
| **Escape hatch** | `request_json(method, path, body)` — authenticated raw forge REST call reusing retries & base URL |

### Self-Hosted Auto-Detection & ETag Caching

- `open_auto(target, opts)` probes unknown self-hosted hosts (`/api/forgejo/v1/version`,
  `/api/v1/version`, `/api/v4/version`, `/api/v3/meta`) to detect the forge automatically.
- Known major public OSS instances (`salsa.debian.org`, `invent.kde.org`, `projects.blender.org`,
  `git.lix.systems`) resolve offline without probing.
- Optional bounded in-memory ETag cache (`If-None-Match` → `304 Not Modified`) in `HttpClient`
  reuses cached `GET` JSON payloads without consuming GitHub rate-limit quota.

### `Owner` (user / org / group handle)

Opened via `githarbor::open_owner(url, opts)`.

- `get_user()`
- `list_repositories(opts)`
- `create_repository(req)`
- `delete_repository(name)`

### Shared HTTP Layer Contract

Tested once with `wiremock`, relied on by all three providers:

1. **Auth & user-agent**: Standard `User-Agent: githarbor-rs/<ver>`, provider-specific auth header
   (`Bearer` for GitHub, `PRIVATE-TOKEN` for GitLab, `token` for Gitea/Forgejo).
2. **Retries**: Idempotent `GET` requests retry on `429` and transient `5xx` (exponential backoff
   honoring `Retry-After` / `X-RateLimit-Reset`, capped by configurable max retries and timeout).
   Mutating `POST`/`PUT`/`DELETE` requests do **not** blind-retry.
3. **Pagination**: Shared `paginate()` helper supporting `Link: <...>; rel="next"` (GitHub/Gitea)
   and `x-next-page` (GitLab), honoring `limit` / `max_results` early stop so callers never
   over-fetch.
4. **Error mapping**: HTTP status codes map uniformly into `githarbor::Error`:
   - `401` / `403` (non-rate-limit) → `Error::Auth`
   - `403` / `429` with rate-limit headers → `Error::RateLimited { reset_at, message }`
   - `404` → `Error::NotFound { resource }`
   - `422` / `400` → `Error::Validation { message }`
   - Unsupported forge capability → `Error::NotSupported { feature, forge }`
   - Transport / decode / local git errors → `Error::Http`, `Error::Decode`, `Error::InvalidUrl`,
     `Error::LocalGit`.

### `create_pull_request_from_diff` (Cross-Forge)

Implemented **once** in core using a small internal `commit_file` / `delete_file` provider hook +
unified diff parser:
1. Parse unified diff into per-file hunks (create / modify / delete).
2. Resolve base branch HEAD SHA and create `head_branch` (auto-named if omitted).
3. Fetch current file content for modified files, apply hunks cleanly in memory (erroring clearly
   on context mismatch), and commit changes onto `head_branch`.
4. Open the Pull / Merge Request against `base_branch`.

Works identically on GitHub, GitLab, and Gitea/Forgejo.

---

## 7. Provider Mapping Notes

| Operation | GitHub REST v3 | GitLab REST v4 | Gitea / Forgejo REST v1 |
|---|---|---|---|
| **Repo identifier** | `{owner}/{repo}` | URL-encoded `{namespace}%2F{repo}` | `{owner}/{repo}` |
| **Branches / create** | `/repos/{o}/{r}/branches`, `/git/refs` | `/projects/{id}/repository/branches` | `/repos/{o}/{r}/branches` |
| **Compare** | `/repos/{o}/{r}/compare/{b}...{h}` | `/projects/{id}/repository/compare` | `/repos/{o}/{r}/compare/{b}...{h}` |
| **Files / tree** | `/contents/{p}`, `/git/trees/{ref}?recursive=1` | `/repository/files/{p}/raw`, `/repository/tree` | `/contents/{p}`, `/git/trees/{ref}?recursive=1` |
| **Issues** | `/issues` (filter out PRs!) | `/issues` | `/issues?type=issues` |
| **PRs / MRs** | `/pulls` | `/merge_requests` | `/pulls` |
| **Review comment** | `/pulls/{n}/comments` | `/merge_requests/{n}/discussions` | `/pulls/{n}/reviews` |
| **Review with line comments** | `/pulls/{n}/reviews` `comments` (`line`, `side`, `start_line`, `start_side`) | `draft_notes` per comment, `approve`, then `draft_notes/bulk_publish` (`ids`, `note`, `reviewer_state`) | `/pulls/{n}/reviews` `comments` (`new_position`, `old_position`; Forgejo 16+ `extra_lines_count`) |
| **Merge / approve pinned to a head** | merge `sha` (409); review `commit_id` only anchors, so read before | merge and approve `sha` (409) | merge `head_commit_id` (409); review `commit_id` only marks it stale, so read before |
| **Releases** | `/releases` | `/releases` | `/releases` |
| **Languages** | `/languages` (bytes) | `/languages` (% → normalized or preserved) | `/languages` (bytes) |
| **Workflows** | `/actions/workflows`, `/actions/runs/{id}` | `/pipelines` (virtual/pipeline mapping) | `NotSupported` unless instance exposes Actions endpoints |

*(Note on GitLab languages: GitLab returns percentages (`f64`), whereas GitHub/Gitea return byte
counts (`u64`). Model `get_languages()` explicitly or document/type clearly — e.g.
`LanguageStats` with `unit: Bytes | Percent` or `HashMap<String, f64>` so we don't silently lie
about units!)*

---

## 8. Language Bindings & CLI

### `githarbor-py` (Python — PyO3, Async-Only)

- Extension module `_githarbor_rs` + thin `githarbor_rs` (or `githarbor`) Python wrapper with
  hand-checked `.pyi` stubs and `py.typed`.
- **Async-only** (matches `docler-py`): `repo = await githarbor.open("https://github.com/...")`
  (or sync `open()` returning an async `Repository` handle whose methods are `async def`).
- All model types exposed as lightweight `#[pyclass(frozen, get_all)]` with `__repr__`, `__eq__`,
  and `.to_dict()` — **zero Pydantic import** on startup.
- Dedicated exception hierarchy (`GitHarborError`, `NotFoundError`, `AuthError`, `RateLimitError`,
  `NotSupportedError`, `ValidationError`, `HeadMovedError` with `expected` and `actual`,
  `PartialReviewError` with what is already written).

### `githarbor-napi` (TypeScript / Bun / Node — `napi-rs`)

- Native `.node` addon exporting `open(urlOrPath, options?)`, `openOwner(url, options?)`,
  `resolveLocalRemote(path, remote?)`, `Repository`, `Owner`.
- Auto-generated `index.d.ts` with idiomatic camelCase TypeScript interfaces (`PullRequest`,
  `Issue`, `Commit`, `Release`, `ListCommitsOptions`, etc.) and `Promise<T>` methods backed by
  Tokio.
- Targets Bun / Node server & CLI runtimes (not browser/WASM).

### `githarbor-cli` (CLI + MCP Server)

- `githarbor` binary using `clap`:
  - `githarbor info <repo>`
  - `githarbor branches|tags|commits|issues|prs|releases <repo> [--json]`
  - `githarbor compare <repo> <base> <head>`
  - `githarbor file <repo> <path> [--ref ...]`
  - `githarbor download <repo> <path> <dest>`
  - `githarbor mcp [--repo <url-or-path>]` — stdio MCP server via `rmcp` (instant startup,
    replaces Python `FastMCP`). It keeps the head commit it last showed per repository and pull
    request (tools, resources and prompts), and merges or approves only that one unless told
    otherwise (`expected_head_sha`, `check_head`). For tools that show files or a diff it is the head
    of those, read before them, so it is never newer than what was shown; an unknown one, or content
    that could not be read, does not count.
- `<repo>` defaults to `.` (automatically resolved via local `.git/config` remote discovery!).
