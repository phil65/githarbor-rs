# Errors

| Rust (`Error::`) | Python | |
|---|---|---|
| `Auth` | `AuthError` | the token is missing, invalid or not allowed to do this |
| `RateLimited` | `RateLimitError` | in Rust with the time of the reset, `reset_at`, when the forge tells |
| `NotFound` | `NotFoundError` | also what many forges answer for a private repository without a token |
| `Validation`, `InvalidUrl`, `Diff` | `ValidationError` | the arguments, the URL or the diff, or the forge refuses: a pull request cannot be merged, a diff is too large |
| `NotSupported` | `NotSupportedError` | the forge cannot do this |
| `HeadMoved` | `HeadMovedError` | [the pull request or branch has new commits](merging.md); `expected`, `actual` |
| `PartialReview` | `PartialReviewError` | [a review was written only in part](reviews.md) |
| `Http`, `Decode`, `Io`, `LocalGit` | `GitHarborError` | connection, unexpected answer, files, the local checkout |

In Python, all of them derive from `GitHarborError`.

In TypeScript, an error has the message and one of three values of `code`: `"InvalidArg"` for what is a
`ValidationError` in Python, `"Cancelled"` for a moved head, `"GenericFailure"` for everything else.

`repo.capabilities` (Rust: `repo.capabilities()`) says beforehand whether a forge has workflows, releases,
languages, code search, commit search, line comments on reviews, and pull requests from a diff.
