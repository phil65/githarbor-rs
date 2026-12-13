# `githarbor-rs` (Python)

Async Python bindings for [`githarbor-rs`](https://github.com/phil65/githarbor-rs) — unified client
for **GitHub**, **GitLab**, **Gitea / Forgejo / Codeberg**, Gitly, GitCafe, Azure DevOps, Bitbucket
Cloud, Cursor Origin, and TanStack Source, plus pure-Rust (`gix`) local workspace augmentation. See the
[support table](https://github.com/phil65/githarbor-rs#forges) for what is tested.

- **< 1 ms import time** (zero Pydantic / third-party Python forge SDK overhead)
- **Async-only** backed by Tokio + `reqwest` (`rustls`)
- **Host-scoped CLI credential discovery** from `gh`, `glab`, and `tea` auth configs (disable with `cli_credentials=False`)
- Typed `.pyi` stubs included (`py.typed`)

## Installation

```bash
uv add githarbor-rs
# or
pip install githarbor-rs
```

## Quickstart

```python
import asyncio
import githarbor_rs


async def main() -> None:
    repo = await githarbor_rs.open_auto("https://github.com/phil65/githarbor-rs")
    info = await repo.get_info()
    issues = await repo.search_issues("Gitly")
    hits = await repo.search_code("resolve_token", extension="rs")
    print(info.full_name, info.stars, len(issues), len(hits))

    # Upload a release asset from disk or raw bytes:
    # await repo.upload_release_asset_file("v0.2.0", "dist/app.tar.gz")

    # Agent-native composite views (parallel fan-out, token-budgeted):
    # ctx = await repo.pr_context(42)          # PR + CI status + files + unresolved threads + diff
    # triage = await repo.ci_triage()          # failing jobs + failed steps + ANSI-stripped log tails

    # Local checkout paired with its remote forge (via pure-Rust gix):
    ws = githarbor_rs.open_workspace(".")
    brief = await ws.brief()  # local status + open PR + CI status + unresolved threads + CI triage
    print(brief.status, brief.pr)


asyncio.run(main())
```
