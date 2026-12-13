use url::Url;

use crate::error::{Error, Result};
use crate::model::{ClientOptions, ForgeKind};

/// Parsed reference to a remote repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRef {
    pub forge: ForgeKind,
    pub host: String,
    pub api_base_url: String,
    pub web_base_url: String,
    pub owner: String,
    pub name: String,
    pub is_default_host: bool,
}

/// Parsed reference to a remote owner (user, organization, or group).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerRef {
    pub forge: ForgeKind,
    pub host: String,
    pub api_base_url: String,
    pub web_base_url: String,
    pub name: String,
    pub is_default_host: bool,
}

impl OwnerRef {
    /// Build a [`RepoRef`] for a repository directly under this owner.
    pub fn repo_ref(&self, name: &str) -> RepoRef {
        self.repo_ref_with_owner(&self.name, name)
    }

    /// Build a [`RepoRef`] inheriting this owner's forge/host/base URLs with an explicit owner
    /// path (useful for nested GitLab subgroups).
    pub fn repo_ref_with_owner(&self, owner: &str, name: &str) -> RepoRef {
        RepoRef {
            forge: self.forge,
            host: self.host.clone(),
            api_base_url: self.api_base_url.clone(),
            web_base_url: self.web_base_url.clone(),
            owner: owner.to_string(),
            name: name.to_string(),
            is_default_host: self.is_default_host,
        }
    }
}

/// Normalize SCP-style SSH URLs (`git@host:owner/repo.git`) into a parseable `Url`.
fn parse_git_url(raw: &str) -> Result<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::InvalidUrl("empty URL".into()));
    }

    // Handle SCP-style `git@host:path` (no `://`, has `@` before `:`)
    if !trimmed.contains("://")
        && let Some((user_host, path)) = trimmed.split_once(':')
        && let Some((_, host)) = user_host.split_once('@')
        && !host.is_empty()
        && !path.is_empty()
    {
        let normalized = format!("https://{host}/{}", path.trim_start_matches('/'));
        return Url::parse(&normalized)
            .map_err(|e| Error::InvalidUrl(format!("invalid SSH URL '{trimmed}': {e}")));
    }

    let url = Url::parse(trimmed)
        .map_err(|e| Error::InvalidUrl(format!("invalid URL '{trimmed}': {e}")))?;

    match url.scheme() {
        "http" | "https" | "ssh" | "git" => Ok(url),
        scheme => Err(Error::InvalidUrl(format!(
            "unsupported URL scheme '{scheme}' in '{trimmed}'"
        ))),
    }
}

fn canonical_default_host(host: &str) -> String {
    match host.to_ascii_lowercase().as_str() {
        "www.github.com" => "github.com".to_string(),
        "www.gitlab.com" => "gitlab.com".to_string(),
        "www.codeberg.org" => "codeberg.org".to_string(),
        "www.gitly.org" => "gitly.org".to_string(),
        _ => host.to_string(),
    }
}

/// Cursor Origin's Git host. Its web pages live under [`CURSOR_ORIGIN_WEB_BASE`].
const CURSOR_ORIGIN_GIT_HOST: &str = "origin.cursor.com";
const CURSOR_ORIGIN_WEB_BASE: &str = "https://cursor.com/codebase";

/// Rewrite a Cursor Origin web URL (`https://cursor.com/codebase/<owner>/<repo>/...`) to the Git
/// host it belongs to, in the `/git/` form, whose prefix [`cursor_origin_segments`] strips, so that an
/// owner named `git` keeps its name. Every other cursor.com page (including Origin's own
/// `/codebase/settings/...`) is returned unchanged and not recognized as a repository.
fn rewrite_cursor_origin_web_url(url: Url) -> Url {
    let is_cursor_web = matches!(url.scheme(), "http" | "https")
        && matches!(url.host_str(), Some("cursor.com" | "www.cursor.com"));
    if !is_cursor_web {
        return url;
    }
    let rest = match url.path().trim_start_matches('/').split_once('/') {
        Some(("codebase", rest)) => rest.trim_matches('/'),
        _ => return url,
    };
    let owner = rest.split('/').next().unwrap_or_default();
    if owner.is_empty() || owner == "settings" {
        return url;
    }
    Url::parse(&format!("https://{CURSOR_ORIGIN_GIT_HOST}/git/{rest}")).unwrap_or(url)
}

