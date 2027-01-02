//! Unified async client for GitHub, GitLab, Gitea/Forgejo, Gitly, GitCafe, Azure DevOps,
//! Cursor Origin, TanStack Source, and Bitbucket Cloud repositories.

pub mod ci_evidence;
#[cfg(any(feature = "gitcafe", feature = "cursor_origin"))]
mod commit_author;
mod commit_files;
#[cfg(all(test, feature = "all"))]
mod commit_files_tests;
#[cfg(any(feature = "github", feature = "gitlab"))]
mod commit_search;
pub mod composite;
#[cfg(any(
    feature = "github",
    feature = "gitlab",
    feature = "gitea",
    feature = "azure_devops"
))]
mod concurrent;
pub mod credentials;
#[cfg(feature = "diff")]
pub mod diff;
#[cfg(any(feature = "gitlab", feature = "gitea"))]
mod draft;
pub mod error;
pub mod events;
#[cfg(any(feature = "diff", feature = "gitea"))]
mod git_header;
// Every forge but Gitly uses a part of it.
#[cfg_attr(not(feature = "all"), allow(dead_code))]
mod head;
pub mod http;
pub mod local;
pub mod model;
pub mod owner;
#[cfg(all(test, feature = "all"))]
mod path_tests;
mod paths;
#[cfg(all(test, feature = "all"))]
mod pinning_tests;
pub mod providers;
pub mod repository;
// Every forge but Gitly uses a part of it.
#[cfg_attr(not(feature = "all"), allow(dead_code))]
mod review;
#[cfg(all(test, feature = "all"))]
mod review_tests;
pub mod traits;
pub mod url;
#[cfg(feature = "local")]
pub mod workspace;

use std::path::Path;
#[cfg(any(
    feature = "github",
    feature = "gitlab",
    feature = "gitea",
    feature = "gitly",
    feature = "gitcafe",
    feature = "azure_devops",
    feature = "cursor_origin",
    feature = "tanstack_source",
    feature = "bitbucket"
))]
use std::sync::Arc;

pub use ci_evidence::{
    CiLogMode, DEFAULT_ERROR_LOG_BYTES_PER_JOB, DEFAULT_ERROR_LOG_LINES_PER_JOB,
    MAX_ANNOTATIONS_PER_JOB, MAX_FAILED_TESTS_PER_JOB, excerpt_log, extract_failed_tests,
    filter_annotations, is_runner_failed, test_from_annotation, tests_from_log,
};
pub use composite::{
    CiTriage, CiTriageOpts, FailedJobSummary, PrContext, PrContextOpts, WorkspaceBrief,
    WorkspaceBriefOpts, strip_ansi_codes, tail_log, truncate_utf8_prefix,
};
pub use credentials::discover_cli_token;
pub use error::{Error, Result};
pub use events::{EventKind, EventPage, ForgeEvent, PollEventsOpts};
pub use local::resolve_local_remote;
pub use model::*;
pub use owner::Owner;
pub use repository::Repository;
pub use url::{OwnerRef, RepoRef, parse_owner_url, parse_repo_url};
#[cfg(feature = "local")]
pub use workspace::{Workspace, open_workspace, open_workspace_auto};

/// Open a remote repository from either a URL (HTTPS/SSH) or a local Git checkout path (e.g. `"."`).
pub fn open(target: &str, opts: ClientOptions) -> Result<Repository> {
    if local::looks_like_local_path(target) {
        return open_local(target, None, opts);
    }
    open_url(target, opts)
}

/// Detect the forge kind of a URL, falling back to an async version-endpoint probe for unknown
/// self-hosted hosts.
pub async fn detect_forge(raw_url: &str, opts: &ClientOptions) -> Result<ForgeKind> {
    match parse_repo_url(raw_url, opts) {
        Ok(repo_ref) => return Ok(repo_ref.forge),
        // The host is known to be unsupported: probing it cannot give a better answer.
        Err(err) if url::is_bitbucket_data_center_error(&err) => return Err(err),
        Err(_) => {}
    }
    let (scheme, hwp) = url::extract_origin(raw_url)?;
    let origin = opts
        .base_url
        .clone()
        .unwrap_or_else(|| format!("{scheme}://{hwp}"));
    http::probe_forge(&origin, opts).await
}

