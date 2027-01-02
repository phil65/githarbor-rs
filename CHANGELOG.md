# Changelog

All notable changes to `githarbor-rs` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **Structured CI failure evidence on `FailedJobSummary`**: `annotations` (from the new
  `list_job_annotations` method on GitHub check runs, silently skipped on other forges, dropping
  runner-image notices and generic exit-code lines, capped at 10 per job), `failed_tests` +
  `skipped_failed_tests` (unique names from annotations or the full log across Vitest, Jest,
  pytest, `go test`, `cargo test`, RSpec, `bun test`, `cargo nextest`, and Playwright, capped at
  20 per job), and `runner_failed` (when no step ran or GitHub reports no/lost runner).
- **`CiLogMode` (`error` default, or `tail`) on `CiTriageOpts`**: `error` mode searches the full
  log for the first failed step's last `##[error]` (or GitLab's `ERROR: Job failed`, else tail)
  and keeps up to 50 lines / 8 KiB without timestamps or ANSI codes (`tail` keeps 200 lines /
  16 KiB; explicit limits win in both).
- **`list_job_annotations`** across Rust, CLI (`job-annotations`), MCP (`list_job_annotations`),
  Python, and TypeScript/Bun bindings.
- **`WorkflowStep.started_at` and `WorkflowStep.completed_at`** (populated on GitHub and Azure
  DevOps).

### Changed
- **Breaking**: renamed `FailedJobSummary.log_tail` to `log_excerpt` (`logExcerpt` in TypeScript)
  and changed `CiTriageOpts.max_log_bytes_per_job` / `max_log_lines_per_job` (and
  `WorkspaceBriefOpts`) to `Option<usize>` so mode-specific defaults apply cleanly. Empty lists,
  `false`, and zero omission counts are omitted from serialized triage JSON.
- **Breaking**: `dispatch_workflow` now returns `DispatchedRun { run_id, url }` instead of `()`.
  GitHub sends `return_run_details: true` (accepting both 200 with body and 204); GitLab, Azure
  DevOps, Bitbucket Cloud, and TanStack Source return the created run's ID and URL when present.

## [0.17.1] - 2026-12-29

### Changed
- GitHub `search_code` without a limit reads all pages (up to 10 requests) instead of the first 30 hits. This can use
  up GitHub's small quota for code search quickly.
- GitHub `search_code` on another ref than the default branch is a `NotSupported` error; the ref was ignored.
- GitLab: `closed` pull requests include merged ones.

### Security
- Uploads and other requests that send bytes or forms go only to the origin of the repository's API, or to GitHub's
  own upload host. With a custom GitHub base URL (a proxy) that hands out `uploads.github.com`, asset uploads are refused.

### Fixed
- GitLab, Gitea, Forgejo: `list_workflow_runs` understands the same status names as on GitHub.

## [0.17.0] - 2026-12-27

### Added
- TanStack Source: `list_milestones`, `create_milestone`, and a new base branch in `update_pull_request`.

## [0.16.2] - 2026-12-26

### Security
- **Requests stay in the repository they are made for.** Paths, names and ids with `.` or `..`, and diffs with
  `.git` or empty names in a path, are refused before anything is sent, with a `ValidationError` in Python and
  `"InvalidArg"` in TypeScript. A redirect of a request that writes is only followed to the same endpoint.
- **Searches on GitHub and TanStack Source** leave out results of other repositories.
- **CLI**: control characters in titles, comments, names and files are shown as `\u001b` in a terminal. Logs of
  jobs keep their colours. Nothing changes for pipes and files.

### Fixed
- Gitea, Forgejo: requests that create something in a renamed repository did nothing, some without an error.

## [0.16.1] - 2026-12-26

## [0.16.0] - 2026-12-26

