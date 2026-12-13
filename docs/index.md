# githarbor-rs

One async client for GitHub, GitLab and Gitea / Forgejo / Codeberg, plus Gitly, GitCafe, Azure DevOps,
Bitbucket Cloud, Cursor Origin and TanStack Source. Written in Rust, with native bindings for Python
and TypeScript, a command line tool and an MCP server.

=== "Python"

    ```bash
    pip install githarbor-rs   # CPython 3.14+
    ```

=== "TypeScript / Bun"

    ```bash
    npm install githarbor-rs   # or: bun add githarbor-rs
    ```

=== "Command line & MCP"

    ```bash
    cargo install githarbor-cli
    ```

    Or download a binary from the [releases](https://github.com/phil65/githarbor-rs/releases).

=== "Rust"

    ```bash
    cargo add githarbor
    ```

    GitHub, GitLab and Gitea / Forgejo are on by default; [the other forges](forges/index.md) and the
    local workspace are Cargo features.

A repository is opened by its URL or by the path of a local checkout, and has the same methods on
every forge. What a forge cannot do fails with `NotSupported`.

| Page | |
|---|---|
| [Python](python.md), [TypeScript](typescript.md), [Rust](rust.md) | the library |
| [Command line](cli.md), [MCP server](mcp.md) | for scripts and agents |
| [Tokens and hosts](authentication.md) | where tokens come from, self-hosted forges |
| [Merging what was read](merging.md), [Reviews](reviews.md) | pull requests, and what each forge guarantees |
| [Forges](forges/index.md) | what is tested, and the particulars of each |

## Highlights

--8<-- "README.md:highlights"
