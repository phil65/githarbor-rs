# `githarbor-rs`

Unified async Rust client for **GitHub**, **GitLab**, **Gitea / Forgejo / Codeberg**, and, as optional
features, **Gitly**, **GitCafe**, **Azure DevOps**, **Bitbucket Cloud**, **Cursor Origin**, and
**TanStack Source**. With native bindings for **Python** (`pyo3`, async-only) and
**TypeScript / Bun / Node** (`napi-rs`), plus a single-binary **CLI & MCP server** (all with every
forge built in).

Documentation: <https://phil65.github.io/githarbor-rs/> · Rust API: <https://docs.rs/githarbor>

## Highlights

<!-- --8<-- [start:highlights] -->

- **One shared core** across Rust (`githarbor`), Python (`githarbor-rs`), TypeScript/Bun
  (`githarbor-rs`), and CLI/MCP (`githarbor-cli`).
- **Thin `reqwest` (`rustls`) + `serde` clients** — no heavy vendor SDKs, no Pydantic schema bloat.
  Python `import githarbor_rs` loads in **< 1 ms** (vs. ~600 ms with eager Python forge SDKs).
- **Zero-config authentication**: resolves explicit tokens first, then default-host environment
  variables (`GITHUB_TOKEN`/`GH_TOKEN`, `GITLAB_TOKEN`, `CODEBERG_TOKEN`/`FORGEJO_TOKEN`/`GITEA_TOKEN`,
  `GITCAFE_TOKEN`/`CAFE_TOKEN` for `git.cafe`, `AZURE_DEVOPS_EXT_PAT` for `dev.azure.com`, `CURSOR_AUTH_TOKEN` for
  `origin.cursor.com`, `SRC_TOKEN` for `source.tanstack.com`,
  `BITBUCKET_TOKEN` or `BITBUCKET_EMAIL` + `BITBUCKET_API_TOKEN` for `bitbucket.org`),
  then **host-scoped CLI credentials** from `gh` (`hosts.yml`, or `gh auth token` for keyring logins), `glab` (`config.yml`), `tea`
  (`config.yml`), and `src` (`hosts.json`)—strictly keyed by destination host so tokens never leak across hosts.
- **Self-hosted & subgroup first-class**: GitHub Enterprise, self-hosted GitLab (including nested
  subgroups `org/team/repo`), Codeberg, and self-hosted Gitea/Forgejo—with `open_auto()` probing
  unknown hosts automatically and an in-memory ETag (`304 Not Modified`) cache.
- **Pure-Rust (`gix`) local workspace augmentation**: `open_workspace(".")` pairs a local checkout's
  branch, status, and unified diff directly with its remote forge (`current_pr`, `current_status`,
  `create_pr_from_current_branch`, `create_pr_from_local_diff`).
- **Agent-native composite views**: single-call, concurrently fanned-out, token-budgeted snapshots
  (`pr_context`, `ci_triage`, `workspace.brief`) that join PR metadata, Check Runs, unresolved
  review threads, trimmed diffs, and error-centered CI failure excerpts with annotations and failed
  test names in one round-trip with graceful per-forge degradation.
- **Full repository, CI & release workflow**: issues, PR reviews/diffs/merges, review threads,
  comment lifecycle & emoji reactions, labels & milestones CRUD, CI/workflow debugging loop
  (`list_workflow_runs`, `list_workflow_jobs`, `get_job_logs`, `list_job_annotations`, `watch-run`,
  workflow artifacts, `dispatch_workflow`, `rerun_workflow_run`, `cancel_workflow_run`), commit
  statuses,
  repository-scoped `search_issues` / `search_code`, `create_release`, `upload_release_asset`,
  cross-forge `create_pull_request_from_diff`, multi-file `commit_files`, and a raw `request_json` escape hatch.

<!-- --8<-- [end:highlights] -->

## Installation

- **Python** (CPython >= 3.14, prebuilt `abi3` wheels):
  ```bash
  uv add githarbor-rs
  # or: pip install githarbor-rs
  ```
- **TypeScript / Bun / Node** (prebuilt N-API binaries):
  ```bash
  bun add githarbor-rs
  # or: npm install githarbor-rs
  ```
