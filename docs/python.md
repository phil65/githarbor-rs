# Python

```bash
pip install githarbor-rs   # or: uv add githarbor-rs
```

CPython 3.14 or newer. Every forge and the local workspace are built in.

--8<-- "README.md:python"

## Opening

| | |
|---|---|
| `open(target)` | a repository, from a URL or a local path |
| `await open_auto(target)` | the same, and asks an unknown host which forge it runs |
| `open_local(path, remote=None)` | the remote repository of a local checkout |
| `open_owner(url)` | a user, organization or group |
| `open_workspace(path, remote=None)` | a local checkout together with its remote repository |
| `await open_workspace_auto(path, remote=None)` | the same, and asks an unknown host which forge it runs |

All of them take these keyword arguments:

| Argument | Default | |
|---|---|---|
| `token` | `None` | see [Tokens and hosts](authentication.md) |
| `forge` | `None` | `"github"`, `"gitlab"`, `"gitea"`, ... for a host that cannot be recognized |
| `base_url` | `None` | API base URL |
| `cli_credentials` | `True` | use the logins of `gh`, `glab`, `tea` and `src` |
| `timeout` | 30 | seconds per request |
| `max_retries` | 3 | for transient errors of reads |

Network methods are coroutines; what only reads the local checkout (`ws.status()`,
`ws.current_branch()`, `ws.local_diff()`) is not. The package has type stubs, so an editor shows
every method and result type. Errors are listed [here](errors.md).

## Everything about a pull request, or a failed CI run, in one call

```python
ctx = await repo.pr_context(42)
print(ctx.pr.title, len(ctx.files), len(ctx.review_threads), ctx.diff_head_sha)

triage = await repo.ci_triage()  # the latest run, or run_id=...
for failed in triage.failed_jobs:
    print(failed.job.name, failed.failed_steps, failed.failed_tests, failed.log_excerpt)
```

| Result | Fields |
|---|---|
| `PrContext` | `pr`, `status`, `files`, `review_threads`, `diff`, `diff_truncated`, `diff_total_bytes`, `diff_head_sha`, `warnings` |
| `CiTriage` | `run`, `total_jobs`, `failed_job_count`, `failed_jobs`, `skipped_failed_jobs`, `warnings` |
| `WorkspaceBrief` | `status`, `pr`, `commit_status`, `unresolved_review_threads`, `ci_triage`, `warnings` |

By default the diff is cut at 64 KiB, and a triage inspects at most 5 failed jobs (a brief: 3 jobs)
in `error` mode — keeping up to 50 lines or 8 KiB ending at the first failed step's error marker,
plus filtered annotations, failed test names, and runner failure detection (`log_mode="tail"` keeps
the last 200 lines or 16 KiB). A part that could not be read is missing and named in `warnings`.
