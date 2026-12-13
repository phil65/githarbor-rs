# Command line

```bash
cargo install githarbor-cli   # or download a binary from the releases
```

[Binaries](https://github.com/phil65/githarbor-rs/releases) are there for Linux and macOS (x86-64, ARM64)
and Windows (x86-64).

--8<-- "README.md:cli"

`githarbor help` lists every command, `githarbor help <command>` its arguments. A repository is a URL or
the path of a local checkout, by default the current folder. The MCP server has [its own page](mcp.md).

## Options of every command

| Option | |
|---|---|
| `--json` | print JSON |
| `--token TOKEN` | instead of [the one that is found](authentication.md) |
| `--forge FORGE` | `github`, `gitlab`, `gitea`, `gitly`, `gitcafe`, `azure-devops`, `cursor-origin`, `tanstack-source` or `bitbucket`, for a host that cannot be recognized |
| `--base-url URL` | API base URL |
| `--no-cli-credentials` | don't use the logins of `gh`, `glab`, `tea` and `src` |
| `--http-timeout SECONDS` | per request (default 30) |
| `--max-retries N` | for transient errors of reads (default 3) |

## Exit codes

| Code | |
|---|---|
| 0 | done |
| 1 | an error; for `watch-run` also a run that failed, or that did not end within `--timeout` (default 1800 seconds) |
| 3 | [the head of the pull request is not the expected one](merging.md): read it again |