- **CLI & MCP server**: download a prebuilt binary from
  [GitHub Releases](https://github.com/phil65/githarbor-rs/releases), or install from crates.io with
  `cargo install githarbor-cli`.
- **Rust**:
  ```toml
  [dependencies]
  githarbor = "0.11" # optional features: "gitly", "gitcafe", "azure_devops", "cursor_origin", "tanstack_source", "bitbucket", "local", "schema"
  ```

## Forges

<!-- --8<-- [start:forges] -->

| Forge | Cargo feature | Live tests |
|---|---|---|
| GitHub, GitLab, Gitea / Forgejo / Codeberg | `github`, `gitlab`, `gitea` (default) | reads of public repositories |
| Gitly | `gitly` | none |
| GitCafe | `gitcafe` | reads of public repositories |
| Azure DevOps | `azure_devops` | reads of public projects |
| Bitbucket Cloud | `bitbucket` | reads of public repositories |
| TanStack Source (beta) | `tanstack_source` | reads of public repositories |
| Cursor Origin (beta) | `cursor_origin` | error answers only, as everything needs a login |

Everything else is tested against a mock server. For Azure DevOps, Bitbucket Cloud, TanStack Source, and
Cursor Origin that is all there is: their **writes** (creating, commenting, reviewing, merging, ...) and
whatever needs a login follow the API documentation and have never run against the real service. Try
them on a test repository first, and please report what does not work.

<!-- --8<-- [end:forges] -->

## Workspace layout

| Crate | Purpose |
|---|---|
| `crates/githarbor` | Core async Rust library (`github`, `gitlab`, `gitea`, `gitly`, `gitcafe`, `azure_devops`, `cursor_origin`, `tanstack_source`, `bitbucket`, `diff`, `local`, `schema` features) |
| `crates/githarbor-cli` | `githarbor` CLI (`--json`) + stdio MCP server (`githarbor mcp` via `rmcp`) |
| `crates/githarbor-py` | Async-only PyO3 Python bindings (`_githarbor_rs` + `.pyi` stubs, Python >= 3.14) |
| `crates/githarbor-napi` | `napi-rs` native bindings for Bun / Node with auto-generated `index.d.ts` |

## Quickstart

### Rust

<!-- --8<-- [start:rust] -->

```rust
use githarbor::{ClientOptions, SearchCodeOpts, SearchIssuesOpts, open_auto, open_workspace};

#[tokio::main]
async fn main() -> githarbor::Result<()> {
    let repo = open_auto("https://github.com/phil65/githarbor-rs", ClientOptions::default()).await?;
    let info = repo.get_info().await?;
    let issues = repo.search_issues("Gitly", &SearchIssuesOpts::default()).await?;
    let hits = repo.search_code("resolve_token", &SearchCodeOpts::default()).await?;
    println!("{} ({} stars, {} issue hits, {} code hits)", info.full_name, info.stars, issues.len(), hits.len());

    // Upload a binary asset to an existing release:
    // repo.upload_release_asset_file("v0.2.0", "dist/app.tar.gz", None, None, None).await?;

    // Pair the current local checkout with its remote forge (requires `local` feature):
    // let ws = open_workspace(".", None, ClientOptions::default())?;
    // let brief = ws.brief(&githarbor::WorkspaceBriefOpts::default()).await?;
    // println!("{:?}", brief.pr);
    Ok(())
}
```

<!-- --8<-- [end:rust] -->

### Python (async-only)

<!-- --8<-- [start:python] -->

```python
import asyncio
import githarbor_rs

async def main() -> None:
    repo = await githarbor_rs.open_auto("https://github.com/phil65/githarbor-rs")
    info = await repo.get_info()
    issues = await repo.search_issues("Gitly")
    code = await repo.search_code("resolve_token", extension="rs")
    print(info.full_name, info.stars, len(issues), len(code))

    # Local checkout paired with its remote forge (via pure-Rust gix):
    ws = githarbor_rs.open_workspace(".")
    brief = await ws.brief()  # local status + open PR + CI status + unresolved threads + CI triage
    print(brief.status, brief.pr, brief.ci_triage)

asyncio.run(main())
```

<!-- --8<-- [end:python] -->

### TypeScript / Bun

<!-- --8<-- [start:typescript] -->

```ts
import { openAuto, openWorkspace } from "githarbor-rs";

const repo = await openAuto("https://github.com/phil65/githarbor-rs");
const info = await repo.getInfo();
const issues = await repo.searchIssues("Gitly");
const code = await repo.searchCode("resolve_token", { extension: "rs" });
console.log(info.fullName, info.stars, issues.length, code.length);

const ws = openWorkspace(".");
const brief = await ws.brief(); // local status + open PR + CI status + unresolved threads + CI triage
console.log(brief.status, brief.pr, brief.ciTriage);
```

<!-- --8<-- [end:typescript] -->

### CLI & MCP server

<!-- --8<-- [start:cli] -->

```bash
githarbor info                                   # resolves `.` from .git/config
githarbor issues https://github.com/phil65/githarbor-rs --json
githarbor search-issues "Gitly" --repo .
githarbor search-code "resolve_token" --ext rs --repo .
githarbor upload-asset v0.2.0 dist/app.tar.gz --repo .
githarbor brief                                  # single-call workspace orientation + failing CI triage
githarbor pr-context 42                          # PR metadata + CI + unresolved threads + trimmed diff
githarbor ci-triage                              # failing jobs + annotations + failed tests + error excerpts
githarbor workflow-runs --status completed --limit 5
githarbor watch-run                              # poll latest workflow run until completion
githarbor workflow-jobs <run-id> && githarbor job-logs <job-id>
githarbor job-annotations <job-id>               # check-run annotations for a job (GitHub)
githarbor pr-threads 42 --unresolved-only        # inspect & resolve PR review threads
githarbor labels && githarbor milestones
githarbor completions zsh > _githarbor           # bash | zsh | fish | elvish | powershell
githarbor ws-status                              # local gix status + remote info
githarbor current-pr                             # find open PR for current branch
githarbor mcp --repo .                           # stdio MCP server (tools + resources + prompts)
githarbor mcp --toolset review --read-only       # scope exposed MCP tools (full|core|ci|review|workspace)
```

Pass `--no-cli-credentials` (or `cli_credentials=False` / `cliCredentials: false`) to opt out of
automatic `gh`/`glab`/`tea`/`src` config token discovery.

<!-- --8<-- [end:cli] -->

MCP Registry name: `mcp-name: io.github.phil65/githarbor`

### Merging and reviewing only what was read

<!-- --8<-- [start:merging] -->

Between reading a pull request and merging it, somebody can push. `expected_head_sha` on
`merge_pull_request` and `submit_pr_review` names the head commit that was read (`PullRequest.head_sha`,
in full or at least 7 characters). When the head is another commit, nothing is written and the call fails
with `Error::HeadMoved` (Python `HeadMovedError`, TypeScript `code: "Cancelled"`, CLI
`--expected-head-sha` with exit code 3), which names the new head.

```bash
githarbor merge-pr 42 --expected-head-sha 9a41f0c3
```

Over **MCP** the check is on by default: the server remembers the head it last showed for each pull
request (`get_pull_request`, `get_pr_context`, `get_pr_diff`, `list_pr_files`, `workspace_current_pr`,
`get_workspace_brief`, and the resources and prompts with a pull request) and merges or approves only that
one. An agent that never looked at the pull request is refused until it reads it, passes
`expected_head_sha`, or passes `check_head: false`. Comments and change requests are checked when they have
line comments, a SHA is passed, or with `check_head: true`.

Reading the files, the diff, or a context counts only when they could be read and the forge says which head
they are of; `get_pull_request` always counts, as it names the head.

Right after a push, GitLab, Gitea and Forgejo may have a new branch but still the old diff.
`get_pr_diff_head_sha` is the head of the diff, or nothing when the forge does not tell (Gitea and Forgejo
want the right to read the code for it). `get_pull_request` reports that head too, and the tip of the branch
when it is not known. `PullRequest.head_sha` from a list, `create_pull_request` or `update_pull_request` can
be ahead of the diff. `get_pr_head_sha` is always the tip of the branch, and `pr_context` has
`diff_head_sha` for what it shows.

Where the forge compares the head itself, a push cannot slip in. Elsewhere githarbor reads the head right
before the write, and a push within that moment (one or two requests) goes unnoticed:

| Forge | Merge | Review |
|---|---|---|
| GitHub | checked by the forge | read before; the review names the commit |
| GitLab | checked by the forge | approval: checked by the forge; notes: read before |
| Gitea / Forgejo | checked by the forge | read before; the review names the commit |
| GitCafe | checked by the forge | checked by the forge |
| Azure DevOps | checked by the forge | read before; from a fork, only a push that Azure DevOps has noticed |
| Cursor Origin | checked by the forge | filed on exactly the version that was read |
| TanStack Source | checked by the forge | read before; with line comments checked by the forge |
| Bitbucket Cloud | read before | read before |
| Gitly | no merges | `NotSupported`: it reports no head commit |

<!-- --8<-- [end:merging] -->

### Commits without a checkout

<!-- --8<-- [start:commits] -->

`commit_files` writes and deletes several files of a branch in one commit, through the API of the forge. All
of it happens or nothing. `expected_head_sha` is the commit that was read; when the branch has moved on, the
call fails with `Error::HeadMoved` (Python `HeadMovedError`, TypeScript `code: "Cancelled"`).

```python
head = (await repo.get_branch("main")).sha
commit = await repo.commit_files(
    "main", head, "Sync notes",
    write={"notes/a.md": "# A\n", "logo.png": Path("logo.png").read_bytes()},
    delete=["notes/old.md"],
)
```

```typescript
const head = (await repo.getBranch("main")).sha;
const commit = await repo.commitFiles({
  branch: "main", expectedHeadSha: head, message: "Sync notes",
  write: { "notes/a.md": "# A\n", "logo.png": await readFile("logo.png") },
  delete: ["notes/old.md"],
});
```

| Forge | A push during the call |
|---|---|
| GitHub | always refused |
| GitLab, Gitea / Forgejo | refused when it changed one of the files; a push to other files stays, and the new commit goes on top (`parents` tells) |
| Others | `NotSupported` |

Deleting a file that is not there is an error, and so is a file where the branch has a directory. When the
answer is lost (a timeout, for example), the commit may be there: read the branch before you try again.

<!-- --8<-- [end:commits] -->

### Reviews with line comments

<!-- --8<-- [start:reviews] -->

`submit_pr_review` takes comments on lines of the diff and posts them together with the verdict. `line`
counts in the new file; with `"side": "old"` (removed lines) in the old one; `start_line` makes it a range.

```bash
githarbor review-pr 42 request_changes --body "Two things" --expected-head-sha 9a41f0c3 --comments - <<'JSON'
[{"path": "src/a.rs", "line": 12, "body": "Off by one?"},
 {"path": "src/a.rs", "start_line": 20, "line": 24, "side": "old", "body": "Why is this gone?"}]
JSON
```

The comments are about the expected head, or else the current one. A forge that cannot express one of them
answers `NotSupported`, and nothing is written; no comment moves to another line. Over MCP, a review has at
most 50 line comments.

| Forge | Published | Ranges | Old side | At most |
|---|---|---|---|---|
| GitHub | at once | yes | yes | |
| GitLab | at once, from draft notes | yes | yes | |
| Gitea | at once | no | yes | |
| Forgejo | at once | since 16.0 | yes | |
| GitCafe | at once, from a review draft | yes | yes | 100 |
| Cursor Origin | at once | yes | yes | 50 |
| TanStack Source | at once | yes | yes | 100 |
| Azure DevOps | one by one, the vote last | yes | yes | |
| Bitbucket Cloud | one by one, the vote last | yes | yes | |
| Gitly | no line comments | | | |

When a review is there only in part, the error is `Error::PartialReview` (Python `PartialReviewError`): the
ids of the comments that were posted and of those that stay as drafts, how many it does not know about
(after a timeout, for example), and whether the text and the verdict are there. Send only the rest again.
GitHub, Cursor Origin and TanStack Source take the whole review in one request: without an answer, the error
is the one of the connection, and the review may be there.
That includes a push between the comments and the vote on Azure DevOps and Bitbucket, where no vote is cast
then. Drafts are deleted after a failure. On GitLab the approval comes before the drafts are published, so a
refused approval leaves nothing behind, and after publishing githarbor checks that no draft was left.

Comments that you have pending on the same pull request are published along on Gitea, Forgejo and TanStack
Source. With an unfinished review of yours, Cursor Origin and GitCafe refuse another one, and on GitLab
before 19.7 githarbor does, as it would publish your drafts too.

<!-- --8<-- [end:reviews] -->

### Events

<!-- --8<-- [start:events] -->

`poll_events` (`pollEvents` in TypeScript) tells what happened in a repository since the last call:

| Kind | When |
|---|---|
| `pull_request.opened` | |
| `pull_request.updated` | any other change: a push, a comment, a review, a label, reopening |
| `pull_request.merged` | |
| `pull_request.closed` | closed without a merge |
| `workflow_run.completed` | a CI run ended, whatever the outcome |
| `issue.commented` | a new comment on an issue |
| `pull_request.commented` | a new comment on a pull request, on GitHub and GitLab also on its diff |
| `pull_request.reviewed` | a review was submitted, see `review.state`; not on GitLab |
| `release.published` | |
| `branch.pushed` | a push, a merge or a new branch; not on Gitea / Forgejo |

On GitHub the comment kinds read both the conversation and the diff comments, so a fine-grained token needs
read access to issues and to pull requests, also for `issue.commented` alone.

It works on GitHub, GitLab and Gitea / Forgejo. `event_kinds` is the list for a repository, empty on
other forges. Without `kinds`, a poll has the first five. The others have to be named, as each asks the
forge for more.

```python
page = await repo.poll_events(["workflow_run.completed", "pull_request.merged"])
while True:
    for event in page.events:
        if event.workflow_run and event.workflow_run.conclusion == "failure":
            print("CI failed:", event.workflow_run.url)
    if not page.has_more:
        await asyncio.sleep(page.next_poll_secs)
    page = await repo.poll_events(
        ["workflow_run.completed", "pull_request.merged"], cursor=page.cursor
    )
```

- The first page, without a cursor, has no events: it is the point to start from.
- Nothing is stored in the library. Keep the `cursor` to go on after a restart, for the same
  repository. After an error, use the same cursor again.
- An event can come twice, always with the same `id`. Skip the ids you have handled. On GitLab, a
  retried pipeline that ends the same way again has the same `id` too.
- `limit` (default 100) loses nothing: with `has_more`, the next page has the rest.
- `truncated` means that more changed than one call reads (300 items of a list), so older events are
  missing.
- On GitHub, a run older than the last 50 that is started again is found while it is queued or running. If
  all of that happens between two calls, it is missed.
- `pull_request` and `workflow_run` are as they are now, not as they were at the time of the event.
  The other kinds have a `comment`, `review`, `release` or `push`, and `number` is the issue or pull
  request.
- A comment or review also changes the pull request, so with `pull_request.updated` there are two events
  for it. On GitHub, comments on the diff belong to a review: there is one event for each and one for
  the review. On Gitea / Forgejo they only come as the review.
- One push to more than three branches or tags on GitLab is one event without a `branch`: the forge
  does not say which.
- When nothing changed, GitHub answers from the ETag cache, which does not count against the rate limit.

<!-- --8<-- [end:events] -->

### GitCafe (`gitcafe` feature)

<!-- --8<-- [start:gitcafe] -->

`https://git.cafe/<owner>/<repo>` URLs (also `.../pull/<n>`, `.../issues/<n>`, SSH remotes) open
the GitCafe provider when the `gitcafe` feature is enabled (it is part of `all`, so the CLI and the
Python / Bun bindings include it). Tokens come from `GITCAFE_TOKEN` or `CAFE_TOKEN` (default host
only) or an explicit token; the `cafe` CLI's credential store is not read. GitCafe runs branch
creation, file commits (server-side changesets), merges and repository creation as asynchronous
jobs: githarbor polls them (bounded, 60 s) and returns the final result. File commits need an
author, taken (like the `cafe` CLI) from `GIT_AUTHOR_NAME` / `GIT_AUTHOR_EMAIL` or else git config
`user.name` / `user.email`; without one they fail with a validation error. A GitHub Actions
run that waits for an approval has no check on GitCafe; githarbor lists it in the commit status, as
pending. Files whose changes GitCafe leaves out have no `patch`, and the diff of the pull request says
so. Languages, contributors, workflow definitions, per-path commit history and custom merge commit
messages are not available in the GitCafe API and return `NotSupported`; so do workflow artifacts,
which githarbor does not support here yet.

<!-- --8<-- [end:gitcafe] -->

### Azure DevOps (`azure_devops` feature)

<!-- --8<-- [start:azure-devops] -->

A repository is `organization/project/repository`, so the owner is `organization/project` and the
name is the repository. These URL forms open the provider (project and repository names are decoded,
so `My%20Project` is `My Project`):

- `https://dev.azure.com/{org}/{project}/_git/{repo}` (also with `{org}@`, `/pullrequest/{n}`, ...)
- `https://dev.azure.com/{org}/_git/{repo}`, when the project is named like the repository
- `git@ssh.dev.azure.com:v3/{org}/{project}/{repo}`
- `https://{org}.visualstudio.com/[DefaultCollection/]{project}/_git/{repo}`

An Azure DevOps Server (2022.1 or newer) needs `--forge azure-devops` / `ClientOptions::with_forge`.
The token is a personal access token or a Microsoft Entra access token, passed explicitly or as
`AZURE_DEVOPS_EXT_PAT` (Azure DevOps Services only). Azure DevOps treats an invalid token on a
public project like no token at all; where a sign-in is needed, githarbor returns an authentication
error.

- **Issues are work items.** They belong to the project, so all its repositories share them, and
  with them the labels (tags) and milestones (iterations). An item is closed when the category of
  its state is *Completed* or *Removed*. New issues become the type "Issue", or else "Bug", "Task",
  "User Story" or "Product Backlog Item". Bodies are returned as stored, HTML or Markdown, and
  always written as Markdown, which Azure DevOps cannot turn back into HTML.
- **Pull requests**: comment ids are `thread:comment`. Every comment on the pull request starts a
  thread that can be resolved, so `list_pr_review_threads` also returns those without a file. A
  review is a vote (request changes: "wait for author"). Merging waits until Azure DevOps has
  completed the pull request (up to 60 s).
- **Diffs** are built from the file contents, as there is no endpoint for them; file modes are not
  reported, so new and deleted files appear as `100644`.
- **Commit status** combines the statuses of the commit with the build and status policies and the
  statuses of open pull requests with that head. If those cannot be read, the result is `unknown`;
  right after a push it is `pending` until Azure DevOps has processed the commit.
- **Pipelines** are the ones that build this repository. Job and artifact ids start with the run id
  (`run:job`). Only the failed jobs of a run can be run again.
- Code search needs the Code Search extension and runs on `almsearch.dev.azure.com`, the only other
  API host that gets the token (besides `*.artifacts.visualstudio.com` for artifact downloads).
- Commit lists do not contain parents, only `get_commit` does.

Releases, contributors, commit search, creating labels, reactions other than on comments and
repository descriptions are not available and return `NotSupported`.

<!-- --8<-- [end:azure-devops] -->

### Cursor Origin (`cursor_origin` feature)

<!-- --8<-- [start:cursor-origin] -->

Git remotes (`https://origin.cursor.com/<owner>/<repo>.git`, SSH, and the older `/git/<owner>/...`
form) and web pages (`https://cursor.com/codebase/<owner>/<repo>`, also `.../pull/<n>`) open the
Cursor Origin provider when the `cursor_origin` feature is enabled (part of `all`). Other
`cursor.com` pages are not treated as repositories.

The API has no anonymous access. It takes a short-lived Bearer token: the access token of the
`origin` CLI, or an Origin App installation token (`oit_...`, at most 15 minutes). Pass one
explicitly or in `CURSOR_AUTH_TOKEN` (default host only):

```bash
origin auth login
CURSOR_AUTH_TOKEN="$(origin auth token)" githarbor pr-context 17
```

A Cursor API key (`CURSOR_API_KEY`) is not such a token; only the `origin` CLI can exchange it.
githarbor does not read that variable and does not run the CLI.

Repositories mirrored from GitHub keep their pull requests and CI on GitHub. Their code is readable
here; pull request, check and write methods return `NotSupported` and say so. (Origin shows the
mirror state only to tokens with `repository:mirror:read`; without it you get its plain 403 / 404.)

Merges name the head commit they were asked for, and refuse a pull request stacked on another open
one, since Origin would merge both. Rebase merges, custom merge messages, issues, releases,
workflow runs, milestones, languages, contributors, reactions on a pull request itself (comments
have them), public repositories and repository descriptions do not exist there and return `NotSupported`.

<!-- --8<-- [end:cursor-origin] -->

### TanStack Source (`tanstack_source` feature)

<!-- --8<-- [start:tanstack-source] -->

`https://source.tanstack.com/@<owner>/<repo>` URLs (with or without the `@`, also `.../pull/<n>`,
`.../issues/<n>`) open the TanStack Source provider when the `tanstack_source` feature is enabled
(it is part of `all`). Public repositories need no token; otherwise it comes from `SRC_TOKEN`
(default host only, and only if `SRC_HOST` is unset or names that host), the login of the `src` CLI
or an explicit token. The API is in beta, so unknown and missing fields are tolerated. Good to know:

- Issue and pull request lists come without the description (`body` is empty), because the forge
  leaves it out; `get_issue` / `get_pull_request` have it.
- A public repository can have private pull requests and issues. Who may read them gets them in the
  same lists, marked by `visibility`: check it before you publish such a list. A private pull
  request names its companion repository as `head_repo` (single read only). `create_pull_request`
  always opens a public one. A merge makes a private one public if the repository is set to do so
  (off by default).
- A pull request whose new base is the head branch of another open one joins its stack: the forge
  merges that head into it at once.
- A commit's status has its check runs, the checks synced from GitHub, and every CI run on it that
  is not green, so a run that waits for an approval counts as pending.
- `create_issue` returns the issue without those labels or assignees that the forge refused, as on
  GitHub: check the result if they matter.
- The id of a CI job is `<run id>/<job key>`.
- `stars` and `open_issues_count` are always 0, `forks` is 0 in lists: the API does not tell.

Languages, contributors and branch comparison are not available in the API and return `NotSupported`.

<!-- --8<-- [end:tanstack-source] -->

### Bitbucket Cloud (`bitbucket` feature)

<!-- --8<-- [start:bitbucket] -->

`https://bitbucket.org/<workspace>/<repo>` URLs (also `.../pull-requests/<n>` and SSH remotes) open
the Bitbucket provider when the `bitbucket` feature is enabled (it is part of `all`). Self-hosted
Bitbucket Data Center / Server has a different API and is refused.

| Token | How to pass it |
|---|---|
| Repository, project or workspace access token | `BITBUCKET_TOKEN` (or `BITBUCKET_ACCESS_TOKEN`), or an explicit token |
| Atlassian API token as Basic auth | `BITBUCKET_EMAIL` + `BITBUCKET_API_TOKEN`, or the explicit token `email:token` |
| Atlassian API token as Bearer auth | `BITBUCKET_API_TOKEN` alone, or an explicit token |

As for every forge, the variables are only used for the default host. Without a token Bitbucket
allows 60 requests per hour.

- **Pipelines**: a run id is the pipeline UUID (build numbers work too), a job is a step.
  `workflow_id` on a run names the definition it ran (`default`, `branches:main`, `custom:deploy`)
  and works as a filter and in `dispatch_workflow`. Step logs need a token.
- **Pull requests**: `head_branch` also takes `workspace:branch` or `workspace/repo:branch`. "Closed"
  means declined, superseded or merged; a declined pull request cannot be reopened. A merge that goes
  to a merge queue is reported as an error saying so, because it is not merged yet.
- **User names** are nicknames: not unique, and not usable in URLs.
- **`NotSupported`**: issues, labels and milestones (Bitbucket removed its issue tracker in August
  2026), reactions, releases, contributors, language breakdown, and pipeline definitions, reruns and
  artifacts. Repository downloads and pull request tasks are reachable with `request_json`.

<!-- --8<-- [end:bitbucket] -->

## Development

```bash
# Rust workspace
mbx fmt --all --check
mbx clippy --workspace --all-targets -- -D warnings
mbx test --workspace

# Live public forge smoke tests (GitHub, GitLab, Codeberg, Blender; GitCafe, Azure DevOps,
# TanStack Source and Bitbucket with their features; Cursor Origin only its anonymous error answers)
mbx test -p githarbor --all-features --test live_forges -- --ignored --nocapture

# Python bindings
cd crates/githarbor-py && uv sync && uv run pytest -q

# TypeScript / Bun bindings
cd crates/githarbor-napi && bun install && bun run build && bun run typecheck && bun test
```

See [CHANGELOG.md](CHANGELOG.md), [SPEC.md](SPEC.md), and [PLAN.md](PLAN.md) for release notes,
architecture, and roadmap details.
