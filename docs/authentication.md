# Tokens and hosts

## Where the token comes from

The first one that is there is used:

1. the token passed explicitly (`token`, `--token`),
2. an environment variable, only for the forge's public host and without a custom base URL,
3. the login of the forge's own command line tool for exactly that host.

| Host | Environment variable | Login of |
|---|---|---|
| `github.com` | `GITHUB_TOKEN`, `GH_TOKEN` | `gh` |
| `gitlab.com` | `GITLAB_TOKEN` | `glab` |
| `codeberg.org` | `CODEBERG_TOKEN`, `FORGEJO_TOKEN` | `tea` |
| `gitea.com` | `GITEA_TOKEN` | `tea` |
| `gitly.org` | `GITLY_TOKEN` | |
| [`git.cafe`](forges/gitcafe.md) | `GITCAFE_TOKEN`, `CAFE_TOKEN` | |
| [`dev.azure.com`](forges/azure-devops.md) | `AZURE_DEVOPS_EXT_PAT` | |
| [`bitbucket.org`](forges/bitbucket.md) | `BITBUCKET_TOKEN`, `BITBUCKET_ACCESS_TOKEN`, or `BITBUCKET_API_TOKEN` (with `BITBUCKET_EMAIL`) | |
| [`origin.cursor.com`](forges/cursor-origin.md) | `CURSOR_AUTH_TOKEN` | |
| [`source.tanstack.com`](forges/tanstack-source.md) | `SRC_TOKEN` | `src` |

Where two variables are listed, the first one wins. Most forges let you read public repositories without a
token (Cursor Origin does not), with a lower request limit.

The logins are read from the configuration files of the tools. `GH_CONFIG_DIR`, `GLAB_CONFIG_DIR`,
`TEA_CONFIG_DIR` and `XDG_CONFIG_HOME` are respected. If `gh` keeps the token in the system keyring,
`gh auth token` is run. Turn all of this off with `cli_credentials=False` (Python),
`cliCredentials: false` (TypeScript), `with_cli_credentials(false)` (Rust) or `--no-cli-credentials`.

## Self-hosted forges

GitHub Enterprise, GitLab, Gitea, Forgejo, Gitly and Azure DevOps Server work under your own host:

- `open_auto()` asks an unknown host which forge it runs. The command line and the MCP server always do.
  It does not find Azure DevOps Server: pass the forge (`azure-devops`).
- `open()` sends no request, so it has to recognize the host by its name (`gitlab.*`, `gitea.*`,
  `forgejo.*`, `gitly.*`). For any other, pass the forge: `forge="gitlab"`, `--forge gitlab`.

Pass a token explicitly or log in with `gh`, `glab` or `tea`: the environment variables above are never
sent to another host.