/// Path segments of a Cursor Origin Git URL without the legacy `/git/` prefix, which the API's
/// `cloneUrl` still carries (`https://origin.cursor.com/git/<owner>/<repo>.git`).
fn cursor_origin_segments<'a, 's>(host: &str, segments: &'s [&'a str]) -> Result<&'s [&'a str]> {
    if matches!(
        host.to_ascii_lowercase().as_str(),
        "cursor.com" | "www.cursor.com"
    ) {
        return Err(Error::InvalidUrl(format!(
            "not a Cursor Origin page: '{host}' URLs must start with /codebase/<owner>"
        )));
    }
    match segments {
        ["git"] => Err(Error::InvalidUrl(format!(
            "'https://{CURSOR_ORIGIN_GIT_HOST}/git' names no owner"
        ))),
        ["git", rest @ ..] => Ok(rest),
        _ => Ok(segments),
    }
}

fn cursor_origin_web_base(is_default_host: bool, fallback: String) -> String {
    if is_default_host {
        CURSOR_ORIGIN_WEB_BASE.to_string()
    } else {
        fallback
    }
}

fn detect_forge(host: &str, override_forge: Option<ForgeKind>) -> Result<(ForgeKind, bool)> {
    let lower = host.to_ascii_lowercase();
    let default_host = match lower.as_str() {
        "github.com" | "www.github.com" => Some(ForgeKind::GitHub),
        "gitlab.com" | "www.gitlab.com" => Some(ForgeKind::GitLab),
        "codeberg.org" | "www.codeberg.org" | "gitea.com" => Some(ForgeKind::Gitea),
        "gitly.org" | "www.gitly.org" => Some(ForgeKind::Gitly),
        "git.cafe" => Some(ForgeKind::GitCafe),
        CURSOR_ORIGIN_GIT_HOST => Some(ForgeKind::CursorOrigin),
        _ => None,
    };

    if let Some(forge) = override_forge {
        let is_default = default_host == Some(forge);
        return Ok((forge, is_default));
    }

    if let Some(forge) = default_host {
        return Ok((forge, true));
    }

    // Well-known public self-hosted OSS instances (non-default hosts for token safety)
    match lower.as_str() {
        "salsa.debian.org" | "invent.kde.org" => return Ok((ForgeKind::GitLab, false)),
        "projects.blender.org" | "git.lix.systems" => return Ok((ForgeKind::Gitea, false)),
        _ => {}
    }

    // Best-effort heuristic for self-hosted subdomains when no explicit forge is supplied
    if lower.starts_with("gitlab.") {
        return Ok((ForgeKind::GitLab, false));
    }
    if lower.starts_with("gitea.") || lower.starts_with("forgejo.") {
        return Ok((ForgeKind::Gitea, false));
    }
    if lower.starts_with("gitly.") {
        return Ok((ForgeKind::Gitly, false));
    }

    Err(Error::InvalidUrl(format!(
        "cannot infer forge for host '{host}'; pass ClientOptions::with_forge(...) or use open_auto()"
    )))
}

fn default_api_base(
    forge: ForgeKind,
    scheme: &str,
    host_with_port: &str,
    is_default: bool,
) -> String {
    match forge {
        ForgeKind::GitHub => {
            if is_default {
                "https://api.github.com".into()
            } else {
                format!("{scheme}://{host_with_port}/api/v3")
            }
        }
        ForgeKind::GitLab => format!("{scheme}://{host_with_port}/api/v4"),
        ForgeKind::Gitea | ForgeKind::Gitly => format!("{scheme}://{host_with_port}/api/v1"),
        ForgeKind::GitCafe => format!("{scheme}://{host_with_port}/api"),
        ForgeKind::CursorOrigin => {
            if is_default {
                "https://api.cursor.com/v1/origin".into()
            } else {
                format!("{scheme}://{host_with_port}/v1/origin")
            }
        }
    }
}

