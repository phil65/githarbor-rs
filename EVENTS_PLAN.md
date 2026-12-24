# Events

Goal: an agent learns that something happened in a repository (a CI run ended, a pull request was
merged) through [MCP Events](https://github.com/modelcontextprotocol/ext-events) (SEP-3415, Final;
the extension is in Beta), and code can use the same from Rust, Python and TypeScript.

## Status

| Step | State |
|---|---|
| `Repository::poll_events` for pull requests and CI runs on GitHub, GitLab, Gitea / Forgejo, with bindings | done |
| MCP: `events/list`, `events/poll`, `events/stream` in `githarbor mcp` | waits for `rmcp` ([rust-sdk#1489](https://github.com/modelcontextprotocol/rust-sdk/pull/1489)) |
| More kinds: comments and reviews, releases, pushes to a branch | done, see [Lists](#lists) |
| Other forges | open, see below |

## Decisions

- **Lists, not activity feeds.** GitHub's feed is 30 s to 6 h late (its docs) and has no CI runs.
  GitLab's filters by day and does not mention pipelines. Lists have the current state too.
  The exceptions are comments and pushes on GitLab: they have no list, and its feed has the entry at
  once, newest first.
- **No state in the library.** The cursor has it all, as `events/poll` wants it. Per list:
  - `newest`: the newest change seen, by the clock of the forge, never by the local one.
  - `seen`: ids of the events of the last 60 seconds before `newest`. That time is read again on
    every poll, for changes that a forge lists late and for equal timestamps.
  - `pending`: ids of unfinished runs (at most 300). GitHub and Gitea sort runs by age and cannot
    filter by change, so a long run can end after it left the list. Those are read one by one, at
    most 10 per poll in turn.
- **At least once.** Ids are made from the item, not from the poll, so consumers can skip repeats.
  A run has its start time in the id: a rerun keeps the run id but is a new event. GitLab's list has
  no start time, there it is the outcome: a retry with the same outcome comes with the id it had.
- **One event per change.** Opening, merging and closing also change `updated_at`. That is no
  `pull_request.updated` on top.
- **`limit` loses nothing.** While events are left, the position of the list does not move and `seen`
  has what was delivered, so the next poll finds the rest. `truncated` is only for more than 300
  changes of a list between two polls, or as many unfinished runs.
- **A cursor belongs to one repository on one host**, and keeps the position of a list that a poll
  does not ask for.
- **New kinds have to be named.** A poll without `kinds` has the pull request and CI kinds. The others
  would more than double the requests, need more rights of a token, and report a comment twice (it
  is a `pull_request.updated` too).
- **Adding a kind to a running cursor starts that list now.** A cursor of an older version works.
- **Cheap when nothing happens.** The URL stays the same on GitHub, so its answer is a `304` from the
  ETag cache, which does not count against the rate limit.
- **Webhook delivery is out.** It needs a server on the internet with users; ours is stdio.

- **Runs that are started again** stay where they were in lists sorted by age. Gitea and Forgejo have a
  list of tasks, sorted by when a runner took them, with a new one for each attempt: it leads to all of
  them. GitHub has no such list, but filters by status: those queued or in progress are found, and
  followed until they end. Runs that are queued for more than two days are left out: they never end.

Known gap on GitHub: a run older than the last 50 that is started again *and* ends between two polls is
missed, as nothing shows it but all pages of the list. So is one that waits for the approval of a
deployment and is refused (`waiting` is not asked for). On Gitea / Forgejo only one that never got to a
runner is (all jobs skipped, or cancelled before).

Tried on real servers with a runner (2026-12-24): Gitea 28.5, Forgejo 15.0 and 17.0, all kinds, and runs
started again that the first page did not have. Found there, not in the docs:

- Forgejo sends all runs and tasks that there ever were when a request has no `page`, whatever `limit`
  says, and no `Link` header.
- Both can filter runs by status, but with other names (`running`, `waiting`; `in_progress`, `queued`),
  and answer 400 to those they do not know. The first poll finds older runs in progress that way.
- A task has the number of its run, not the id. Its `url` ends with the id on Gitea, with the number on
  Forgejo.

## Lists

What each kind is read from, and the requests of a poll when little happens (each list goes on to
older pages until it is back at the known position):

| | GitHub | GitLab | Gitea / Forgejo |
|---|---|---|---|
| `pull_request.opened`, `updated`, `merged`, `closed` | `pulls`, 1 | `merge_requests`, 1 | `pulls`, 1 |
| `workflow_run.completed` | `actions/runs`, 3 + up to 10 unfinished ones | `pipelines`, 1 | `actions/runs` and `actions/tasks`, 2 + up to 10, + those started again |
| `issue.commented`, `pull_request.commented` | `issues/comments` and `pulls/comments`, 2 | `events?action=commented`, 1 | `issues/comments`, 1 (3 at the start) |
| `pull_request.reviewed` | `pulls`, and `pulls/N/reviews` of those that changed, 1 + up to 20 | no | the same |
| `release.published` | `releases`, 1 | `releases`, 1 | `releases`, 1 |
| `branch.pushed` | `activity`, 1 | `events?action=pushed`, 1 | no |

- **Reviews** have no list of a repository. Submitting one changes the pull request, which was so for
  all of the last 37 reviewed pull requests of `cli/cli`. More than 20 changed ones are read over
  several polls, with `has_more`; the position stays until all are read, as a review can be much older
  than the last change of its pull request. On Gitea the time of a review is its last change:
  `submitted_at` is when it was started. That time also moves when a review is dismissed, so dismissed ones are left out.
- **No reviews on GitLab**: approvals are in the feed, requested changes and the end of a review are
  not. It would be half of the kind.
- **No pushes on Gitea / Forgejo**: the only log is the activity feed, and it leaves out all that users
  do who keep their activity private, without a word. Branches have no list by change either.
- **Releases on Gitea / Forgejo** can have the time of their tag, which is often there for long when CI
  makes the release. So the ids of the newest 30 are compared with those of the poll before. A
  release for a tag older than these is not seen.
- **Releases on GitHub** are not in the order they were published. Pages are read as long as one has a
  new release, so one that was a draft for 20 releases is not seen.
- **GitLab**: one push to more than three branches or tags has one entry without names
  (`push_event_activities_limit`). It is an event without a `branch`. `released_at` can be any
  time, so a release counts from `created_at`.
- Only new comments: an edit is a `pull_request.updated` at most. Comments on commits and snippets are
  none of these kinds.

## MCP part

- One event type per `EventKind`. `delivery: ["poll", "push"]`; push polls inside the server.
- `inputSchema`: `repo` (as in the tools), for pull requests `number`, `target_branch`, for runs
  `branch`, `workflow_id`, `outcome`.
- `data` stays small, with ids and URLs. Titles and branch names are written by others: the
  extension asks clients to treat payloads as untrusted.
- `maxEvents` is `limit`, `nextPollMs` is `next_poll_secs`, `maxAgeMs` drops older events.
- Needs `server/discover` (protocol 2026-07-28). Claude Code takes poll and push over stdio behind
  `CLAUDE_CODE_EXPERIMENTAL_MCP_EVENTS=1` (2.1.345 or later).

## Other forges (API docs and specs read 2026-12-23, nothing tried)

| Forge | Pull requests | CI runs |
|---|---|---|
| Bitbucket Cloud | spec lists only `state`; the general `q` / `sort` (`updated_on`) to be tried. Also `pullrequests/activity` | `pipelines`, by creation |
| Azure DevOps | `searchCriteria.minTime` by creation or closing: no updates | `builds` with `minTime` and `finishTimeDescending`: exact |
| GitCafe | `sort` only `newest` / `oldest`: opened and, with `state`, merged or closed; no updates | `actions/runs` and `ci/runs`, by cursor |
| Cursor Origin | `since`, `sortBy`, `direction`, `mergedSince`: good | only check runs of a commit |
| TanStack Source | rows have `updatedAt`, no sort by it found | not found |
| Gitly | not looked at | none |
