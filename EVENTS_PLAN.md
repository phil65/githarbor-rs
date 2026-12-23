# Events

Goal: an agent learns that something happened in a repository (a CI run ended, a pull request was
merged) through [MCP Events](https://github.com/modelcontextprotocol/ext-events) (SEP-3415, Final;
the extension is in Beta), and code can use the same from Rust, Python and TypeScript.

## Status

| Step | State |
|---|---|
| `Repository::poll_events` for pull requests and CI runs on GitHub, GitLab, Gitea / Forgejo, with bindings | done |
| MCP: `events/list`, `events/poll`, `events/stream` in `githarbor mcp` | waits for `rmcp` ([rust-sdk#1489](https://github.com/modelcontextprotocol/rust-sdk/pull/1489)) |
| More kinds: comments and reviews, releases, pushes to a branch | open |
| Other forges | open, see below |

## Decisions

- **Lists, not activity feeds.** GitHub's feed is 30 s to 6 h late (its docs) and has no CI runs.
  GitLab's filters by day and does not mention pipelines. Lists have the current state too.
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
- **Cheap when nothing happens.** The URL stays the same on GitHub, so its answer is a `304` from the
  ETag cache, which does not count against the rate limit.
- **Webhook delivery is out.** It needs a server on the internet with users; ours is stdio.

Known gap: a run on GitHub or Gitea that ended before the last 50 runs and is started again *and* ends
between two polls can be missed, as nothing in the list shows it.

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