fn host_with_port(url: &Url) -> Result<(String, String)> {
    let raw_host = url
        .host_str()
        .ok_or_else(|| Error::InvalidUrl(format!("URL missing host: '{url}'")))?;
    let host = canonical_default_host(raw_host);
    // Only preserve explicit ports from HTTP(S) URLs; SSH/Git ports (e.g. :22 or :2222) are not
    // the HTTPS API port.
    let preserve_port = matches!(url.scheme(), "http" | "https");
    let hwp = match (preserve_port, url.port()) {
        (true, Some(port)) => format!("{host}:{port}"),
        _ => host.clone(),
    };
    Ok((host, hwp))
}

fn web_scheme(url: &Url) -> &str {
    match url.scheme() {
        "http" => "http",
        _ => "https",
    }
}

/// Parse a repository URL (HTTPS or SSH) into a [`RepoRef`].
pub fn parse_repo_url(raw: &str, opts: &ClientOptions) -> Result<RepoRef> {
    let url = rewrite_cursor_origin_web_url(parse_git_url(raw)?);
    let (host, hwp) = host_with_port(&url)?;
    let (forge, is_default_host) = detect_forge(&host, opts.forge)?;
    let scheme = web_scheme(&url);

    let raw_path = url.path().trim_matches('/');
    let segments: Vec<&str> = raw_path.split('/').filter(|s| !s.is_empty()).collect();

    if segments.len() < 2 {
        return Err(Error::InvalidUrl(format!(
            "repository URL must contain owner and repo name: '{raw}'"
        )));
    }

    // GitLab supports nested subgroups (`group/sub/repo`); GitHub & Gitea are `owner/repo`
    // (strip trailing web UI suffixes like `/tree/main` if present).
    let (owner, name_raw) = match forge {
        ForgeKind::GitLab => {
            // Stop before GitLab's `/-/` web route separator if present.
            let clean: Vec<&str> = segments.iter().copied().take_while(|s| *s != "-").collect();
            if clean.len() < 2 {
                return Err(Error::InvalidUrl(format!(
                    "invalid GitLab repository path: '{raw}'"
                )));
            }
            let name = *clean.last().unwrap();
            let owner = clean[..clean.len() - 1].join("/");
            (owner, name)
        }
        ForgeKind::GitHub | ForgeKind::Gitea | ForgeKind::Gitly | ForgeKind::GitCafe => {
            (segments[0].to_string(), segments[1])
        }
        ForgeKind::CursorOrigin => match cursor_origin_segments(&host, &segments)? {
            [owner, name, ..] => ((*owner).to_string(), *name),
            _ => {
                return Err(Error::InvalidUrl(format!(
                    "repository URL must contain owner and repo name: '{raw}'"
                )));
            }
        },
    };

    let name = name_raw
        .strip_suffix(".git")
        .unwrap_or(name_raw)
        .to_string();
    if owner.is_empty() || name.is_empty() {
        return Err(Error::InvalidUrl(format!(
            "empty owner or repository name in '{raw}'"
        )));
    }

    let mut web_base_url = format!("{scheme}://{hwp}");
    if forge == ForgeKind::CursorOrigin {
        web_base_url = cursor_origin_web_base(is_default_host, web_base_url);
    }
    let api_base_url = opts
        .base_url
        .as_deref()
        .map(|b| b.trim_end_matches('/').to_string())
        .unwrap_or_else(|| default_api_base(forge, scheme, &hwp, is_default_host));

    Ok(RepoRef {
        forge,
        host,
        api_base_url,
        web_base_url,
        owner,
        name,
        is_default_host: is_default_host && opts.base_url.is_none(),
    })
}

/// Parse an owner (user / organization / group) URL into an [`OwnerRef`].
pub fn parse_owner_url(raw: &str, opts: &ClientOptions) -> Result<OwnerRef> {
    let url = rewrite_cursor_origin_web_url(parse_git_url(raw)?);
    let (host, hwp) = host_with_port(&url)?;
    let (forge, is_default_host) = detect_forge(&host, opts.forge)?;
    let scheme = web_scheme(&url);

    let raw_path = url.path().trim_matches('/');
    let segments: Vec<&str> = raw_path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return Err(Error::InvalidUrl(format!(
            "owner URL missing user/org/group name: '{raw}'"
        )));
    }

    let name = match forge {
        ForgeKind::GitLab => segments.join("/"),
        ForgeKind::GitHub | ForgeKind::Gitea | ForgeKind::Gitly | ForgeKind::GitCafe => {
            segments[0].to_string()
        }
        ForgeKind::CursorOrigin => cursor_origin_segments(&host, &segments)?[0].to_string(),
    };

    let mut web_base_url = format!("{scheme}://{hwp}");
    if forge == ForgeKind::CursorOrigin {
        web_base_url = cursor_origin_web_base(is_default_host, web_base_url);
    }
    let api_base_url = opts
        .base_url
        .as_deref()
        .map(|b| b.trim_end_matches('/').to_string())
        .unwrap_or_else(|| default_api_base(forge, scheme, &hwp, is_default_host));

    Ok(OwnerRef {
        forge,
        host,
        api_base_url,
        web_base_url,
        name,
        is_default_host: is_default_host && opts.base_url.is_none(),
    })
}