/// Like [`open`], but probes unknown self-hosted hosts asynchronously to auto-detect whether they
/// run GitHub Enterprise, GitLab, or Gitea/Forgejo.
pub async fn open_auto(target: &str, opts: ClientOptions) -> Result<Repository> {
    let url = if local::looks_like_local_path(target) {
        resolve_local_remote(target, None)?
    } else {
        target.to_string()
    };
    match open_url(&url, opts.clone()) {
        Ok(repo) => Ok(repo),
        Err(Error::InvalidUrl(ref msg))
            if opts.forge.is_none() && msg.starts_with("cannot infer forge for host ") =>
        {
            let forge = detect_forge(&url, &opts).await?;
            open_url(&url, opts.with_forge(forge))
        }
        Err(e) => Err(e),
    }
}

/// Open a remote repository from an HTTPS or SSH URL.
pub fn open_url(raw_url: &str, opts: ClientOptions) -> Result<Repository> {
    let repo_ref = parse_repo_url(raw_url, &opts)?;
    let opts = opts.for_api(&repo_ref.api_base_url);
    build_repository(repo_ref, &opts)
}

/// Resolve a local Git checkout directory (e.g. `"."`) to its remote URL and open the remote repository.
pub fn open_local(
    path: impl AsRef<Path>,
    remote: Option<&str>,
    opts: ClientOptions,
) -> Result<Repository> {
    let remote_url = resolve_local_remote(path, remote)?;
    open_url(&remote_url, opts)
}

/// Open a remote owner (user, organization, or group) from its URL.
pub fn open_owner(raw_url: &str, opts: ClientOptions) -> Result<Owner> {
    let owner_ref = parse_owner_url(raw_url, &opts)?;
    let opts = opts.for_api(&owner_ref.api_base_url);
    build_owner(owner_ref, &opts)
}

fn build_repository(repo_ref: RepoRef, opts: &ClientOptions) -> Result<Repository> {
    match repo_ref.forge {
        ForgeKind::GitHub => {
            #[cfg(feature = "github")]
            {
                let p = providers::github::GitHubRepository::new(repo_ref, opts)?;
                Ok(Repository::new(Arc::new(p)))
            }
            #[cfg(not(feature = "github"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "github provider (enable `github` feature)",
                    forge: ForgeKind::GitHub,
                })
            }
        }
        ForgeKind::GitLab => {
            #[cfg(feature = "gitlab")]
            {
                let p = providers::gitlab::GitLabRepository::new(repo_ref, opts)?;
                Ok(Repository::new(Arc::new(p)))
            }
            #[cfg(not(feature = "gitlab"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "gitlab provider (enable `gitlab` feature)",
                    forge: ForgeKind::GitLab,
                })
            }
        }
        ForgeKind::Gitea => {
            #[cfg(feature = "gitea")]
            {
                let p = providers::gitea::GiteaRepository::new(repo_ref, opts)?;
                Ok(Repository::new(Arc::new(p)))
            }
            #[cfg(not(feature = "gitea"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "gitea provider (enable `gitea` feature)",
                    forge: ForgeKind::Gitea,
                })
            }
        }
        ForgeKind::Gitly => {
            #[cfg(feature = "gitly")]
            {
                let p = providers::gitly::GitlyRepository::new(repo_ref, opts)?;
                Ok(Repository::new(Arc::new(p)))
            }
            #[cfg(not(feature = "gitly"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "gitly provider (enable `gitly` feature)",
                    forge: ForgeKind::Gitly,
                })
            }
        }
        ForgeKind::GitCafe => {
            #[cfg(feature = "gitcafe")]
            {
                let p = providers::gitcafe::GitCafeRepository::new(repo_ref, opts)?;
                Ok(Repository::new(Arc::new(p)))
            }
            #[cfg(not(feature = "gitcafe"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "gitcafe provider (enable `gitcafe` feature)",
                    forge: ForgeKind::GitCafe,
                })
            }
        }
        ForgeKind::AzureDevOps => {
            #[cfg(feature = "azure_devops")]
            {
                let p = providers::azure_devops::AzureDevOpsRepository::new(repo_ref, opts)?;
                Ok(Repository::new(Arc::new(p)))
            }
            #[cfg(not(feature = "azure_devops"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "azure-devops provider (enable `azure_devops` feature)",
                    forge: ForgeKind::AzureDevOps,
                })
            }
        }
        ForgeKind::CursorOrigin => {
            #[cfg(feature = "cursor_origin")]
            {
                let p = providers::cursor_origin::CursorOriginRepository::new(repo_ref, opts)?;
                Ok(Repository::new(Arc::new(p)))
            }
            #[cfg(not(feature = "cursor_origin"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "cursor-origin provider (enable `cursor_origin` feature)",
                    forge: ForgeKind::CursorOrigin,
                })
            }
        }
        ForgeKind::TanStackSource => {
            #[cfg(feature = "tanstack_source")]
            {
                let p = providers::tanstack_source::TanStackSourceRepository::new(repo_ref, opts)?;
                Ok(Repository::new(Arc::new(p)))
            }
            #[cfg(not(feature = "tanstack_source"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "tanstack_source provider (enable `tanstack_source` feature)",
                    forge: ForgeKind::TanStackSource,
                })
            }
        }
        ForgeKind::Bitbucket => {
            #[cfg(feature = "bitbucket")]
            {
                let p = providers::bitbucket::BitbucketRepository::new(repo_ref, opts)?;
                Ok(Repository::new(Arc::new(p)))
            }
            #[cfg(not(feature = "bitbucket"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "bitbucket provider (enable `bitbucket` feature)",
                    forge: ForgeKind::Bitbucket,
                })
            }
        }
    }
}

