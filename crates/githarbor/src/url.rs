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

/// Host and path of an SCP-style SSH URL (`git@host:path`: no `://`, an `@` before the `:`).
fn split_scp_url(url: &str) -> Option<(&str, &str)> {
    if url.contains("://") {
        return None;
    }
    let (user_host, path) = url.split_once(':')?;
    let (_, host) = user_host.split_once('@')?;
    (!host.is_empty() && !path.is_empty()).then_some((host, path))
}

/// `raw` without a user name, password or token in it, for everything that is shown or handed out:
/// requests take their token from [`crate::http::resolve_token`], never from the URL. A query and a
/// fragment are dropped, too: they are no part of a repository URL, but may carry a token. The user
/// name of an SSH URL stays, as it is needed and no secret.
pub(crate) fn without_credentials(raw: &str) -> String {
    let trimmed = raw.trim();
    if split_scp_url(trimmed).is_some() {
        return trimmed.to_string();
    }
    match Url::parse(trimmed) {
        // A path, in which `#` and `?` may be part of a name
        Ok(url) if url.scheme() == "file" => trimmed.to_string(),
        Ok(mut url) if url.has_authority() => {
            let is_ssh = url.scheme() == "ssh";
            if url.password().is_none()
                && (is_ssh || url.username().is_empty())
                && url.query().is_none()
                && url.fragment().is_none()
            {
                return trimmed.to_string();
            }
            url.set_query(None);
            url.set_fragment(None);
            // Both fail only for a URL without a host, which has no credentials.
            let _ = url.set_password(None);
            if !is_ssh {
                let _ = url.set_username("");
            }
            url.into()
        }
        _ if crate::local::looks_like_local_path(trimmed) => trimmed.to_string(),
        // Not a valid URL, so nobody knows where the credentials end: at the last `@` at most, or
        // nowhere (`https://user:token`).
        _ => match (trimmed.rsplit_once('@'), trimmed.split_once("://")) {
            (Some((_, rest)), _) => format!("***@{}", rest.split(['?', '#']).next().unwrap_or("")),
            // Not the URL of a remote helper (`codecommit::us-east-1://repo`)
            (None, Some((scheme, _))) if !scheme.contains("::") => format!("{scheme}://***"),
            (None, _) => trimmed.to_string(),
        },
    }
}

/// Normalize SCP-style SSH URLs (`git@host:owner/repo.git`) into a parseable `Url`.
fn parse_git_url(raw: &str) -> Result<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::InvalidUrl("empty URL".into()));
    }

    if let Some((host, path)) = split_scp_url(trimmed) {
        let normalized = format!("https://{host}/{}", path.trim_start_matches('/'));
        return Url::parse(&normalized)
            .map_err(|e| Error::InvalidUrl(format!("invalid SSH URL '{trimmed}': {e}")));
    }

    let url = Url::parse(trimmed).map_err(|e| {
        Error::InvalidUrl(format!(
            "invalid URL '{}': {e}",
            without_credentials(trimmed)
        ))
    })?;

    match url.scheme() {
        "http" | "https" | "ssh" | "git" => Ok(url),
        // The scheme is not named: in `user:password@host` it is the user.
        _ => Err(Error::InvalidUrl(format!(
            "unsupported URL scheme in '{}'",
            without_credentials(trimmed)
        ))),
    }
}