/// Extract `(scheme, host_with_port)` from a repository or owner URL for forge probing.
pub(crate) fn extract_origin(raw: &str) -> Result<(String, String)> {
    let url = parse_git_url(raw)?;
    let (_, hwp) = host_with_port(&url)?;
    let scheme = web_scheme(&url).to_string();
    Ok((scheme, hwp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_https_and_ssh() {
        let opts = ClientOptions::default();

        let https = parse_repo_url("https://github.com/phil65/githarbor.git", &opts).unwrap();
        assert_eq!(https.forge, ForgeKind::GitHub);
        assert_eq!(https.owner, "phil65");
        assert_eq!(https.name, "githarbor");
        assert_eq!(https.api_base_url, "https://api.github.com");
        assert!(https.is_default_host);

        let ssh = parse_repo_url("git@github.com:phil65/githarbor.git", &opts).unwrap();
        assert_eq!(ssh.forge, ForgeKind::GitHub);
        assert_eq!(ssh.owner, "phil65");
        assert_eq!(ssh.name, "githarbor");
        assert!(ssh.is_default_host);

        let ssh_scheme = parse_repo_url("ssh://git@github.com/phil65/githarbor", &opts).unwrap();
        assert_eq!(ssh_scheme.owner, "phil65");
        assert_eq!(ssh_scheme.name, "githarbor");
    }

    #[test]
    fn parses_gitlab_nested_subgroups() {
        let opts = ClientOptions::default();
        let r = parse_repo_url(
            "https://gitlab.com/org/team/subteam/project/-/issues",
            &opts,
        )
        .unwrap();
        assert_eq!(r.forge, ForgeKind::GitLab);
        assert_eq!(r.owner, "org/team/subteam");
        assert_eq!(r.name, "project");
        assert_eq!(r.api_base_url, "https://gitlab.com/api/v4");
        assert!(r.is_default_host);
    }

    #[test]
    fn parses_codeberg_as_gitea() {
        let opts = ClientOptions::default();
        let r = parse_repo_url("https://codeberg.org/forgejo/forgejo", &opts).unwrap();
        assert_eq!(r.forge, ForgeKind::Gitea);
        assert_eq!(r.owner, "forgejo");
        assert_eq!(r.name, "forgejo");
        assert_eq!(r.api_base_url, "https://codeberg.org/api/v1");
        assert!(r.is_default_host);
    }

    #[test]
    fn custom_host_requires_or_uses_override_and_disables_default_host() {
        let err = parse_repo_url(
            "https://git.corp.internal/team/app",
            &ClientOptions::default(),
        );
        assert!(err.is_err());

        let opts = ClientOptions::default().with_forge(ForgeKind::Gitea);
        let r = parse_repo_url("https://git.corp.internal/team/app", &opts).unwrap();
        assert_eq!(r.forge, ForgeKind::Gitea);
        assert_eq!(r.api_base_url, "https://git.corp.internal/api/v1");
        assert!(!r.is_default_host);

        let gitly = parse_repo_url(
            "https://gitly.example.org/alice/demo",
            &ClientOptions::default(),
        )
        .unwrap();
        assert_eq!(gitly.forge, ForgeKind::Gitly);
        assert_eq!(gitly.api_base_url, "https://gitly.example.org/api/v1");
        assert!(!gitly.is_default_host);

        let mock_opts = ClientOptions::default().with_base_url("http://127.0.0.1:9999");
        let r2 = parse_repo_url("https://github.com/a/b", &mock_opts).unwrap();
        assert_eq!(r2.api_base_url, "http://127.0.0.1:9999");
        assert!(!r2.is_default_host);
    }

    #[test]
    fn parses_gitcafe_repo_pr_issue_and_owner_urls() {
        let opts = ClientOptions::default();

        let repo = parse_repo_url("https://git.cafe/michael/spark-rs", &opts).unwrap();
        assert_eq!(repo.forge, ForgeKind::GitCafe);
        assert_eq!(repo.owner, "michael");
        assert_eq!(repo.name, "spark-rs");
        assert_eq!(repo.api_base_url, "https://git.cafe/api");
        assert_eq!(repo.web_base_url, "https://git.cafe");
        assert!(repo.is_default_host);

        for url in [
            "https://git.cafe/michael/spark-rs.git",
            "git@git.cafe:michael/spark-rs.git",
            "ssh://git@git.cafe/michael/spark-rs.git",
            "https://git.cafe/michael/spark-rs/pull/12",
            "https://git.cafe/michael/spark-rs/pulls/12",
            "https://git.cafe/michael/spark-rs/issues/39",
            "https://git.cafe/michael/spark-rs/actions/runs/actwfrun_01",
        ] {
            let r = parse_repo_url(url, &opts).unwrap();
            assert_eq!(r.forge, ForgeKind::GitCafe, "{url}");
            assert_eq!((r.owner.as_str(), r.name.as_str()), ("michael", "spark-rs"));
            assert_eq!(r.api_base_url, "https://git.cafe/api");
        }

        let owner = parse_owner_url("https://git.cafe/michael", &opts).unwrap();
        assert_eq!(owner.forge, ForgeKind::GitCafe);
        assert_eq!(owner.name, "michael");
        assert_eq!(owner.api_base_url, "https://git.cafe/api");
        assert!(owner.is_default_host);

        // Self-hosted host with an explicit forge override uses `/api` and is never a default host.
        let custom = parse_repo_url(
            "https://cafe.corp.internal/team/app",
            &ClientOptions::default().with_forge(ForgeKind::GitCafe),
        )
        .unwrap();
        assert_eq!(custom.api_base_url, "https://cafe.corp.internal/api");
        assert!(!custom.is_default_host);

        assert_eq!("gitcafe".parse::<ForgeKind>().unwrap(), ForgeKind::GitCafe);
        assert_eq!("git.cafe".parse::<ForgeKind>().unwrap(), ForgeKind::GitCafe);
        assert_eq!(ForgeKind::GitCafe.to_string(), "gitcafe");
    }

    #[test]
    fn parses_cursor_origin_git_and_web_urls() {
        let opts = ClientOptions::default();
        for url in [
            "https://origin.cursor.com/acme/rocket.git",
            "https://origin.cursor.com/acme/rocket",
            "https://x-access-token:oit_x@origin.cursor.com/acme/rocket.git",
            "https://origin.cursor.com/git/acme/rocket.git",
            "https://origin.cursor.com/acme/rocket.git/local",
            "git@origin.cursor.com:acme/rocket.git",
            "ssh://git@origin.cursor.com/acme/rocket.git",
            "https://cursor.com/codebase/acme/rocket",
            "https://www.cursor.com/codebase/acme/rocket/",
            "https://cursor.com/codebase/acme/rocket/pull/17?tab=checks#top",
            "https://cursor.com/codebase/acme/rocket/blob/main/src/lib.rs",
        ] {
            let r = parse_repo_url(url, &opts).unwrap();
            assert_eq!(r.forge, ForgeKind::CursorOrigin, "{url}");
            assert_eq!(
                (r.owner.as_str(), r.name.as_str()),
                ("acme", "rocket"),
                "{url}"
            );
            assert_eq!(r.host, "origin.cursor.com");
            assert_eq!(r.api_base_url, "https://api.cursor.com/v1/origin");
            assert_eq!(r.web_base_url, "https://cursor.com/codebase");
            assert!(r.is_default_host);
        }

        // Other cursor.com pages are not repositories, with or without a forge override.
        let forced = ClientOptions::default().with_forge(ForgeKind::CursorOrigin);
        for url in [
            "https://cursor.com/docs/origin/api",
            "https://cursor.com/codebase",
            "https://cursor.com/codebase/acme",
            "https://cursor.com/codebase/settings/apps",
            "https://cursor.com/codebases/acme/rocket",
            "https://cursor.com.evil.example/codebase/acme/rocket",
            "https://origin.cursor.com/acme",
        ] {
            assert!(parse_repo_url(url, &opts).is_err(), "{url}");
        }
        assert!(parse_repo_url("https://cursor.com/docs/origin/api", &forced).is_err());
        assert!(parse_owner_url("https://cursor.com/pricing", &forced).is_err());

        for url in [
            "https://cursor.com/codebase/acme",
            "https://origin.cursor.com/acme",
        ] {
            let owner = parse_owner_url(url, &opts).unwrap();
            assert_eq!(owner.forge, ForgeKind::CursorOrigin);
            assert_eq!(owner.name, "acme");
            assert_eq!(owner.web_base_url, "https://cursor.com/codebase");
        }

        // Web paths have no `/git/` prefix: there, `git` is an owner like any other.
        for url in [
            "https://cursor.com/codebase/git/rocket",
            "https://cursor.com/codebase/git/rocket/pull/17",
        ] {
            let r = parse_repo_url(url, &opts).unwrap();
            assert_eq!((r.owner.as_str(), r.name.as_str()), ("git", "rocket"));
            assert_eq!(parse_owner_url(url, &opts).unwrap().name, "git");
        }
        assert!(parse_owner_url("https://origin.cursor.com/git", &opts).is_err());
        assert!(parse_repo_url("https://cursor.com/codebase/git", &opts).is_err());

        // A custom API base is not the default host, so no environment token goes there.
        let custom = ClientOptions::default().with_base_url("http://127.0.0.1:9999");
        let r = parse_repo_url("https://cursor.com/codebase/acme/rocket", &custom).unwrap();
        assert!(!r.is_default_host);

        for alias in ["cursor-origin", "origin", "cursororigin", "Cursor-Origin"] {
            assert_eq!(alias.parse::<ForgeKind>().unwrap(), ForgeKind::CursorOrigin);
        }
        assert_eq!(ForgeKind::CursorOrigin.to_string(), "cursor-origin");
        assert_eq!(
            serde_json::to_string(&ForgeKind::CursorOrigin).unwrap(),
            "\"cursor-origin\""
        );
    }

    #[test]
    fn parses_owner_urls() {
        let opts = ClientOptions::default();
        let gh = parse_owner_url("https://github.com/phil65", &opts).unwrap();
        assert_eq!(gh.forge, ForgeKind::GitHub);
        assert_eq!(gh.name, "phil65");

        let gl = parse_owner_url("https://gitlab.com/org/sub", &opts).unwrap();
        assert_eq!(gl.forge, ForgeKind::GitLab);
        assert_eq!(gl.name, "org/sub");
    }

    #[test]
    fn ssh_ports_are_not_reused_as_https_api_ports_and_www_canonicalizes() {
        let opts = ClientOptions::default();

        let ssh_port =
            parse_repo_url("ssh://git@gitlab.example.com:2222/org/repo.git", &opts).unwrap();
        assert_eq!(ssh_port.forge, ForgeKind::GitLab);
        assert_eq!(ssh_port.api_base_url, "https://gitlab.example.com/api/v4");
        assert_eq!(ssh_port.web_base_url, "https://gitlab.example.com");

        let www_gl = parse_repo_url("https://www.gitlab.com/org/repo", &opts).unwrap();
        assert_eq!(www_gl.host, "gitlab.com");
        assert_eq!(www_gl.api_base_url, "https://gitlab.com/api/v4");
        assert!(www_gl.is_default_host);

        let www_cb = parse_repo_url("https://www.codeberg.org/alice/demo", &opts).unwrap();
        assert_eq!(www_cb.host, "codeberg.org");
        assert_eq!(www_cb.api_base_url, "https://codeberg.org/api/v1");
        assert!(www_cb.is_default_host);

        let gitly = parse_repo_url("https://gitly.org/alice/demo", &opts).unwrap();
        assert_eq!(gitly.forge, ForgeKind::Gitly);
        assert!(gitly.is_default_host);
    }
}