fn build_owner(owner_ref: OwnerRef, opts: &ClientOptions) -> Result<Owner> {
    match owner_ref.forge {
        ForgeKind::GitHub => {
            #[cfg(feature = "github")]
            {
                let p = providers::github::GitHubOwner::new(owner_ref, opts)?;
                Ok(Owner::new(Arc::new(p)))
            }
            #[cfg(not(feature = "github"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "github provider (enable `github` feature)",
                    forge: ForgeKind::GitHub,
                })
            }
        }
        ForgeKind::GitLab => {
            #[cfg(feature = "gitlab")]
            {
                let p = providers::gitlab::GitLabOwner::new(owner_ref, opts)?;
                Ok(Owner::new(Arc::new(p)))
            }
            #[cfg(not(feature = "gitlab"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "gitlab provider (enable `gitlab` feature)",
                    forge: ForgeKind::GitLab,
                })
            }
        }
        ForgeKind::Gitea => {
            #[cfg(feature = "gitea")]
            {
                let p = providers::gitea::GiteaOwner::new(owner_ref, opts)?;
                Ok(Owner::new(Arc::new(p)))
            }
            #[cfg(not(feature = "gitea"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "gitea provider (enable `gitea` feature)",
                    forge: ForgeKind::Gitea,
                })
            }
        }
        ForgeKind::Gitly => {
            #[cfg(feature = "gitly")]
            {
                let p = providers::gitly::GitlyOwner::new(owner_ref, opts)?;
                Ok(Owner::new(Arc::new(p)))
            }
            #[cfg(not(feature = "gitly"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "gitly provider (enable `gitly` feature)",
                    forge: ForgeKind::Gitly,
                })
            }
        }
        ForgeKind::GitCafe => {
            #[cfg(feature = "gitcafe")]
            {
                let p = providers::gitcafe::GitCafeOwner::new(owner_ref, opts)?;
                Ok(Owner::new(Arc::new(p)))
            }
            #[cfg(not(feature = "gitcafe"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "gitcafe provider (enable `gitcafe` feature)",
                    forge: ForgeKind::GitCafe,
                })
            }
        }
        ForgeKind::AzureDevOps => {
            #[cfg(feature = "azure_devops")]
            {
                let p = providers::azure_devops::AzureDevOpsOwner::new(owner_ref, opts)?;
                Ok(Owner::new(Arc::new(p)))
            }
            #[cfg(not(feature = "azure_devops"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "azure-devops provider (enable `azure_devops` feature)",
                    forge: ForgeKind::AzureDevOps,
                })
            }
        }
        ForgeKind::CursorOrigin => {
            #[cfg(feature = "cursor_origin")]
            {
                let p = providers::cursor_origin::CursorOriginOwner::new(owner_ref, opts)?;
                Ok(Owner::new(Arc::new(p)))
            }
            #[cfg(not(feature = "cursor_origin"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "cursor-origin provider (enable `cursor_origin` feature)",
                    forge: ForgeKind::CursorOrigin,
                })
            }
        }
        ForgeKind::TanStackSource => {
            #[cfg(feature = "tanstack_source")]
            {
                let p = providers::tanstack_source::TanStackSourceOwner::new(owner_ref, opts)?;
                Ok(Owner::new(Arc::new(p)))
            }
            #[cfg(not(feature = "tanstack_source"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "tanstack_source provider (enable `tanstack_source` feature)",
                    forge: ForgeKind::TanStackSource,
                })
            }
        }
        ForgeKind::Bitbucket => {
            #[cfg(feature = "bitbucket")]
            {
                let p = providers::bitbucket::BitbucketOwner::new(owner_ref, opts)?;
                Ok(Owner::new(Arc::new(p)))
            }
            #[cfg(not(feature = "bitbucket"))]
            {
                let _ = opts;
                Err(Error::NotSupported {
                    feature: "bitbucket provider (enable `bitbucket` feature)",
                    forge: ForgeKind::Bitbucket,
                })
            }
        }
    }
}
