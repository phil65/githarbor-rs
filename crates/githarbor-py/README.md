# `githarbor-rs` (Python)

Async Python bindings for [`githarbor-rs`](https://github.com/phil65/githarbor-rs) — unified client
for **GitHub**, **GitLab**, and **Gitea / Forgejo / Codeberg**, plus pure-Rust (`gix`) local
workspace augmentation.

- **~1 ms import time** (zero Pydantic / third-party Python forge SDK overhead)
- **Async-only** backed by Tokio + `reqwest` (`rustls`)
- Typed `.pyi` stubs included (`py.typed`)

## Quickstart

```python
import asyncio
import githarbor_rs


async def main() -> None:
    repo = githarbor_rs.open("https://github.com/phil65/githarbor-rs")
    info = await repo.get_info()
    issues = await repo.list_issues(state="open")
    print(info.full_name, info.stars, len(issues))

    # Local checkout paired with its remote forge (via pure-Rust gix):
    ws = githarbor_rs.open_workspace(".")
    print(ws.status())
    pr = await ws.current_pr()
    print(pr)


asyncio.run(main())
```