### Added
- TanStack Source: `Issue.milestone`. (#40)
- `CommitStatus` of GitCafe lists workflow runs without a job, for example one that waits for an approval.
  They count as pending, or as failed if they could not start; the commit was green before. (#39)

### Fixed
- `create_repository` created the repository in the caller's own account when the owner was another user, or
  a group or organization that could not be found. It is an error now. (#5)
- `create_pr_from_diff` and `create_pr_from_local_diff` left out pure renames and empty files without a
  message. They are part of the pull request now; binary files, copies, symbolic links, submodules and
  changes of the mode alone are an error. (#7)
- `local_diff` has the mode of new and deleted files, without which `git apply` refused the diff. Binary
  files, empty files and symbolic links are in it, too. (#38)
- GitHub, GitLab: `list_repository_summaries` stopped at 300 repositories. (#9)
- GitHub: a recursive `list_tree` returned the part of a large tree that GitHub sends as if it was all. It
  now reads the rest, with up to 100 requests, or fails. (#10)
- GitHub: `compare_branches` returns all commits, not only the first 250. GitHub still gives at most 300
  files. (#11)
- GitCafe: `get_pr_diff` has a line for files whose changes GitCafe leaves out. They looked unchanged. (#39)
- Gitea, Forgejo: `add_pr_review_comment` returned the id of the review around the new comment instead of
  its own, so that a later edit, reaction or reply failed or hit another comment. (#18)
- Gitea, Forgejo: `list_pr_review_threads` merged threads on the same line number, of both sides of the
  diff and of different reviews, so that a resolved one hid an open one. (#23)
- Gitea, Forgejo: `list_issues` and `search_issues` with a label that the repository does not have listed
  all issues. (#22)
- `create_pr_from_diff` and `create_pr_from_local_diff` ignored `\ No newline at end of file`, and changed
  line endings of files with CRLF or both kinds. `local_diff` now writes the mark, and has the line endings
  that Git would commit (`core.autocrlf`, `.gitattributes`). (#19)
- `brief` triaged the newest CI run of the branch, also when another run of the commit had failed. It now
  looks for the failed one, and has a warning when there is none. (#20)
- MCP server: `list_tree` cut its list at `limit` without saying so. A second text now tells how many
  entries there are. (#30)
- GitHub: `update_pr_comment`, `delete_pr_comment` and the functions for reactions of comments (with
  `is_pr`) answered "not found" for comments on lines of the diff. (#21)
- GitHub: `create_branch` accepts the name of a branch or tag and a shortened SHA as `base_commit`, like
  the other forges. (#26)
- GitHub, Gitea, Forgejo: `get_branch` always had `default` as `false`. (#27)
- GitHub: `search_commits` ignored `branch` and `path`, and GitLab ignored `path`. (#24)
- `list_repository_summaries`: forks and archived repositories that are left out no longer count for
  `limit`. `open_pr_count` stopped at `max_prs_per_repo` on forges without GraphQL: Gitea and Forgejo now
  give the total, the others have a warning. (#25)
- GitLab: `list_repository_summaries` ignored `exclude_forks` and marked no project as a fork. (#28)
- GitLab: files whose diff GitLab leaves out because of its size were shown as changed by 0 lines.
  `list_pr_files` and `get_pr_diff` now read them from the raw diff. `compare_branches`, for which there is
  none, gives `None` as their `patch`. (#29)
- GitLab, Gitea, Forgejo: a new title made a draft ready for review, as the state is a prefix of the title
  there. `update_pull_request` keeps the prefix, unless only that is gone from the title. (#50)
- GitHub, GitLab: removing a reaction by its name could delete that of somebody else. (#51)
- Gitea, Forgejo: `compare_branches` said that no file changed. Gitea before 1.27 and Forgejo do not count
  the lines of the files; the totals are the sums of the commits there. (#52)
- GitHub: `list_tree` without `recursive` stopped at 1,000 entries of a directory and called submodules
  files, and `get_commit` stopped at 300 files. (#53)
- GitLab: `list_issue_comments` and `list_pr_comments` have the oldest comment first, like the other forges.
  `list_pr_review_threads` had system notes such as "changed this line in version 2 of the diff" as comments.
  (#54)
- Gitea, Forgejo: `create_issue` and `update_issue` refused labels of the organization. There, on Gitly and
  on GitCafe, `update_issue` with an unknown label had already made the other changes. (#55)
- GitLab: `list_workflow_runs` ignored `workflow_id`, and `rerun_workflow_run` reported success for a
  pipeline without failed or cancelled jobs, for which GitLab does nothing. (#56)
- Refusals such as "not mergeable" (405), a diff that is too large (406) and disabled issues (410) were a
  `Decode` error. They are `Validation` now, and 410 is `NotFound`. (#57)
- CLI: no panic when the reader of the output is gone, as in `githarbor issues | head`. (#58)
- Gitea, Forgejo: `list_commits` with `since` read the whole history. (#59)
- GitLab: job logs and artifacts are read again after a 429 or 5xx, as on the other forges. (#60)
- GitLab: links of `search_code` to names with `#`, `?`, `%` or spaces led elsewhere. (#61)
- GitLab: `get_commit_status` of a commit without checks had the name that was asked for as `sha`.
  (#62)
- GitHub: `get_file` returned an empty file for a submodule. It is an error now. (#63)
- TypeScript: `searchCommits` ignored `author`, for which the searches have no filter. It is not in the type
  any more, and an error. (#64)

### Changed
- `create_repository` needs another request, for the name of the user, unless the owner is an organization.
- Rust: lines of `parse_unified_diff` keep the `\r` of a CRLF line ending. `apply_hunks` still applies them
  to files with either ending.
- `search_commits` for a `path`, and on GitHub for a `branch` other than the default one, searches the
  messages of up to 5000 listed commits for every word of the query. It is an error when these do not have
  as many matches as `limit` asks for and there are more commits.
- GitHub, Gitea, Forgejo: `get_branch` needs a second request, for the default branch.
- GitHub: `create_branch` needs a second request unless `base_commit` is a full SHA.
- Gitea, Forgejo: `add_pr_review_comment` reads the review once more for the id. If that fails, the error is
  `PartialReview`, although the comment was posted. `list_pr_review_threads` has one thread per review and
  line, so there can be more.
- GitLab: `list_repository_summaries` leaves out forks unless `exclude_forks` is false, which is not the
  default.
- GitLab, Gitea, Forgejo: `update_pull_request` with a `title` needs another request.
- GitHub, GitLab: removing a reaction by its name reads the name of the token's account. If that is not
  allowed, it is an error; the id of the reaction still works.
- GitLab: `rerun_workflow_run` reads the pipeline first.
- GitLab: `list_pr_files` gives no `patch` for left-out files over 200 KB, only counts. `get_pr_diff` contains
  them, as long as the raw diff has less than 32 MB, and can be much larger than before.

## [0.15.0] - 2026-12-24

### Added
- **Commits without a checkout**: `commit_files` (TypeScript `commitFiles`) writes and deletes several
  files of a branch in one commit, on GitHub, GitLab and Gitea / Forgejo. It needs the head of the
  branch that was read, and fails with `HeadMoved` instead of overwriting someone else's change.

### Security
- **MCP server**: an explicit `--token` was sent to the host of another remote when a workspace tool
  named one (`remote`), or a checkout with such a remote (`path`). It now goes only to the scheme, host and
  port of the default repository, for every tool. Only servers with `--token` and without `--base-url` were
  affected, not tokens from environment variables or from the logins of `gh`, `glab`, `tea` and `src`.
- **Credentials in the URL of a Git remote** (`https://user:token@host/...`) were part of the output of the
  MCP tools `workspace_status` and `get_workspace_brief`, of the resource `githarbor://workspace/brief`, the
  prompt `workspace-brief`, `ws-status --json` and `brief --json`, of `remote_url` and
  `resolve_local_remote` in all languages, and of some errors about invalid URLs. They are left out now,
  as are a query and a fragment.
- **Redirects to another host**: the token was left out of the first request to that host, but sent again
  when it redirected once more to itself. This affected every forge except GitLab, and credentials in
  `base_url`. Such redirects are now followed without credentials to the end, and refused for requests that
  write. Errors on the way no longer contain the URL of the other host, which can be a signed one.

### Fixed
- `create_pr_from_local_diff` failed when the change added or renamed a file, or filled an empty one.
  `local_diff` now gives the range of an empty side as `0,0`, like Git.
- `poll_events` missed runs that were started again when they were older than the last 50. Gitea and
  Forgejo now find all of them, GitHub those that are queued or running at the time of a poll.
- GitLab: `get_commit_status` follows the rules of pipelines. Jobs that are allowed to fail and optional
  manual jobs no longer make a commit `Failure` or `Unknown`, skipped jobs count as success, and delayed
  jobs and manual ones that block the pipeline as pending.
- Forgejo, Codeberg: `list_workflow_runs` and `poll_events` loaded every run of the repository, which
  timed out for large ones.
- GitLab: `create_release` ignored `draft` and `prerelease` and published the release at once. It is now
  `NotSupported`, as GitLab has neither.
- GitLab: `list_issue_comments` and `list_pr_comments` no longer list system notes such as "added 3
  commits".

### Changed
- GitLab: `RepoInfo.name` was the display name of a project. It is now the name in the URL, as on the
  other forges, so that a listed project can be opened or deleted by it.
- `remote_url` and `resolve_local_remote` give the URL of a remote without credentials in it. Only the user
  name of an SSH URL (`git@`) stays.
- MCP server: the host that `--token` is for is read once, when the server starts. Without a repository
  there, the token is not used, and the server says so on stderr.
- Rust: `Changes` has the new field `older`.
- Rust: `ClientOptions` has the new field `token_origin` (`with_token_origin`), which binds the explicit
  token to one scheme, host and port, and `url::api_base_url` tells where the API of a URL is.

## [0.14.0] - 2026-12-23

### Added
- **More events**, to be named in `kinds`: `issue.commented`, `pull_request.commented`,
  `pull_request.reviewed` (GitHub, Gitea / Forgejo), `release.published` and `branch.pushed` (GitHub,
  GitLab), with the new fields `number`, `comment`, `review`, `release` and `push` of an event.

### Changed
- Rust: `EventKind::ALL` has 10 entries, so its array type is another one.

## [0.13.0] - 2026-12-23

### Added
- **Events**: `poll_events` (TypeScript `pollEvents`) gives the pull requests that were opened, updated,
  merged or closed and the CI runs that ended since the last call, on GitHub, GitLab and Gitea / Forgejo.
  `event_kinds` lists what a forge supports. All state is in the cursor.
- **Gitea / Forgejo**: `list_workflow_runs` and `get_workflow_run`. Jobs, logs and starting runs are
  still `NotSupported`, and `capabilities.workflows` stays `false`.
- Rust: `WorkflowRun::is_finished`.

## [0.12.0] - 2026-12-23

### Added
- **Gitea / Forgejo**: `reply_pr_review_thread` (Gitea 1.27, Forgejo 18) and `resolve_pr_review_thread`
  (Gitea 1.26, Forgejo 18). Older servers still give `NotSupported`.
- **TanStack Source**: repositories with SHA-256 object ids. New branches and tags, full commit ids and
  the blob ids of `get_file` assumed SHA-1.
- **GitCafe**: releases synced from GitHub list their files (`githubAssets`).

### Changed
- **GitLab**: `merged_by` reads `merge_user`, as the API deprecates `merged_by`.
- Updated the workspace dependencies and GitHub Actions.

## [0.11.1] - 2026-12-17

### Changed
- Upgraded `base64` from `0.22` to `0.23` and refreshed workspace dependencies (`rmcp` `3.12.1` → `3.15.0`
  with stdio buffer release, cancellation, and MCP `2026-07-28` fixes; `aws-lc-rs` `1.20.0`, `rustls`
  `0.23.49`, `tokio` `1.54.2`, `napi` `3.17.0`, `@napi-rs/cli` `3.12.0`).
- Added `server.json` and MCP Registry metadata in `README.md`, plus a published docs site.

## [0.11.0] - 2026-12-13

### Added
- **Merges and reviews pinned to a head commit**: `MergePullRequest::expected_head_sha` and
  `SubmitReview::expected_head_sha` (a full SHA or at least 7 characters; CLI `--expected-head-sha`,
  Python `expected_head_sha=`, TypeScript `expectedHeadSha`). When the pull request has another head,
  nothing is written and the call fails with the new `Error::HeadMoved { expected, actual }` (Python
  `HeadMovedError`, TypeScript `code: "Cancelled"`, CLI exit code 3). The forge's own check is used
  where it has one, see the README.
- **Reviews with line comments**: `SubmitReview::comments` (`ReviewLineComment { path, line, start_line,
  side, body }`; CLI `review-pr --comments <file.json|->`, MCP `submit_pr_review.comments` with at most
  50, Python `comments=[ReviewLineComment(...)]`, TypeScript `comments`). Ranges and the old side (removed
  lines) work where the forge has them, see the README; what it cannot express is `NotSupported` before
  anything is written. `CreatePullRequestReviewComment` has the same `start_line` and `side`.
- `Error::PartialReview` (Python `PartialReviewError`) for the forges that take several requests: it
  names the line comments that are already there or stay as drafts, and says what is not known, so that
  nobody posts them twice.
- `Repository::get_pr_head_sha` (tip of the branch), `Repository::get_pr_diff_head_sha` (head of the
  files and the diff, `None` when not known), `PrContext::diff_head_sha` and `Repository::web_base_url`;
  `SubmitReview::new`.

### Changed
- **MCP: `merge_pull_request` and approvals through `submit_pr_review` need a head commit that was
  seen.** The server remembers the head it last showed for each pull request and refuses to merge or
  approve another one, or one it never showed. `expected_head_sha` names a head explicitly,
  `check_head: false` switches the check off. Reviews with line comments are checked the same way, others
  with `check_head: true`.
- `get_pull_request` reports as `head_sha` the head that the files and the diff show, as far as the forge
  tells it, else the tip of the branch as before. That takes one more request on Gitea and Forgejo.
- `Repository::add_pr_review_comment` refuses an empty path or text and the line 0 itself.

### Fixed
- **The diff of another head right after a push**: Azure DevOps reported the new head with the diff of the
  previous one and now diffs the head it reports; GitLab, Gitea and Forgejo could do the same and now report
  the head of the diff; TanStack Source refuses a diff that is not of the current head.
- **GitLab: `add_pr_review_comment` on an unchanged line was refused**, because GitLab wants its number
  in both files. It now comes from the diff, like the old path of a renamed file.

## [0.10.0] - 2026-12-13

Four new forges. Their writes are tested against a mock server only: see the README's
[support table](README.md#forges).

### Added
- **Optional Azure DevOps provider (`feature = "azure_devops"`, included in `all`)**:
  - Adds `ForgeKind::AzureDevOps` (`azure-devops`), `AzureDevOpsRepository` and `AzureDevOpsOwner`
    for `https://dev.azure.com` and, with an explicit forge, Azure DevOps Server (REST 7.1; personal
    access token or Microsoft Entra access token, `AZURE_DEVOPS_EXT_PAT` on the default host only).
    The owner is `organization/project`.
  - Repository info, languages, branches with policies, tags, commits, compare, files and trees,
    code search, commit statuses including the policies and statuses of open pull requests, pull
    requests (create, update, merge, files, unified diff, comments, threads, reviews as votes),
    work items as issues with comments and reactions, tags as labels, iterations as milestones,
    pipelines (runs, jobs with steps, logs, artifacts, dispatch, retry of failed jobs, cancel), and
    `create_pull_request_from_diff`.
  - All URL forms: `dev.azure.com`, the short form without project, `ssh.dev.azure.com` and
    `{organization}.visualstudio.com`, with percent-encoded names.
- Shared HTTP layer: `AuthScheme::Basic`, `HttpClient::patch_bytes`, `HttpClient::for_base_url`, and
  `HttpClient::with_sign_in_detection`, which reports Azure DevOps sign-in pages as `Error::Auth`.
- **Optional Cursor Origin provider (`feature = "cursor_origin"`, included in `all`)**:
  - Adds `ForgeKind::CursorOrigin` (`cursor-origin`), `CursorOriginRepository` and
    `CursorOriginOwner` for `https://origin.cursor.com` (REST `https://api.cursor.com/v1/origin`,
    OpenAPI `v1alpha1` downloaded `2026-12-13`, Bearer auth, `pageToken` pagination).
  - Repository info, branches, tags, commits, compare, files up to 4 MiB, trees, code search,
    commit checks, pull requests (create, update, files, unified diff, comments, comment reactions,
    review threads, reviews, merge pinned to the head commit), labels, repository list / create /
    delete, `request_json`, and `create_pull_request_from_diff`.
  - Pull request, check and write methods on a repository mirrored from GitHub say that the data is
    on GitHub instead of returning an empty list or a bare 403 / 404.
  - Git and web (`cursor.com/codebase/...`) URL detection, `CURSOR_AUTH_TOKEN` on the default host
    only, CLI `--forge cursor-origin`, Python `ForgeKind` literal, and CI feature-matrix coverage.
- **Optional TanStack Source provider (`feature = "tanstack_source"`, included in `all`)**:
  - Adds `ForgeKind::TanStackSource` (`tanstack-source`), `TanStackSourceRepository` and
    `TanStackSourceOwner` for `https://source.tanstack.com` (REST `/api/v1`, beta, docs of
    `2026-12-13`, Bearer auth, `cursor` / `next` pagination).
  - Repository info, owners, branches & tags (with commits, from the Git server), branch creation,
    commits beyond the API's limit of 100, commit & code search, files, recursive trees, commit
    status, issues, comments, reactions, labels, pull requests (files with patches, diff, review
    threads, reviews, merge), releases & asset uploads, CI workflows / runs / jobs with steps /
    logs / artifacts / dispatch / rerun / cancel, `request_json`, repository create / delete, and
    `create_pull_request_from_diff`.
  - `@owner` and plain `owner` URLs, `SRC_TOKEN` on the default host only, the login of the `src`
    CLI (`hosts.json`, strictly by host), CLI `--forge tanstack-source`, and the Python
    `ForgeKind` stub literal.
- **`RepoSummary.warnings`**: says what could not be read (rate limit, missing permission, pull
  requests of a mirror, ...), instead of showing it as "none". Covers the REST forges and partial
  GraphQL answers of GitHub and GitLab.
- **`visibility` on `Issue`, `PullRequest`, and their summary briefs** (`public` / `private`, or `None`
  when the forge does not say): marks one that not every reader of the repository may see. GitLab
  fills it from confidential issues, TanStack Source from private issues and pull requests.
- `HttpClient::put_bytes_with_headers` for uploads that carry a checksum header.
- **Optional Bitbucket Cloud provider (`feature = "bitbucket"`, included in `all`)**:
  - Adds `ForgeKind::Bitbucket` (`bitbucket`, alias `bb`), `BitbucketRepository`, and
    `BitbucketOwner` for `https://bitbucket.org` (REST 2.0, OpenAPI document of `2026-12-13`).
  - Repository info, workspaces & repository listing / creation / deletion, branches, tags, commits
    (client-side message search), compare, files, recursive trees, workspace code search, build
    statuses, pull requests (create also from forks, update, decline, files, diff, comments, review
    threads with resolve / reopen, votes, merge with background tasks), Pipelines runs / steps /
    logs / dispatch / stop, file commits, and `create_pull_request_from_diff`.
  - Issues, labels, milestones, reactions, releases, contributors, language breakdown, and pipeline
    definitions / reruns / artifacts return `NotSupported`: Bitbucket has no API for them (its issue
    tracker was removed in August 2026).
  - Tokens: `BITBUCKET_TOKEN`, `BITBUCKET_ACCESS_TOKEN`, or `BITBUCKET_API_TOKEN` (with
    `BITBUCKET_EMAIL` as Basic auth); an explicit token may be `email:token`.
  - `bitbucket.org` and its SSH hosts are detected; self-hosted Bitbucket Data Center / Server is
    refused with a clear error, also by `open_auto()`.
- Shared HTTP layer: `HttpClient::post_json_raw` / `post_bytes_empty`, public
  `HttpClient::resolve_next_link`, and messages from nested `{"error": {"message": ...}}` bodies.

### Fixed
- GitHub `list_repository_summaries` returned an empty list for an owner that does not exist or
  cannot be read; it is an error now. Rate limits are reported as `RateLimited`, and 502 / 503 / 504
  answers are retried as intended.
- **An `http://` URL of a public forge sent the token unencrypted** (GitLab, Codeberg, gitea.com, Gitly,
  GitCafe). Requests to the public hosts now always use `https`; self-hosted servers keep the scheme
  of the URL.
- Host names in `ssh://` and `git://` URLs are case-insensitive.

## [0.9.1] - 2026-12-13

### Added
- **`PullRequest.head_sha`, `head_repo`, and `from_fork`** on every forge and in the Python and
  TypeScript bindings. Each is `None` when the forge does not report it.

### Fixed
- **Failing CI could be reported as green**: `get_commit_status` read only the first page of
  statuses and check runs on GitHub, and the first page of statuses on Gitea / Forgejo. All pages
  count now. On GitHub, `startup_failure` is a failure and an unknown conclusion no longer passes.
- **`pr_context` showed the wrong CI for pull requests from forks**: the fork's branch name was
  looked up in the base repository. The checks now come from the pull request's head commit.
- **`merge_pull_request` with `delete_branch` could delete an unrelated branch on GitHub** when the
  pull request's fork had been deleted and the repository had a branch of the same name.
- **`gh` logins kept in the system keyring were ignored**, so requests silently went out
  unauthenticated. `gh auth token` is now asked for a host `gh` is logged in to (up to 5 s, reused
  for 5 minutes, never with environment tokens).
- **The wrong `gh` account could be used**: when the active login was in the keyring and another user
  still had a token in `hosts.yml`, that other token was sent.
- **`current_pr` could return someone else's pull request** on GitLab and Gitea / Forgejo, when a
  fork's branch has the same name as the local one.
- GitHub GraphQL errors (review threads) map to `RateLimited`, `NotFound`, and `Auth` instead of a
  decode error.

## [0.9.0] - 2026-12-13

### Added
- **Batched multi-forge owner summaries (`Owner::list_repository_summaries`)** and
  `Owner::open_repository` across all 5 providers (`githarbor`, `githarbor-napi`, `githarbor-py`):
  - **GitHub & GitLab**: GraphQL batching pulling repository metadata, languages, latest release,
    open PRs/MRs, open issues, default-branch workflow/pipeline runs, and workflow-level CI health.
  - **Gitea / Forgejo / Codeberg, Gitly, GitCafe**: bounded-concurrency dirty-gate REST fallback
    (`known_updated_at` skips unchanged repositories) sharing the owner's ETag-cached `HttpClient`.

### Fixed
- **MCP error reporting**: return `CallToolResult` with `isError = true` for tool execution failures.
- **Security & pagination hardening**: tightened provider pagination, diff/local handling, CLI/MCP,
  and binding edge cases.

## [0.8.1] - 2026-12-09

### Fixed
- **GitCafe file commits use a real author**: `upsert_file` / `delete_file` (and so
  `create_pull_request_from_diff`) take the changeset author from `GIT_AUTHOR_NAME` /
  `GIT_AUTHOR_EMAIL`, else git config `user.name` / `user.email`, as the `cafe` CLI does. 0.8.0
  sent an invented `<handle>@users.noreply.git.cafe` address; without an author the commit now
  fails with a validation error instead.

## [0.8.0] - 2026-12-09

### Added
- **Optional GitCafe provider (`feature = "gitcafe"`, included in `all`)**:
  - Adds `ForgeKind::GitCafe`, `GitCafeRepository`, and `GitCafeOwner` for `https://git.cafe`
    (REST `/api`, OpenAPI 3.1 downloaded `2026-12-09`, Bearer auth, cursor pagination via
    `after` / body `next`).
  - Repository info, owner profiles & repo listing, branches & tags, commits (client-side search),
    compare with patches, files (`blob` / `raw`), recursive trees, repository code search, commit
    checks, issues (state, labels, assignees, comments, reactions, search), pull requests (create,
    update, draft, files, unified diff, general & inline comments, review threads, reviews,
    reactions, merge), releases & asset uploads (SHA-256 reservation + byte upload), GitCafe
    Actions runs / jobs / logs / dispatch / rerun / cancel, labels, milestones, `request_json`,
    repository create / delete, and `create_pull_request_from_diff` via server-side changesets.
  - Asynchronous GitCafe jobs (ref creation & deletion, changesets, merges, repository admission)
    are polled with bounded backoff so trait methods return the final result.
  - `git.cafe` host detection (`GITCAFE_TOKEN` / `CAFE_TOKEN` on the default host only),
    `open_auto()` probing via `/api/auth/principal`, CLI `--forge gitcafe`, Python `ForgeKind`
    stub literal, and CI feature-matrix coverage.
- Shared HTTP layer: RFC 9457 `application/problem+json` error messages (`detail` / `title`),
  IETF structured `RateLimit` / `RateLimit-Policy` headers, and `HttpClient::put_bytes`.

## [0.7.0] - 2026-12-06

### Added
- **Optional Gitly provider (`feature = "gitly"`, included in `all`)**:
  - Adds `ForgeKind::Gitly`, `GitlyRepository`, and `GitlyOwner` targeting `gitlylabs/gitly@5caafe986aa6`
    (`/api/v1/`, Bearer auth, `application/x-www-form-urlencoded` writes via `HttpClient::post_form`).
  - Supports repo info, owner user & repo listing, branches (`list`, `get`, `create`), issues
    (`list`, `get`, `create` with labels, `update` title/body/close/reopen/labels, comments),
    pull requests (`list`, `get`, `list_pr_comments`, `submit_pr_review` approve), labels
    (`list`, `create`, `delete`), milestones (`list`, `create`), and raw `request_json`.
  - Adds `gitly.*` host detection, `open_auto()` probing via `/api/v1/me`, CLI `--forge gitly`,
    Python `ForgeKind` stub literal, and CI feature-matrix coverage.
- **Pinned upstream API & protocol versions** in `AGENTS.md` (GitHub REST `2022-11-28`, GitLab
  REST `v4`, Gitea `v28.4.0` / Forgejo `17.0.0`, Gitly `5caafe986aa6`, MCP `2026-07-28` / `rmcp 3.12.1`).

## [0.6.0] - 2026-12-06

### Added
- **MCP Tool Annotations on all 80 tools**: every MCP tool declares explicit `ToolAnnotations`
  (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`) so MCP clients can
  auto-approve read-only calls and gate destructive operations (`merge_pull_request`, `delete_*`,
  `cancel_workflow_run`, `remove_*_reaction`, `request_json`).
- **MCP Toolsets & `--read-only` filtering**:
  - `githarbor mcp --read-only` strips all non-read-only tools directly from the `ToolRouter`.
  - `githarbor mcp --toolset <full|core|ci|review|workspace>` restricts exposed tools to a focused
    preset to reduce LLM schema context overhead.
- **12 additional MCP tools closing core parity gaps**: `add_issue_comment`, `update_pull_request`,
  `add_pr_review_comment`, `create_pull_request_from_diff`, `create_branch`, `get_commit`,
  `search_commits`, `create_pr_from_current_branch`, `get_owner_user`, `list_owner_repositories`,
  `create_repository`, and `watch_workflow_run`.
- **`watch_workflow_run` MCP progress & cancellation**: streams `notifications/progress` updates on
  each poll (when a `progressToken` is provided), respects client cancellation, and automatically
  attaches compact `CiTriage` if the run finishes in a failed state.
- **MCP Resources & URI Templates** (`githarbor://workspace/brief`, `githarbor://repo/info`,
  `githarbor://ci/latest`, `githarbor://pr/{number}`, `githarbor://issue/{number}`,
  `githarbor://ci/{run_id}`, `githarbor://file/{git_ref}/{path}`).
- **MCP Workflow Prompts**: `review-pr`, `fix-ci`, `address-pr-feedback`, and `workspace-brief`,
  plus server instructions guiding agents to prefer composite views and resources.

## [0.5.0] - 2026-12-06

### Added
- **Agent-native composite views** (`githarbor::composite`) built on top of existing forge
  primitives with concurrent fan-out (`tokio::join!` / `JoinSet`), explicit token budgets, and
  graceful per-capability degradation into `warnings`:
  - `Repository::pr_context` (+ `Workspace::current_pr_context`): PR metadata, combined commit /
    Check Runs status, changed files, unresolved review threads, and newline-snapped unified diff
    (default 64 KiB cap) in a single call.
  - `Repository::ci_triage` (+ `Workspace::ci_triage`): finds the target or latest workflow run,
    filters to failing jobs, extracts failed step names, and fetches failing job logs concurrently
    with ANSI escape stripping (`strip_ansi_codes`) and tail truncation (`tail_log`, default last
    200 lines / 16 KiB).
  - `Workspace::brief`: single-call orientation joining local `gix` branch/dirty/changes status,
    current branch's open PR, combined CI status, unresolved review threads, and automatic compact
    CI triage whenever CI is failing.
- **Uniform surface exposure**:
  - CLI (`githarbor-cli`): `githarbor pr-context <number>`, `githarbor ci-triage [run-id]`, and
    `githarbor brief [path]` (human-readable + `--json`).
  - MCP (`githarbor-cli`): `get_pr_context`, `triage_ci`, and `get_workspace_brief` tools.
  - Python (`githarbor-py`): `PrContext`, `FailedJobSummary`, `CiTriage`, `WorkspaceBrief` classes
    + `Repository.{pr_context, ci_triage}` & `Workspace.{current_pr_context, ci_triage, brief}`
    with full `_githarbor_rs.pyi` stubs.
  - TypeScript / Bun (`githarbor-napi`): `JsPrContext`, `JsFailedJobSummary`, `JsCiTriage`,
    `JsWorkspaceBrief` + `Repository.{prContext, ciTriage}` &
    `Workspace.{currentPrContext, ciTriage, brief}` with regenerated `index.d.ts`.

### Changed
- Flattened `githarbor-cli`'s `Command` enum into `WorkspaceCiCommand`, `CompositeCommand`, and
  `MetaCommand` via `#[command(flatten)]` (preserving identical CLI syntax and shell completions
  while keeping debug-mode `clap_derive` stack frames small).

## [0.4.1] - 2026-12-06

### Added
- **Configurable HTTP timeouts & retries across all bindings**:
  - CLI (`githarbor-cli`): global `--http-timeout <SECS>` and `--max-retries <N>` flags (also
    forwarded to `githarbor mcp` via `serve_stdio_with_opts`).
  - Python (`githarbor-py`): optional `timeout` and `max_retries` kwargs on `open*` functions (with
    updated `_githarbor_rs.pyi` stubs).
  - TypeScript/Bun (`githarbor-napi`): optional `timeoutSecs` and `maxRetries` on
    `JsClientOptions` (`index.d.ts`).
- **TypeScript typecheck in CI**: added `tsconfig.json` and `bun run typecheck` (`tsc --noEmit`)
  to validate generated `index.d.ts` and tests on every push/PR.

### Changed
- **HTTP ETag cache & rate-limit resilience** (`githarbor::http`):
  - Replaced full-clear map eviction with a true LRU + byte-budget `EtagCache` (`256` entries,
    `16 MiB` total budget, `2 MiB` single-entry cap).
  - Added RFC 7231/2822 HTTP-date `Retry-After` parsing, automatic retry on GitHub `403`
    secondary rate limits for idempotent `GET`/`HEAD` requests, and fail-fast `Error::RateLimited`
    when `Retry-After` exceeds the 10-second retry cap.
- **Modularized `githarbor-cli`, `mcp`, and `githarbor-py`** into focused submodules
  (`commands/{repo,mutations,workspace_ci,meta}.rs`, `mcp/{mod,params,tests}.rs`,
  `githarbor-py/src/{repository,workspace}.rs`).
- **CI & OIDC publishing**: switched `release_napi.yml` to tokenless npm OIDC Trusted Publishing
  with `--provenance`, and upgraded all workflows off Node 20 (`checkout@v7`, `upload-artifact@v7`,
  `download-artifact@v8`, `setup-node@v7`).

### Fixed
- Isolated `Cli::command()` completion generation out of the async command handler to avoid
  debug-mode stack overflow in `githarbor-cli`.

## [0.4.0] - 2026-12-06

### Added
- **Comment & PR review thread lifecycle** across GitHub, GitLab, Gitea/Forgejo, CLI, MCP, Python,
  and TypeScript/Bun:
  - Edit & delete comments: `update_issue_comment`, `delete_issue_comment`, `update_pr_comment`,
    `delete_pr_comment`.
  - Comment reactions: `list_comment_reactions`, `add_comment_reaction`, `remove_comment_reaction`.
  - Line-level PR review threads: `ReviewThread`, `list_pr_review_threads`,
    `reply_pr_review_thread`, `resolve_pr_review_thread` (GitHub GraphQL + numeric REST reply
    fallback, GitLab Discussions API, and Gitea review comments).
- **GitHub Check Runs in `get_commit_status`**: merges `/commits/{ref}/check-runs` with legacy
  `/commits/{ref}/status` and recomputes combined `CommitStatus.state` so GitHub Actions checks are
  reported accurately.
- **Workflow / pipeline artifacts**: `WorkflowArtifact`, `list_workflow_artifacts`,
  `download_workflow_artifact`, and `download_workflow_artifact_to` across GitHub Actions and
  GitLab Pipelines (`NotSupported` on Gitea/Forgejo).
- **CLI parity & ergonomics**:
  - Added `create-release`, `create-issue`, `update-issue`, `create-pr`, `update-pr`, `review-pr`,
    `comment`, `edit-comment`, `delete-comment`, `comment-reactions`, `react-comment`,
    `unreact-comment`, `pr-threads`, `reply-thread`, `resolve-thread`, `workflow-artifacts`,
    `download-artifact`, plus `--pr` on `comments`.
  - Added `watch-run [run-id]` to poll a workflow run (or latest run) until completion and exit
    non-zero on failure.
  - Added `completions <bash|zsh|fish|elvish|powershell>` via `clap_complete`.

### Fixed
- Split `githarbor-cli::run` into `Box::pin`-dispatched handler groups to prevent debug-mode future
  stack overflow as the subcommand surface grew.
- Fixed `release_napi.yml` npm publish directory handling.

## [0.3.1] - 2026-12-06

### Changed
- Modularized provider implementations (`providers/{github,gitlab,gitea}/{mod,types,tests}.rs`) and
  `githarbor-napi` (`src/{lib,models,repository,workspace}.rs`).
- Automated crates.io publishing via OIDC Trusted Publishing in `.github/workflows/release_crates.yml`.

### Fixed
- Fixed `napi-rs` async rejection handling and expanded multi-forge, Owner CRUD, and write-path test
  coverage across Rust, Python, and Bun.

## [0.3.0] - 2026-12-06

### Added
- **CI / workflow debugging loop** across GitHub Actions and GitLab Pipelines (`NotSupported` on
  Gitea/Forgejo): `WorkflowStep`, `WorkflowJob`, `ListWorkflowRunsOpts`, `DispatchWorkflow`,
  `list_workflow_runs`, `list_workflow_jobs`, `get_job_logs`, `dispatch_workflow`,
  `rerun_workflow_run`, `cancel_workflow_run`.
- **Labels & milestones CRUD** across GitHub, GitLab, and Gitea/Forgejo: `CreateLabel`,
  `Milestone`, `CreateMilestone`, `list_labels`, `create_label`, `delete_label`, `list_milestones`,
  `create_milestone`.
- **Issue & PR emoji reactions** across GitHub, GitLab (Award Emoji with canonical `+1`/`-1`/
  `laugh`/`hooray` normalization), and Gitea/Forgejo: `Reaction`, `normalize_reaction_content`,
  `list_issue_reactions`, `add_issue_reaction`, `remove_issue_reaction`, `list_pr_reactions`,
  `add_pr_reaction`, `remove_pr_reaction` (plus CLI `reactions`/`react`/`unreact`).

### Fixed
- Hardened pagination (rejecting cross-origin `Link` next URLs and stopping early on filtered
  pages), cross-origin redirect credential safety, OID tree diffing for nested subtrees, diff
  pre-validation before creating PR branches, and MCP repository/ETag caching + diff/tree truncation.

## [0.2.0] - 2026-12-06

### Added
- **Host-scoped CLI credential discovery**: reads tokens from `gh` (`hosts.yml`), `glab`
  (`config.yml`), and `tea` (`config.yml`), strictly keyed by destination hostname (opt out via
  `--no-cli-credentials` / `cli_credentials=False`).
- **Release asset upload**: `upload_release_asset` and `upload_release_asset_file` across GitHub,
  GitLab, and Gitea/Forgejo.
- **Repository-scoped search**: `search_issues` and `search_code` (`CodeSearchResult`) across all
  three forges.

## [0.1.0] - 2026-12-06

### Added
- Initial unified async Rust client (`githarbor`) for **GitHub**, **GitLab** (including nested
  subgroups), and **Gitea / Forgejo / Codeberg** built on `reqwest` (`rustls`) + `serde`.
- Core read/write API: repo info, branches, tags, commits, file/tree/download, issues, PRs +
  reviews/diffs/merges, releases, commit statuses, languages, contributors, workflows, rate limits,
  owner repo CRUD, cross-forge `create_pull_request_from_diff`, `open_auto` self-hosted probing,
  in-memory ETag (`304 Not Modified`) cache, and `request_json` escape hatch.
- Pure-Rust (`gix`) local workspace augmentation (`open_workspace`, `status`, `local_diff`,
  `current_pr`, `current_status`, `create_pr_from_current_branch`, `create_pr_from_local_diff`).
- Single-binary CLI & stdio MCP server (`githarbor-cli`), async-only PyO3 Python bindings
  (`githarbor-py`, `< 1 ms` import time), and `napi-rs` TypeScript/Bun/Node bindings
  (`githarbor-napi`), plus automated GitHub Release / PyPI / npm workflows.

[0.9.0]: https://github.com/phil65/githarbor-rs/compare/v0.8.1...v0.9.0
[0.8.1]: https://github.com/phil65/githarbor-rs/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/phil65/githarbor-rs/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/phil65/githarbor-rs/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/phil65/githarbor-rs/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/phil65/githarbor-rs/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/phil65/githarbor-rs/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/phil65/githarbor-rs/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/phil65/githarbor-rs/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/phil65/githarbor-rs/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/phil65/githarbor-rs/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/phil65/githarbor-rs/releases/tag/v0.1.0
