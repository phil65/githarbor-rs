# `githarbor-rs` — Implementation Plan

Phased milestones for v0.1 (see [SPEC.md](SPEC.md)). Each phase ends green on:
- `mbx fmt --all --check`
- `mbx clippy --workspace --all-targets -- -D warnings`
- `mbx test --workspace`

Order: core models + URL/local-remote resolution + shared HTTP layer first (tested with `wiremock`),
then the three forge providers one by one, then CLI/MCP, then Python (`pyo3`) and TypeScript
(`napi-rs`) bindings.

---

## Phase 0: Workspace Bootstrap

- [x] Initialize git repo, MIT `LICENSE`, `.gitignore`, `AGENTS.md` (with `## Specs` table for
      GitHub REST v3, GitLab REST v4, Gitea/Forgejo REST v1, MCP).
- [x] Create root `Cargo.toml` (`edition = "2024"`, `resolver = "3"`, `rust-version = "1.95"`) with
      workspace members: `crates/githarbor`, `crates/githarbor-cli`, `crates/githarbor-py`,
      `crates/githarbor-napi`.
- [x] Add GitHub Actions CI workflow (fmt, clippy, workspace tests, per-feature compile matrix).

**Exit:** empty workspace builds cleanly under `mbx`.

---

## Phase 1: Core Model, URL Parser, Local Resolver & Shared HTTP Layer

- [x] `error.rs`: `Error` enum (`thiserror`) with `Auth`, `RateLimited`, `NotFound`, `Validation`,
      `NotSupported`, `InvalidUrl`, `LocalGit`, `Diff`, `Http`, `Decode`, `Io`.
- [x] `model.rs`: normalized structs (`RepoInfo`, `User`, `Label`, `Comment`, `Branch`, `Tag`,
      `Commit`, `CompareResult`, `FileEntry`, `FileContent`, `Issue`, `PullRequest`, `Release`,
      `Asset`, `Workflow`, `WorkflowRun`, `RateLimit`, `Capabilities`, `LanguageStats`) + request /
      filter option structs.
- [x] `url.rs`: parse HTTPS & SSH URLs (`github.com`, `gitlab.com` incl. nested subgroups,
      `codeberg.org`, self-hosted with explicit `ForgeKind`), `RepoRef`, `OwnerRef`.
- [x] `local.rs`: zero-dep `.git/config` parser (handles standard repos, `.git` worktree/submodule
      files, `origin` fallback) → `resolve_local_remote(path, remote)`.
- [x] `http.rs`: shared `HttpClient` on `reqwest 0.13` (`rustls`), auth injection, custom-host env
      token guard, retry on `429`/`5xx` honoring `Retry-After`, rate-limit header parsing,
      `Link` + `x-next-page` pagination helper, uniform HTTP status → `Error` mapping.
- [x] `traits.rs` & `repository.rs` / `owner.rs`: internal `ForgeRepository` / `ForgeOwner` traits
      + public `Repository` / `Owner` handles and `open()` / `open_local()` / `open_owner()`.
- [x] Unit + `wiremock` tests for URL parsing, `.git/config` resolution, retries, pagination, and
      error mapping.

**Exit:** core contract and HTTP layer pass all unit and `wiremock` tests.

---

## Phase 2: GitHub Provider (`feature = "github"`)

- [x] Implement `GitHubRepository` & `GitHubOwner` over REST v3 (custom `base_url` supported for
      GHE).
- [x] Cover full API surface: repo info, branches/create/compare, tags, commits/search,
      files/tree/download, issues (filtering out PRs from `/issues`), PRs + comments + review
      comments, releases/assets, languages, contributors, Actions workflows & runs, rate limit,
      owner repos (list/create/delete).
- [x] `wiremock` tests covering info, issue PR filtering, file decoding, and releases.
- [ ] Optional `#[ignore]` live smoke test against a public repo (`phil65/githarbor`).

**Exit:** `--no-default-features --features github` compiles and passes all mock tests.

---

## Phase 3: GitLab Provider (`feature = "gitlab"`)

- [x] Implement `GitLabRepository` & `GitLabOwner` over REST v4 (URL-encoded nested namespaces,
      self-hosted support).
- [x] Map GitLab specifics cleanly: MRs ↔ `PullRequest`, discussions ↔ review comments,
      pipelines ↔ `Workflow` / `WorkflowRun`, `x-next-page` pagination, percentage language stats,
      users/groups ↔ `Owner`.
