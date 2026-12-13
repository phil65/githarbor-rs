# Rust

```bash
cargo add githarbor --features local
cargo add tokio --features macros,rt-multi-thread
```

--8<-- "README.md:rust"

`open_workspace` needs the `local` feature.

## Features

| Feature | |
|---|---|
| `github`, `gitlab`, `gitea`, `diff` | on by default |
| `gitly`, `gitcafe`, `azure_devops`, `bitbucket`, `cursor_origin`, `tanstack_source` | [the other forges](forges/index.md) |
| `diff` | `create_pull_request_from_diff` |
| `local` | `open_workspace`: branch, status and diff of a local checkout, through `gix` |
| `schema` | `schemars::JsonSchema` for the model types |
| `all` | all of them |

Options (token, forge, base URL, timeout, retries, ETag cache, user agent) are set on
[`ClientOptions`](https://docs.rs/githarbor/latest/githarbor/model/struct.ClientOptions.html).

The API reference is on [docs.rs/githarbor](https://docs.rs/githarbor). It is built with the default
features, so `open_workspace` and `Workspace` are not in it.