/// Host names are case-insensitive, but only `http(s)` URLs are parsed into lower case.
fn canonical_default_host(host: &str) -> String {
    match host.to_ascii_lowercase().as_str() {
        "www.github.com" => "github.com".to_string(),
        "www.gitlab.com" => "gitlab.com".to_string(),
        "www.codeberg.org" => "codeberg.org".to_string(),
        "www.gitly.org" => "gitly.org".to_string(),
        // Bitbucket's SSH hosts (`bitbucket.org` itself is deprecated for SSH since 2026-10).
        "www.bitbucket.org" | "ssh.bitbucket.org" | "altssh.bitbucket.org" => {
            "bitbucket.org".to_string()
        }
        other => other.to_string(),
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

const BITBUCKET_DATA_CENTER: &str = "looks like a self-hosted Bitbucket Data Center / Server \
     instance, which is not supported; only Bitbucket Cloud (bitbucket.org) is";

/// Bitbucket Data Center / Server has another API (`/rest/api/1.0`) than Bitbucket Cloud.
pub(crate) fn bitbucket_data_center_error(host: &str) -> Error {
    Error::InvalidUrl(format!("'{host}' {BITBUCKET_DATA_CENTER}"))
}

pub(crate) fn is_bitbucket_data_center_error(err: &Error) -> bool {
    matches!(err, Error::InvalidUrl(msg) if msg.ends_with(BITBUCKET_DATA_CENTER))
}

fn ensure_bitbucket_cloud(forge: ForgeKind, host: &str, opts: &ClientOptions) -> Result<()> {
    if forge != ForgeKind::Bitbucket {
        return Ok(());
    }
    if host != "bitbucket.org" {
        return Err(bitbucket_data_center_error(host));
    }
    match opts.base_url {
        Some(ref base) if base.contains("/rest/api") => {
            Err(bitbucket_data_center_error(&without_credentials(base)))
        }
        _ => Ok(()),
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
        h if is_azure_devops_host(h) => Some(ForgeKind::AzureDevOps),
        CURSOR_ORIGIN_GIT_HOST => Some(ForgeKind::CursorOrigin),
        "source.tanstack.com" => Some(ForgeKind::TanStackSource),
        "bitbucket.org" => Some(ForgeKind::Bitbucket),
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
    if lower.starts_with("bitbucket.") {
        return Err(bitbucket_data_center_error(host));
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
        // REST paths are `/{organization}/{project}/_apis/...`, directly below the origin.
        ForgeKind::AzureDevOps => format!("{scheme}://{host_with_port}"),
        ForgeKind::CursorOrigin => {
            if is_default {
                "https://api.cursor.com/v1/origin".into()
            } else {
                format!("{scheme}://{host_with_port}/v1/origin")
            }
        }
        ForgeKind::TanStackSource => format!("{scheme}://{host_with_port}/api/v1"),
        // Cloud only: `ensure_bitbucket_cloud` refuses every other host.
        ForgeKind::Bitbucket => "https://api.bitbucket.org/2.0".into(),
    }
}

/// Azure DevOps Services hosts: `dev.azure.com`, `ssh.dev.azure.com` and the legacy
/// `{organization}.visualstudio.com` / `vs-ssh.visualstudio.com`.
fn is_azure_devops_host(lower_host: &str) -> bool {
    lower_host == "dev.azure.com"
        || lower_host == "ssh.dev.azure.com"
        || lower_host
            .strip_suffix(".visualstudio.com")
            .is_some_and(|org| !org.is_empty() && !org.contains('.'))
}

/// `(host, web_base_url, api_base_url)`: every Azure DevOps Services host is served by
/// `https://dev.azure.com`; an Azure DevOps Server keeps its own origin.
fn azure_devops_bases(
    host: &str,
    hwp: &str,
    scheme: &str,
    opts: &ClientOptions,
) -> (String, String, String) {
    let (host, web) = if is_azure_devops_host(&host.to_ascii_lowercase()) {
        ("dev.azure.com".to_string(), "https://dev.azure.com".into())
    } else {
        (host.to_string(), format!("{scheme}://{hwp}"))
    };
    let api = opts
        .base_url
        .as_deref()
        .map_or_else(|| web.clone(), |b| b.trim_end_matches('/').to_string());
    (host, web, api)
}

/// Percent-decode Azure DevOps path segments (project and repository names may hold spaces).
fn azure_devops_decode(raw: &str, segments: &[&str]) -> Result<Vec<String>> {
    segments
        .iter()
        .map(|s| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8()
                .ok()
                .map(|d| d.into_owned())
                .filter(|d| {
                    !d.trim().is_empty() && !d.contains(['/', '\\']) && d != "." && d != ".."
                })
                .ok_or_else(|| Error::InvalidUrl(format!("invalid path segment '{s}' in '{raw}'")))
        })
        .collect()
}

/// The `/{organization}[/{project}]` part in front of the first `_route` segment. A legacy host
/// names the organization itself and may add `DefaultCollection`.
fn azure_devops_prefix(raw: &str, host: &str, segments: &[&str]) -> Result<Vec<String>> {
    let is_collection = |s: &String| s.eq_ignore_ascii_case("DefaultCollection");
    let before: Vec<&str> = segments
        .iter()
        .copied()
        .take_while(|s| !s.starts_with('_'))
        .collect();
    let mut prefix = azure_devops_decode(raw, &before)?;
    if let Some(org) = host.to_ascii_lowercase().strip_suffix(".visualstudio.com") {
        if prefix.first().is_some_and(is_collection) {
            prefix.remove(0);
        }
        prefix.insert(0, org.to_string());
    }
    Ok(prefix)
}

/// Split an Azure DevOps repository URL path into `("{organization}/{project}", repository)`.
///
/// Accepts `/{org}/{project}/_git/{repo}`, the short `/{org}/_git/{repo}` (the project is named
/// like the repository), SSH `v3/{org}/{project}/{repo}`, legacy hosts and, for an Azure DevOps
/// Server, `/[{virtual directory}/]{collection}/{project}/_git/{repo}`. Names are decoded and kept
/// as written (Azure DevOps treats a `.git` suffix as part of the name).
fn azure_devops_repo_path(raw: &str, host: &str, segments: &[&str]) -> Result<(String, String)> {
    let invalid = || {
        Error::InvalidUrl(format!(
            "Azure DevOps repository URL must look like \
             'https://dev.azure.com/{{organization}}/{{project}}/_git/{{repository}}': '{raw}'"
        ))
    };
    if matches!(
        host.to_ascii_lowercase().as_str(),
        "ssh.dev.azure.com" | "vs-ssh.visualstudio.com"
    ) {
        let parts = azure_devops_decode(raw, segments)?;
        return match parts.as_slice() {
            [v3, org, project, repo] if v3 == "v3" => {
                Ok((format!("{org}/{project}"), repo.clone()))
            }
            _ => Err(invalid()),
        };
    }

    let git = segments
        .iter()
        .position(|s| *s == "_git")
        .ok_or_else(invalid)?;
    // `_git/_full/{repo}` and `_git/_optimized/{repo}` are clone variants of the same repository.
    let name = segments[git + 1..]
        .iter()
        .copied()
        .find(|s| !matches!(*s, "_full" | "_optimized"))
        .ok_or_else(invalid)?;
    let name = azure_devops_decode(raw, &[name])?.remove(0);
    let mut owner = azure_devops_prefix(raw, host, &segments[..git])?;
    let short = owner.len() == 1
        || owner
            .last()
            .is_some_and(|s| s.eq_ignore_ascii_case("DefaultCollection"));
    if short {
        owner.push(name.clone());
    }
    if owner.len() < 2 {
        return Err(invalid());
    }
    Ok((owner.join("/"), name))
}

/// Owner of an Azure DevOps URL: `{organization}` or `{organization}/{project}`.
fn azure_devops_owner_path(raw: &str, host: &str, segments: &[&str]) -> Result<String> {
    let owner = azure_devops_prefix(raw, host, segments)?;
    if owner.is_empty() {
        return Err(Error::InvalidUrl(format!(
            "owner URL missing the Azure DevOps organization: '{raw}'"
        )));
    }
    Ok(owner.join("/"))
}

/// The plain name of a TanStack Source owner: web and Git addresses spell it `@owner` (also
/// percent-encoded), API paths `owner`.
fn without_owner_mark(segment: &str) -> String {
    segment
        .strip_prefix('@')
        .or_else(|| segment.strip_prefix("%40"))
        .unwrap_or(segment)
        .to_string()
}

fn host_with_port(url: &Url) -> Result<(String, String)> {
    let raw_host = url.host_str().ok_or_else(|| {
        let shown = without_credentials(url.as_str());
        Error::InvalidUrl(format!("URL missing host: '{shown}'"))
    })?;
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

/// Scheme of the web and API base URLs. The public forges get `https` even for an `http://` URL, as
/// requests carry the token.
fn web_scheme(url: &Url, is_default_host: bool) -> &'static str {
    match url.scheme() {
        "http" if !is_default_host => "http",
        _ => "https",
    }
}

/// Parse a repository URL (HTTPS or SSH) into a [`RepoRef`].
pub fn parse_repo_url(raw: &str, opts: &ClientOptions) -> Result<RepoRef> {
    let url = rewrite_cursor_origin_web_url(parse_git_url(raw)?);
    // From here on only for error messages.
    let raw = &without_credentials(raw);
    let (host, hwp) = host_with_port(&url)?;
    let (forge, is_default_host) = detect_forge(&host, opts.forge)?;
    ensure_bitbucket_cloud(forge, &host, opts)?;
    let scheme = web_scheme(&url, is_default_host);

    let raw_path = url.path().trim_matches('/');
    let segments: Vec<&str> = raw_path.split('/').filter(|s| !s.is_empty()).collect();

    if forge == ForgeKind::AzureDevOps {
        let (owner, name) = azure_devops_repo_path(raw, &host, &segments)?;
        let (host, web_base_url, api_base_url) = azure_devops_bases(&host, &hwp, scheme, opts);
        return Ok(RepoRef {
            forge,
            host,
            api_base_url,
            web_base_url,
            owner,
            name,
            is_default_host: is_default_host && opts.base_url.is_none(),
        });
    }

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
        ForgeKind::GitHub
        | ForgeKind::Gitea
        | ForgeKind::Gitly
        | ForgeKind::GitCafe
        | ForgeKind::AzureDevOps => (segments[0].to_string(), segments[1]),
        ForgeKind::CursorOrigin => match cursor_origin_segments(&host, &segments)? {
            [owner, name, ..] => ((*owner).to_string(), *name),
            _ => {
                return Err(Error::InvalidUrl(format!(
                    "repository URL must contain owner and repo name: '{raw}'"
                )));
            }
        },
        ForgeKind::TanStackSource => (without_owner_mark(segments[0]), segments[1]),
        ForgeKind::Bitbucket => (segments[0].to_string(), segments[1]),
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
    // From here on only for error messages.
    let raw = &without_credentials(raw);
    let (host, hwp) = host_with_port(&url)?;
    let (forge, is_default_host) = detect_forge(&host, opts.forge)?;
    ensure_bitbucket_cloud(forge, &host, opts)?;
    let scheme = web_scheme(&url, is_default_host);

    let raw_path = url.path().trim_matches('/');
    let segments: Vec<&str> = raw_path.split('/').filter(|s| !s.is_empty()).collect();
    if forge == ForgeKind::AzureDevOps {
        let name = azure_devops_owner_path(raw, &host, &segments)?;
        let (host, web_base_url, api_base_url) = azure_devops_bases(&host, &hwp, scheme, opts);
        return Ok(OwnerRef {
            forge,
            host,
            api_base_url,
            web_base_url,
            name,
            is_default_host: is_default_host && opts.base_url.is_none(),
        });
    }

    if segments.is_empty() {
        return Err(Error::InvalidUrl(format!(
            "owner URL missing user/org/group name: '{raw}'"
        )));
    }

    let name = match forge {
        ForgeKind::GitLab => segments.join("/"),
        ForgeKind::GitHub
        | ForgeKind::Gitea
        | ForgeKind::Gitly
        | ForgeKind::GitCafe
        | ForgeKind::AzureDevOps => segments[0].to_string(),
        ForgeKind::CursorOrigin => cursor_origin_segments(&host, &segments)?[0].to_string(),
        ForgeKind::TanStackSource => without_owner_mark(segments[0]),
        ForgeKind::Bitbucket => segments[0].to_string(),
    };
    // `@` alone names nobody.
    if name.is_empty() {
        return Err(Error::InvalidUrl(format!("empty owner name in '{raw}'")));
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

    Ok(OwnerRef {
        forge,
        host,
        api_base_url,
        web_base_url,
        name,
        is_default_host: is_default_host && opts.base_url.is_none(),
    })
}

/// Base URL of the API that serves a repository or owner URL. Sends no request: for a host whose
/// forge is not known it is the origin of the host, where [`crate::open_auto`] looks for the API.
pub fn api_base_url(raw: &str, opts: &ClientOptions) -> Result<String> {
    if let Some(ref base) = opts.base_url {
        return Ok(base.trim_end_matches('/').to_string());
    }
    let url = rewrite_cursor_origin_web_url(parse_git_url(raw)?);
    let (host, hwp) = host_with_port(&url)?;
    Ok(match detect_forge(&host, opts.forge) {
        Ok((ForgeKind::AzureDevOps, is_default)) => {
            azure_devops_bases(&host, &hwp, web_scheme(&url, is_default), opts).2
        }
        Ok((forge, is_default)) => {
            ensure_bitbucket_cloud(forge, &host, opts)?;
            default_api_base(forge, web_scheme(&url, is_default), &hwp, is_default)
        }
        Err(_) => format!("{}://{hwp}", web_scheme(&url, false)),
    })
}

/// Extract `(scheme, host_with_port)` from a repository or owner URL for forge probing.
pub(crate) fn extract_origin(raw: &str) -> Result<(String, String)> {
    let url = parse_git_url(raw)?;
    let (_, hwp) = host_with_port(&url)?;
    let scheme = web_scheme(&url, false).to_string();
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
    fn credentials_are_removed_from_urls() {
        for (raw, shown) in [
            ("https://github.com/o/r.git", "https://github.com/o/r.git"),
            (
                "https://me:SECRET@github.com/o/r.git",
                "https://github.com/o/r.git",
            ),
            ("https://SECRET@github.com/o/r", "https://github.com/o/r"),
            ("https://:SECRET@github.com/o/r", "https://github.com/o/r"),
            (
                "https://me:SEC@RET@github.com/o/r",
                "https://github.com/o/r",
            ),
            ("https:/me:SECRET@github.com/o/r", "https://github.com/o/r"),
            (
                "http://me:SECRET@127.0.0.1:3000/o/r",
                "http://127.0.0.1:3000/o/r",
            ),
            (
                "https://source.tanstack.com/@o/r",
                "https://source.tanstack.com/@o/r",
            ),
            ("git@github.com:o/r.git", "git@github.com:o/r.git"),
            ("ssh://git@github.com:22/o/r", "ssh://git@github.com:22/o/r"),
            (
                "ssh://git:SECRET@github.com/o/r",
                "ssh://git@github.com/o/r",
            ),
            ("me:SECRET@github.com/o/r", "***@github.com/o/r"),
            ("me:SECRET@github.com:o/r", "***@github.com:o/r"),
            ("SECRET@github.com/o/r", "***@github.com/o/r"),
            (
                "https://me:SECRET@github.com:port/o/r",
                "***@github.com:port/o/r",
            ),
            (
                "https://github.com/o/r.git?access_token=SECRET#SECRET",
                "https://github.com/o/r.git",
            ),
            (
                "https://me:SECRET@github.com:port/o/r?token=SECRET",
                "***@github.com:port/o/r",
            ),
            ("https://me:SECRET%40github.com/o/r", "https://***"),
            ("https://me:SECRET", "https://***"),
            ("file:///srv/c#/r.git", "file:///srv/c#/r.git"),
            (
                "codecommit::us-east-1://repo",
                "codecommit::us-east-1://repo",
            ),
            ("/srv/git@home/r.git", "/srv/git@home/r.git"),
            ("../r.git", "../r.git"),
        ] {
            assert_eq!(without_credentials(raw), shown, "{raw}");
        }
    }

    #[test]
    fn errors_do_not_quote_credentials() {
        let opts = ClientOptions::default();
        let base = |base: &str| ClientOptions::default().with_base_url(base);
        for (url, opts) in [
            ("https://me:s3cret@github.com/onlyowner", &opts),
            ("https://me:s3cret@github.com", &opts),
            ("https://me:s3cret@gitlab.com/-/x", &opts),
            ("https://me:s3cret@github.com/o/.git", &opts),
            ("https://me:s3cret@github.com:port/o/r", &opts),
            ("https://me:s3cret@origin.cursor.com/git/o", &opts),
            ("https://me:s3cret@dev.azure.com/o/p", &opts),
            ("https://me:s3cret@dev.azure.com/o/%2F/_git/r", &opts),
            ("https://me:s3cret@git.corp.example/o/r", &opts),
            ("ftp://me:s3cret@github.com/o/r", &opts),
            ("me:s3cret@github.com/o/r", &opts),
            ("s3cret:x-oauth-basic@github.com/o/r", &opts),
            ("s3cret@github.com/o/r", &opts),
            ("https://me:s3cret%40github.com/o/r", &opts),
            ("https://me:s3cret", &opts),
            ("https://github.com/o?access_token=s3cret", &opts),
            (
                "https://bitbucket.org/o/r",
                &base("https://me:s3cret@b.example/rest/api/1.0"),
            ),
        ] {
            let err = parse_repo_url(url, opts).unwrap_err().to_string();
            assert!(!err.contains("s3cret"), "{err}");
        }
        for url in [
            "https://me:s3cret@github.com",
            "https://me:s3cret@source.tanstack.com/@",
            "https://me:s3cret@dev.azure.com",
        ] {
            let err = parse_owner_url(url, &opts).unwrap_err().to_string();
            assert!(!err.contains("s3cret"), "{err}");
        }
    }

    #[test]
    fn api_base_url_is_where_the_repository_is_opened() {
        let base = |url: &str, opts: &ClientOptions| api_base_url(url, opts).unwrap();
        let opts = ClientOptions::default();
        for url in [
            "https://github.com/o/r",
            "http://www.github.com/o/r",
            "git@github.com:o/r.git",
            "https://gitlab.com/g/s/r",
            "https://codeberg.org/o/r",
            "https://git.cafe/o/r",
            "https://acme.visualstudio.com/p/_git/r",
            "git@ssh.dev.azure.com:v3/acme/p/r",
            "https://cursor.com/codebase/o/r",
            "https://source.tanstack.com/@o/r",
            "git@bitbucket.org:o/r.git",
            "http://gitlab.corp.example:8080/o/r",
            "ssh://git@gitea.corp.example:2222/o/r",
        ] {
            let opened = parse_repo_url(url, &opts).unwrap().api_base_url;
            assert_eq!(base(url, &opts), opened, "{url}");
        }
        assert_eq!(
            base("https://github.com/o", &opts),
            "https://api.github.com"
        );
        // The forge is not known yet, the origin is.
        assert_eq!(
            base("http://git.corp.example:3000/o/r", &opts),
            "http://git.corp.example:3000"
        );
        // A Data Center is not supported: its token must not go to bitbucket.org.
        let bitbucket = ClientOptions::default().with_forge(ForgeKind::Bitbucket);
        assert!(api_base_url("https://bitbucket.corp.example/scm/p/r.git", &bitbucket).is_err());
        let mirror = opts.with_base_url("https://mirror.example/api/");
        assert_eq!(
            base("https://github.com/o/r", &mirror),
            "https://mirror.example/api"
        );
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
    fn parses_azure_devops_urls() {
        let opts = ClientOptions::default();
        for (url, owner, name) in [
            (
                "https://dev.azure.com/contoso/web/_git/app",
                "contoso/web",
                "app",
            ),
            (
                "https://contoso@dev.azure.com/contoso/My%20Project/_git/web%20app",
                "contoso/My Project",
                "web app",
            ),
            // The project is named like the repository.
            (
                "https://dev.azure.com/contoso/_git/app",
                "contoso/app",
                "app",
            ),
            (
                "https://dev.azure.com/contoso/web/_git/app/pullrequest/12?_a=files",
                "contoso/web",
                "app",
            ),
            (
                "https://dev.azure.com/contoso/web/_git/_optimized/app",
                "contoso/web",
                "app",
            ),
            (
                "git@ssh.dev.azure.com:v3/contoso/My%20Project/app",
                "contoso/My Project",
                "app",
            ),
            (
                "ssh://git@ssh.dev.azure.com/v3/contoso/web/app",
                "contoso/web",
                "app",
            ),
            (
                "contoso@vs-ssh.visualstudio.com:v3/contoso/web/app",
                "contoso/web",
                "app",
            ),
            (
                "https://contoso.visualstudio.com/web/_git/app",
                "contoso/web",
                "app",
            ),
            (
                "https://contoso.visualstudio.com/DefaultCollection/web/_git/app",
                "contoso/web",
                "app",
            ),
            (
                "https://contoso.visualstudio.com/_git/app",
                "contoso/app",
                "app",
            ),
            (
                "https://contoso.visualstudio.com/DefaultCollection/_git/app",
                "contoso/app",
                "app",
            ),
            // A suffix is part of the name.
            (
                "https://dev.azure.com/contoso/web/_git/app.git",
                "contoso/web",
                "app.git",
            ),
        ] {
            let r = parse_repo_url(url, &opts).unwrap_or_else(|e| panic!("{url}: {e}"));
            assert_eq!(r.forge, ForgeKind::AzureDevOps, "{url}");
            assert_eq!((r.owner.as_str(), r.name.as_str()), (owner, name), "{url}");
            assert_eq!(r.host, "dev.azure.com");
            assert_eq!(r.web_base_url, "https://dev.azure.com");
            assert_eq!(r.api_base_url, "https://dev.azure.com");
            assert!(r.is_default_host);
        }
        for url in [
            "https://dev.azure.com/contoso/web",
            "https://dev.azure.com/contoso/web/_build?definitionId=1",
            "https://dev.azure.com/_git/app",
            "https://dev.azure.com/contoso/web/_git",
            "https://dev.azure.com/contoso/a%2Fb/_git/app",
            "https://dev.azure.com/contoso/a%5Cb/_git/app",
            "https://dev.azure.com/contoso/web/_git/..",
            "https://dev.azure.com/contoso/web/_git/%2e%2E",
            "https://dev.azure.com/%2e%2e/%2e%2e/_git/app",
            "git@ssh.dev.azure.com:v3/contoso/%2e%2e/app",
            "git@ssh.dev.azure.com:v3/contoso/web/..",
            "git@ssh.dev.azure.com:v3/contoso/app",
        ] {
            assert!(parse_repo_url(url, &opts).is_err(), "{url}");
        }

        for segment in [".", "..", "%2e%2E", "a%2Fb", "a%5Cb", "%20", ""] {
            assert!(azure_devops_decode("", &[segment]).is_err(), "{segment}");
        }

        // Never the cloud's environment token for another host or base URL.
        let mock = opts.clone().with_base_url("http://127.0.0.1:9/");
        let r = parse_repo_url("https://dev.azure.com/contoso/web/_git/app", &mock).unwrap();
        assert_eq!(r.api_base_url, "http://127.0.0.1:9");
        assert!(!r.is_default_host);
        let on_prem = "https://tfs.corp.internal:8443/tfs/DefaultCollection/web/_git/app";
        assert!(parse_repo_url(on_prem, &opts).is_err());
        let forced = opts.clone().with_forge(ForgeKind::AzureDevOps);
        let r = parse_repo_url(on_prem, &forced).unwrap();
        assert_eq!(r.owner, "tfs/DefaultCollection/web");
        assert_eq!(r.api_base_url, "https://tfs.corp.internal:8443");
        assert!(!r.is_default_host);
        let evil = parse_repo_url("https://dev.azure.com.evil.org/a/b/_git/c", &forced).unwrap();
        assert!(!evil.is_default_host);

        for (url, name) in [
            ("https://dev.azure.com/contoso", "contoso"),
            (
                "https://dev.azure.com/contoso/My%20Project",
                "contoso/My Project",
            ),
            ("https://contoso.visualstudio.com/", "contoso"),
            (
                "https://contoso.visualstudio.com/DefaultCollection/web/_git/app",
                "contoso/web",
            ),
        ] {
            let o = parse_owner_url(url, &opts).unwrap();
            assert_eq!((o.forge, o.name.as_str()), (ForgeKind::AzureDevOps, name));
            assert!(o.is_default_host);
        }

        for alias in ["azure-devops", "azure", "azuredevops", "ado"] {
            assert_eq!(alias.parse::<ForgeKind>().unwrap(), ForgeKind::AzureDevOps);
        }
        assert_eq!(ForgeKind::AzureDevOps.to_string(), "azure-devops");
        assert_eq!(
            serde_json::to_string(&ForgeKind::AzureDevOps).unwrap(),
            "\"azure-devops\""
        );
    }

    #[test]
    fn public_forges_never_get_plain_http() {
        let opts = ClientOptions::default();
        for host in [
            "github.com",
            "gitlab.com",
            "codeberg.org",
            "gitly.org",
            "git.cafe",
            "source.tanstack.com",
            "bitbucket.org",
            "origin.cursor.com",
        ] {
            let repo = parse_repo_url(&format!("http://{host}/o/r"), &opts).unwrap();
            assert!(repo.is_default_host, "{host}");
            assert!(repo.api_base_url.starts_with("https://"), "{host}");
            assert!(repo.web_base_url.starts_with("https://"), "{host}");
            let owner = parse_owner_url(&format!("http://{host}/o"), &opts).unwrap();
            assert!(owner.api_base_url.starts_with("https://"), "{host}");
        }
        let azure = parse_repo_url("http://dev.azure.com/org/project/_git/r", &opts).unwrap();
        assert!(azure.api_base_url.starts_with("https://"));
        // A self-hosted server may have nothing else.
        let local = parse_repo_url(
            "http://git.lan:3000/o/r",
            &opts.with_forge(ForgeKind::Gitea),
        )
        .unwrap();
        assert_eq!(local.api_base_url, "http://git.lan:3000/api/v1");
    }

    #[test]
    fn host_names_are_case_insensitive_in_ssh_urls() {
        let opts = ClientOptions::default();
        for (url, host) in [
            ("ssh://git@Bitbucket.org/o/r.git", "bitbucket.org"),
            ("ssh://git@GitHub.com/o/r.git", "github.com"),
            ("ssh://git@GitLab.Example.org/o/r.git", "gitlab.example.org"),
        ] {
            assert_eq!(parse_repo_url(url, &opts).unwrap().host, host, "{url}");
        }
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
    fn parses_tanstack_source_urls_with_and_without_the_owner_mark() {
        let opts = ClientOptions::default();
        for url in [
            "https://source.tanstack.com/@TanStack/router",
            "https://source.tanstack.com/%40TanStack/router",
            "https://source.tanstack.com/TanStack/router",
            "https://source.tanstack.com/@TanStack/router.git",
            "https://source.tanstack.com/@TanStack/router/pull/7",
            "https://source.tanstack.com/@TanStack/router/issues/7",
            "https://source.tanstack.com/@TanStack/router/tree/main/docs",
            // The forge has no SSH, but the remote still names the repository.
            "git@source.tanstack.com:@TanStack/router.git",
            "git@source.tanstack.com:TanStack/router.git",
            "ssh://git@source.tanstack.com/@TanStack/router.git",
        ] {
            let r = parse_repo_url(url, &opts).unwrap();
            assert_eq!(r.forge, ForgeKind::TanStackSource, "{url}");
            assert_eq!(
                (r.owner.as_str(), r.name.as_str()),
                ("TanStack", "router"),
                "{url}"
            );
            assert_eq!(r.api_base_url, "https://source.tanstack.com/api/v1");
            assert_eq!(r.web_base_url, "https://source.tanstack.com");
            assert!(r.is_default_host);
        }
        assert!(parse_repo_url("https://source.tanstack.com/@/router", &opts).is_err());

        for url in [
            "https://source.tanstack.com/@TanStack",
            "https://source.tanstack.com/TanStack",
        ] {
            let owner = parse_owner_url(url, &opts).unwrap();
            assert_eq!(owner.forge, ForgeKind::TanStackSource);
            assert_eq!(owner.name, "TanStack");
        }
        for path in ["@", "%40", "@/router"] {
            let url = format!("https://source.tanstack.com/{path}");
            let owner = parse_owner_url(&url, &opts);
            assert!(matches!(owner, Err(Error::InvalidUrl(_))), "{url}");
        }

        // The mark belongs to this forge only.
        let gitea = opts.with_forge(ForgeKind::Gitea);
        let other = parse_repo_url("https://git.example.org/@team/app", &gitea).unwrap();
        assert_eq!(other.owner, "@team");

        for name in ["tanstack-source", "tanstack", "tanstacksource"] {
            assert_eq!(
                name.parse::<ForgeKind>().unwrap(),
                ForgeKind::TanStackSource
            );
        }
        assert_eq!(ForgeKind::TanStackSource.to_string(), "tanstack-source");
        assert_eq!(
            serde_json::to_string(&ForgeKind::TanStackSource).unwrap(),
            "\"tanstack-source\""
        );
    }

    #[test]
    fn parses_bitbucket_cloud_urls() {
        let opts = ClientOptions::default();
        for url in [
            "https://bitbucket.org/snakeyaml/snakeyaml",
            "https://bitbucket.org/snakeyaml/snakeyaml.git",
            "https://someone@bitbucket.org/snakeyaml/snakeyaml.git",
            "https://www.bitbucket.org/snakeyaml/snakeyaml/src/master/",
            "https://bitbucket.org/snakeyaml/snakeyaml/pull-requests/88",
            "git@bitbucket.org:snakeyaml/snakeyaml.git",
            "git@ssh.bitbucket.org:snakeyaml/snakeyaml.git",
            "ssh://git@altssh.bitbucket.org:443/snakeyaml/snakeyaml.git",
        ] {
            let r = parse_repo_url(url, &opts).unwrap();
            assert_eq!(r.forge, ForgeKind::Bitbucket, "{url}");
            assert_eq!(
                (r.owner.as_str(), r.name.as_str()),
                ("snakeyaml", "snakeyaml")
            );
            assert_eq!(r.host, "bitbucket.org");
            assert_eq!(r.api_base_url, "https://api.bitbucket.org/2.0");
            assert_eq!(r.web_base_url, "https://bitbucket.org", "{url}");
            assert!(r.is_default_host);
        }

        let owner = parse_owner_url("https://bitbucket.org/snakeyaml/", &opts).unwrap();
        assert_eq!(owner.forge, ForgeKind::Bitbucket);
        assert_eq!(owner.name, "snakeyaml");
        assert_eq!(owner.api_base_url, "https://api.bitbucket.org/2.0");

        assert_eq!(
            "bitbucket".parse::<ForgeKind>().unwrap(),
            ForgeKind::Bitbucket
        );
        assert_eq!("bb".parse::<ForgeKind>().unwrap(), ForgeKind::Bitbucket);
        assert_eq!(ForgeKind::Bitbucket.to_string(), "bitbucket");
        assert_eq!(
            serde_json::to_string(&ForgeKind::Bitbucket).unwrap(),
            "\"bitbucket\""
        );
    }

    #[test]
    fn refuses_bitbucket_data_center() {
        let auto = ClientOptions::default();
        let forced = ClientOptions::default().with_forge(ForgeKind::Bitbucket);
        let rest = ClientOptions::default().with_base_url("https://bitbucket.corp/rest/api/1.0");
        for (url, opts) in [
            ("https://bitbucket.corp.example/scm/team/app.git", &auto),
            ("https://git.corp.example/projects/TEAM/repos/app", &forced),
            ("https://bitbucket.org/team/app", &rest),
        ] {
            let err = parse_repo_url(url, opts).unwrap_err().to_string();
            assert!(err.contains("Data Center"), "{url}: {err}");
            let err = parse_owner_url(url, opts).unwrap_err().to_string();
            assert!(err.contains("Data Center"), "{url}: {err}");
        }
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