- [x] `wiremock` tests covering nested subgroups, percentage language stats, and MRs.

**Exit:** `--no-default-features --features gitlab` compiles and passes all mock tests.

---

## Phase 4: Gitea / Forgejo Provider (`feature = "gitea"`)

- [x] Implement `GiteaRepository` & `GiteaOwner` over `/api/v1` (works for Gitea, Forgejo, and
      Codeberg).
- [x] Cover repo info, branches/create/compare, tags, commits (with client-side search),
      files/tree/download, issues (`type=issues`), PRs + comments + reviews, releases/assets,
      languages, contributors, owner repos. Report `workflows: false` in `Capabilities`.
- [x] `wiremock` tests covering Codeberg info, languages, compare, and `NotSupported` workflows.

**Exit:** `--no-default-features --features gitea` compiles and passes all mock tests.

---

## Phase 5: Cross-Forge Unified Diff → PR (`feature = "diff"`)

- [x] Pure-Rust unified diff parser & in-memory hunk applier (create/modify/delete files, clear
      context-mismatch errors).
- [x] Wire internal `upsert_file` / `delete_file` hooks on GitHub, GitLab, and Gitea so
      `create_pull_request_from_diff` works uniformly across all three forges.
- [x] Unit tests for diff application + `wiremock` end-to-end PR-from-diff test.

**Exit:** `create_pull_request_from_diff` tested end-to-end.

---

## Phase 6: CLI & MCP Server (`crates/githarbor-cli`)

- [x] `clap` CLI: `info`, `branches`, `tags`, `commits`, `compare`, `issues`, `prs`, `releases`,
      `languages`, `file`, `tree`, `download`, `rate-limit` — defaulting `<repo>` to `.` via local
      remote resolution, with human-readable and `--json` output.
- [x] `githarbor mcp [--repo <url-or-path>]` stdio MCP server using `rmcp 3` + `schemars`.
- [x] CLI mock test verifying parsing and `--json` execution.

**Exit:** `githarbor` binary compiles cleanly and passes tests.

---

## Phase 7: Python Bindings (`crates/githarbor-py`)

- [x] PyO3 (`abi3-py314`) + `pyo3-async-runtimes` async-only bindings wrapping `Repository`,
      `Owner`, `open()`, `open_local()`, `open_owner()`, `resolve_local_remote()`.
- [x] Lightweight `#[pyclass(frozen, get_all)]` model wrappers + exception hierarchy (zero
      Pydantic dependency).
- [x] Complete `.pyi` type stubs + `py.typed` + `pyproject.toml` (`maturin`).
- [x] `pytest` async test suite + import-time benchmark verified at **0.84 ms** (`< 1 ms`).

**Exit:** `uv sync && uv run pytest -q` green; `import githarbor_rs` < 1 ms.

---

## Phase 8: TypeScript / Bun Bindings (`crates/githarbor-napi`)

- [x] `napi-rs` crate exposing async `open`, `openLocal`, `openOwner`, `resolveLocalRemote`,
      `Repository`, `Owner`, and camelCase object types.
- [x] Auto-generated `index.d.ts` + `index.js` + `package.json` configured for Bun / Node.
- [x] `bun test` suite running against a local mock HTTP server (`Bun.serve`).

**Exit:** `bun run build && bun test` green.

---

## Phase 9: Review Loop, Mutations, Statuses, Auto-Detection & ETag Cache

- [x] Core models & trait extensions: `CommitStatus` / `StatusCheck`, `UpdateIssue`,
      `UpdatePullRequest`, `MergePullRequest` (`MergeMethod`), `SubmitReview` (`ReviewEvent`),
      `CreateRelease`, plus raw `request_json` escape hatch.
- [x] Read/write operations across GitHub, GitLab, and Gitea/Forgejo:
      `list_issue_comments`, `list_pr_comments`, `list_pr_files`, `get_pr_diff`, `update_issue`,
      `update_pull_request`, `merge_pull_request`, `submit_pr_review`, `get_commit_status`,
      `create_release`, `request_json`.
- [x] Zero-config ergonomics: known OSS hosts (`salsa.debian.org`, `invent.kde.org`,
      `projects.blender.org`, `git.lix.systems`), `FORGEJO_TOKEN` fallback, async `detect_forge` /
      `open_auto` self-hosted probe, and bounded in-memory ETag (`304 Not Modified`) cache in
      `HttpClient`.
