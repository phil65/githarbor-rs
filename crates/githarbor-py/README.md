# `githarbor-rs` (Python)

Async Python bindings for [`githarbor-rs`](https://github.com/phil65/githarbor-rs) — unified client
for **GitHub**, **GitLab**, and **Gitea / Forgejo / Codeberg**, plus pure-Rust (`gix`) local
workspace augmentation.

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

    # Local checkout paired with its remote forge (via pure-Rust gix):
    ws = githarbor_rs.open_workspace(".")
    print(ws.status())
    pr = await ws.current_pr()
    print(pr)


asyncio.run(main())
```
