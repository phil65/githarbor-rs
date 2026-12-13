# TypeScript / Bun / Node

```bash
npm install githarbor-rs   # or: bun add githarbor-rs
```

Prebuilt binaries with every forge and the local workspace built in.

--8<-- "README.md:typescript"

## Opening

| | |
|---|---|
| `open(target, options?)` | a repository, from a URL or a local path |
| `await openAuto(target, options?)` | the same, and asks an unknown host which forge it runs |
| `openLocal(path?, remote?, options?)` | the remote repository of a local checkout |
| `openOwner(url, options?)` | a user, organization or group |
| `openWorkspace(path?, remote?, options?)` | a local checkout together with its remote repository |
| `await openWorkspaceAuto(path?, remote?, options?)` | the same, and asks an unknown host which forge it runs |

| Option | Default | |
|---|---|---|
| `token` | | see [Tokens and hosts](authentication.md) |
| `forge` | | `"github"`, `"gitlab"`, `"gitea"`, ... for a host that cannot be recognized |
| `baseUrl` | | API base URL |
| `cliCredentials` | `true` | use the logins of `gh`, `glab`, `tea` and `src` |
| `timeoutSecs` | 30 | per request |
| `maxRetries` | 3 | for transient errors of reads |

Methods have the names of the Python and Rust ones in camelCase, and `index.d.ts` describes all of
them. Network methods return promises; what only reads the local checkout (`ws.status()`,
`ws.currentBranch()`, `ws.localDiff()`) does not. Errors are listed [here](errors.md).