- [x] Wire into `githarbor-cli` + MCP server, `githarbor-py` (+ `.pyi`), and `githarbor-napi` (+
      `index.d.ts`).
- [x] Add `#[ignore]` live smoke tests (`crates/githarbor/tests/live_forges.rs`) against public
      repos on GitHub, GitLab, Codeberg, and Blender and verify real API responses.

**Exit:** all unit, wiremock, pytest, bun, and live smoke tests green.

---

## Later (v0.2+)

- [x] Optional `feature = "local"` (`gix` / gitoxide) workspace augmentation: `open_workspace(".")`
      pairing local branch / working-tree diff with remote `Repository` (`current_pr()`,
      `current_status()`, `create_pr_from_current_branch(...)`, `create_pr_from_local_diff(...)`),
      exposed across Rust, CLI/MCP, Python (`pyo3`), and TypeScript/Bun (`napi-rs`).
- [x] Host-scoped CLI credential discovery (`gh` / `glab` / `tea` auth configs, strictly keyed by
      hostname).
- [x] Release asset upload (`upload_release_asset`) and code/issue search (`search_code`,
      `search_issues`).
- [x] Release automation: maturin wheels (PyPI), napi-rs prebuilt binaries (npm), standalone CLI
      binaries (GitHub Releases).

---

## v0.3: CI / Workflow Debugging Loop & Labels / Milestones CRUD

- [x] Core models & trait methods (`WorkflowStep`, `WorkflowJob`, `ListWorkflowRunsOpts`,
      `DispatchWorkflow`, `CreateLabel`, `Milestone`, `CreateMilestone`):
      `list_workflow_runs`, `list_workflow_jobs`, `get_job_logs`, `dispatch_workflow`,
      `rerun_workflow_run`, `cancel_workflow_run`, `list_labels`, `create_label`, `delete_label`,
      `list_milestones`, `create_milestone`.
- [x] Implemented across GitHub (REST v3 Actions / labels / milestones), GitLab (REST v4 pipelines /
      jobs / traces / labels / milestones), and Gitea / Forgejo (labels & milestones CRUD;
      `NotSupported` for workflows).
- [x] Exposed uniformly across `githarbor-cli` + MCP server (`rmcp`), `githarbor-py` (+ `.pyi`
      stubs), and `githarbor-napi` (+ generated `index.d.ts`).
- [x] Issue & pull/merge request emoji reactions (`Reaction`, `list_issue_reactions`,
      `add_issue_reaction`, `remove_issue_reaction`, `list_pr_reactions`, `add_pr_reaction`,
      `remove_pr_reaction`) across GitHub, GitLab (Award Emoji with canonical `+1`/`-1`/`laugh`/
      `hooray` normalization), and Gitea/Forgejo, plus CLI (`reactions`/`react`/`unreact`), MCP,
      Python, and TypeScript/Bun.

---

## v0.4: Comment & Review Thread Lifecycle, CLI Parity, Check Runs & CI Artifacts

- [x] Comment edit/delete & comment reactions (`update_issue_comment`, `delete_issue_comment`,
      `update_pr_comment`, `delete_pr_comment`, `list_comment_reactions`, `add_comment_reaction`,
      `remove_comment_reaction`) across GitHub, GitLab, and Gitea/Forgejo.
- [x] PR review threads (`ReviewThread`, `list_pr_review_threads`, `reply_pr_review_thread`,
      `resolve_pr_review_thread`) via GitHub GraphQL, GitLab Discussions API, and Gitea reviews.
- [x] GitHub Check Runs merged into `get_commit_status` alongside legacy commit statuses.
- [x] Workflow / pipeline artifacts (`WorkflowArtifact`, `list_workflow_artifacts`,
      `download_workflow_artifact`, `download_workflow_artifact_to`) across GitHub Actions and
      GitLab Pipelines.
- [x] CLI parity & ergonomics: `create-release`, `create-issue`, `update-issue`, `create-pr`,
      `update-pr`, `review-pr`, `comment` / `edit-comment` / `delete-comment`,
      `comment-reactions` / `react-comment` / `unreact-comment`, `pr-threads` / `reply-thread` /
      `resolve-thread`, `workflow-artifacts` / `download-artifact`, `watch-run` (polling until
      terminal state), and shell `completions`.
- [x] Exposed uniformly across `githarbor-cli` + MCP server (`rmcp`), `githarbor-py` (+ `.pyi`),
      and `githarbor-napi` (+ `index.d.ts`).
