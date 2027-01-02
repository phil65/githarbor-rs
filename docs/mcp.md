# MCP server

`githarbor mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server on stdio. It comes
with the [command line tool](cli.md). For a client with the usual JSON configuration:

```json
{
  "mcpServers": {
    "githarbor": {
      "command": "githarbor",
      "args": ["mcp", "--toolset", "review"]
    }
  }
}
```

| Option | |
|---|---|
| `--repo REPO` | the repository (URL or local path) for calls that name none; default: the folder the server runs in |
| `--toolset SET` | which tools there are, see below |
| `--read-only` | only the tools that write nothing |

The [options of every command](cli.md#options-of-every-command) work too. A `--token` is only sent to the
host of `--repo` (the same scheme and port too), also when a call names a repository, a checkout or a remote
somewhere else; with `--base-url`, only to that URL. The host is read once, when the server starts. If there
is no repository then, the token is not used.

## Toolsets

| `--toolset` | |
|---|---|
| `full` | every tool (default) |
| `core` | repository, files, search, issues, pull requests, raw API calls |
| `ci` | workflow runs, jobs, logs, annotations, artifacts, commit status |
| `review` | pull requests: diff, files, comments, review threads, reviews, merge, reactions |
| `workspace` | the local checkout, and pull requests from it |

`get_workspace_brief` is in all of them. `get_pr_context` and `triage_ci` give a whole pull request or a
failed run in one call; they are in all but `ci` (no `get_pr_context`) and `review` (no `triage_ci`).

Merging and approving is checked against the head commit that the agent has read:
[Merging what was read](merging.md).

## Resources

They are about the repository of `--repo`.

| URI | |
|---|---|
| `githarbor://workspace/brief` | local status, open pull request, CI, unresolved threads |
| `githarbor://repo/info` | metadata of the repository |
| `githarbor://pr/{number}` | a pull request with CI status, files, unresolved threads and diff |
| `githarbor://issue/{number}` | an issue with its comments |
| `githarbor://ci/latest`, `githarbor://ci/{run_id}` | failed jobs, steps, annotations, failed tests, and error-centered log excerpts |
| `githarbor://file/{git_ref}/{path}` | a file at a branch, tag or commit |

## Prompts

| Prompt | Arguments |
|---|---|
| `review-pr` | `number`, `repo`? |
| `address-pr-feedback` | `number`, `repo`? |
| `fix-ci` | `run_id`?, `branch`?, `repo`? |
| `workspace-brief` | `path`? |
