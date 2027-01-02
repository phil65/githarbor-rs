use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use reqwest::header::{ETAG, HeaderMap, HeaderName, HeaderValue, IF_NONE_MATCH, RETRY_AFTER};

/// RFC 3986 unreserved characters (`-`, `_`, `.`, `~`) remain unencoded; everything else
/// (including `/`, spaces, `#`, `?`) is percent-encoded for safe path-segment interpolation.
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// GitLab Rails router treats trailing `.ext` on path segments as a format extension unless `.`
/// is percent-encoded (`%2E`).
const GITLAB_PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'~');

/// Percent-encode a single URL path segment. `.` and `..` cannot be escaped: a request to a path with
/// one of them is refused by [`HttpClient`] (preserves `-`, `_`, `.`, `~`; encodes `/`).
pub fn encode_segment(s: &str) -> String {
    utf8_percent_encode(s, PATH_SEGMENT).to_string()
}

/// Percent-encode a single GitLab URL path segment (also encodes `.` as `%2E`).
pub fn encode_gitlab_segment(s: &str) -> String {
    utf8_percent_encode(s, GITLAB_PATH_SEGMENT).to_string()
}

/// The value of a qualifier (`label:...`) in GitHub's search syntax, so that it stays one value.
#[cfg_attr(
    not(any(feature = "github", feature = "tanstack_source")),
    allow(dead_code)
)]
pub(crate) fn search_value(value: &str) -> String {
    if value.contains('"') {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else if value.contains(char::is_whitespace) {
        format!("\"{value}\"")
    } else {
        value.to_string()
    }
}

/// Percent-encode a `/` separated file path segment-by-segment. [`HttpClient`] refuses `.` and `..`.
pub fn encode_file_path(path: &str) -> String {
    path.trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}
use reqwest::{Method, Response, StatusCode};
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;

/// Lenient deserializer for optional RFC 3339 timestamps.
///
/// Real Git commits can contain out-of-range timestamps (e.g. year 292277024627) that overflow
/// `chrono::DateTime`; returning `Ok(None)` avoids failing an entire list response over one bad date.
pub fn deserialize_opt_datetime<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<DateTime<Utc>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Option<String> = Option::deserialize(deserializer)?;
    Ok(raw.and_then(|s| {
        DateTime::parse_from_rfc3339(&s)
            .ok()
            .map(|dt| dt.with_timezone(&Utc))
    }))
}

use crate::error::{Error, Result};
use crate::model::{ClientOptions, ForgeKind, RateLimit};
use crate::url::without_credentials;

const DEFAULT_USER_AGENT: &str = concat!("githarbor-rs/", env!("CARGO_PKG_VERSION"));

/// Authorization header convention used by each forge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthScheme {
    /// `Authorization: Bearer <token>` (GitHub)
    Bearer,
    /// `PRIVATE-TOKEN: <token>` (GitLab)
    PrivateToken,
    /// `Authorization: token <token>` (Gitea / Forgejo)
    Token,
    /// `Authorization: Basic <base64(token)>`, where the token is a `user:password` pair
    Basic,
}

/// Bitbucket API token from its environment variable pair: `email:token` (sent as Basic auth) when
/// `BITBUCKET_EMAIL` is set, the bare token (sent as Bearer) otherwise.
fn bitbucket_api_token(var: impl Fn(&str) -> Option<String>) -> Option<SecretString> {
    let read = |name: &str| {
        var(name)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let token = read("BITBUCKET_API_TOKEN")?;
    Some(SecretString::from(match read("BITBUCKET_EMAIL") {
        Some(email) => format!("{email}:{token}"),
        None => token,
    }))
}

/// Resolve an API token from explicit options, default-host environment variables,
/// or host-scoped CLI credential configs (`gh`, `glab`, `tea`, `src`).
///
/// Safety guarantees:
/// - Explicit `opts.token` always wins.
/// - Default env tokens (`GITHUB_TOKEN`, `GITLAB_TOKEN`, etc.) are never sent to custom hosts.
/// - CLI credential discovery is strictly keyed by the effective destination host (from
///   `opts.base_url` when set, otherwise `host`), preventing cross-host token leakage.
pub fn resolve_token(
    forge: ForgeKind,
    host: &str,
    is_default_host: bool,
    opts: &ClientOptions,
) -> Option<SecretString> {
    if let Some(ref token) = opts.token {
        return Some(token.clone());
    }

    if is_default_host && opts.base_url.is_none() {
        let lower_host = host.to_ascii_lowercase();
        let env_vars: &[&str] = match forge {
            ForgeKind::GitHub => &["GITHUB_TOKEN", "GH_TOKEN"],
            ForgeKind::GitLab => &["GITLAB_TOKEN"],
            ForgeKind::Gitea => match lower_host.as_str() {
                "codeberg.org" | "www.codeberg.org" => &["CODEBERG_TOKEN", "FORGEJO_TOKEN"],
                "gitea.com" | "www.gitea.com" => &["GITEA_TOKEN"],
                _ => &[],
            },
            ForgeKind::Gitly => &["GITLY_TOKEN"],
            ForgeKind::GitCafe => &["GITCAFE_TOKEN", "CAFE_TOKEN"],
            ForgeKind::AzureDevOps => &["AZURE_DEVOPS_EXT_PAT"],
            // The `origin` CLI's variable for a ready Bearer token. Its `CURSOR_API_KEY` is not
            // one: the CLI exchanges it, Origin rejects it.
            ForgeKind::CursorOrigin => &["CURSOR_AUTH_TOKEN"],
            ForgeKind::TanStackSource => {
                src_env_vars(std::env::var("SRC_HOST").ok().as_deref(), &lower_host)
            }
            ForgeKind::Bitbucket => &["BITBUCKET_TOKEN", "BITBUCKET_ACCESS_TOKEN"],
        };

        for var in env_vars {
            if let Ok(val) = std::env::var(var) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Some(SecretString::from(trimmed.to_string()));
                }
            }
        }
        if forge == ForgeKind::Bitbucket
            && let Some(token) = bitbucket_api_token(|name| std::env::var(name).ok())
        {
            return Some(token);
        }
    }

    if opts.cli_credentials {
        let effective_host = match opts.base_url {
            Some(ref base) => cli_host(forge, base),
            None => Some(host.to_string()),
        };
        if let Some(target_host) = effective_host
            && let Some(token) = crate::credentials::discover_cli_token(forge, &target_host)
        {
            return Some(token);
        }
    }

    None
}

/// The host of `base_url` as the forge's CLI names it in its logins. Only the `src` CLI keeps the
/// port, and has a login of its own for each.
pub(crate) fn cli_host(forge: ForgeKind, base_url: &str) -> Option<String> {
    let url = url::Url::parse(base_url).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) if forge == ForgeKind::TanStackSource => format!("{host}:{port}"),
        _ => host.to_string(),
    })
}

/// `SRC_TOKEN` if `host` is the one it is for: like for the `src` CLI, that is `SRC_HOST`, or
/// `source.tanstack.com` when that is not set.
fn src_env_vars(src_host: Option<&str>, host: &str) -> &'static [&'static str] {
    let named = src_host
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .unwrap_or("source.tanstack.com");
    if named.eq_ignore_ascii_case(host) {
        &["SRC_TOKEN"]
    } else {
        &[]
    }
}

const MAX_ETAG_ENTRIES: usize = 256;
const MAX_ETAG_BYTES: usize = 16 * 1024 * 1024;
const MAX_ETAG_ENTRY_BYTES: usize = 2 * 1024 * 1024;
const MAX_RETRY_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone)]
struct CachedEntry {
    etag: String,
    body: String,
    headers: HeaderMap,
    size_bytes: usize,
    last_used: u64,
}

/// Bounded in-memory ETag cache with LRU eviction and a total byte budget.
struct EtagCache {
    entries: HashMap<String, CachedEntry>,
    total_bytes: usize,
    clock: u64,
    max_entries: usize,
    max_bytes: usize,
    max_entry_bytes: usize,
}

impl EtagCache {
    fn new(max_entries: usize, max_bytes: usize, max_entry_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            clock: 0,
            max_entries,
            max_bytes,
            max_entry_bytes,
        }
    }

    fn get(&mut self, key: &str) -> Option<CachedEntry> {
        let entry = self.entries.get_mut(key)?;
        self.clock = self.clock.wrapping_add(1);
        entry.last_used = self.clock;
        Some(entry.clone())
    }

    fn insert(&mut self, key: String, etag: String, body: String, headers: HeaderMap) {
        let size_bytes = key.len() + etag.len() + body.len();
        if size_bytes > self.max_entry_bytes || size_bytes > self.max_bytes || self.max_entries == 0
        {
            return;
        }
        if let Some(prev) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.size_bytes);
        }
        while self.entries.len() >= self.max_entries
            || self.total_bytes.saturating_add(size_bytes) > self.max_bytes
        {
            let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.size_bytes);
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.total_bytes = self.total_bytes.saturating_add(size_bytes);
        self.entries.insert(
            key,
            CachedEntry {
                etag,
                body,
                headers,
                size_bytes,
                last_used: self.clock,
            },
        );
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    #[cfg(test)]
    fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }
}

/// What a client does with a redirect to another origin than that of the request.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CrossOrigin {
    /// Follow it: for requests without credentials.
    Follow,
    /// Return it as the response: [`HttpClient::send`] goes on without credentials.
    Stop,
    /// Fail.
    Refuse,
}

/// Build the redirect-following client.
///
/// `stop_at_sign_in` is for [`HttpClient::with_sign_in_detection`] only: a redirect to a sign-in
/// page is then returned as the response instead of being followed.
fn build_client(
    user_agent: &str,
    timeout: Duration,
    cross_origin: CrossOrigin,
    stop_at_sign_in: bool,
) -> Result<reqwest::Client> {
    // Never leave this to `reqwest`: it strips `Authorization` only for the first request to
    // another origin and sends it again after a second redirect there, and it never strips custom
    // headers like GitLab's `PRIVATE-TOKEN`.
    let redirect_policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        if stop_at_sign_in && is_sign_in_url(attempt.url()) {
            return attempt.stop();
        }
        if cross_origin != CrossOrigin::Follow
            && let Some(prev) = attempt.previous().last()
            && prev.origin() != attempt.url().origin()
        {
            if cross_origin == CrossOrigin::Stop {
                return attempt.stop();
            }
            let msg = format!(
                "refusing cross-origin redirect with credentials: {} -> {}",
                prev.origin().ascii_serialization(),
                attempt.url().origin().ascii_serialization()
            );
            return attempt.error(msg);
        }
        attempt.follow()
    });
    Ok(reqwest::Client::builder()
        .user_agent(user_agent)
        .timeout(timeout)
        .redirect(redirect_policy)
        .build()?)
}

/// Shared HTTP client used by all remote forge providers.
#[derive(Clone)]
pub struct HttpClient {
    client: reqwest::Client,
    /// Follows every redirect: only for requests without credentials.
    anonymous_client: Arc<OnceLock<reqwest::Client>>,
    no_redirect_client: Arc<OnceLock<reqwest::Client>>,
    user_agent: String,
    timeout: Duration,
    base_url: String,
    slash_at_end: bool,
    auth_scheme: AuthScheme,
    token: Option<SecretString>,
    extra_headers: HeaderMap,
    max_retries: u32,
    base_backoff: Duration,
    last_rate_limit: Arc<RwLock<Option<RateLimit>>>,
    etag_cache: Option<Arc<RwLock<EtagCache>>>,
    sign_in_detection: bool,
}

impl HttpClient {
    pub fn new(
        base_url: impl Into<String>,
        auth_scheme: AuthScheme,
        token: Option<SecretString>,
        extra_headers: HeaderMap,
        opts: &ClientOptions,
    ) -> Result<Self> {
        let user_agent = opts
            .user_agent
            .as_deref()
            .unwrap_or(DEFAULT_USER_AGENT)
            .to_string();
        let cross_origin = cross_origin_redirects(auth_scheme, token.is_some());
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let client = build_client(&user_agent, opts.timeout, cross_origin, false)?;

        Ok(Self {
            client,
            anonymous_client: Arc::new(OnceLock::new()),
            no_redirect_client: Arc::new(OnceLock::new()),
            user_agent,
            timeout: opts.timeout,
            base_url,
            slash_at_end: false,
            auth_scheme,
            token,
            extra_headers,
            max_retries: opts.max_retries,
            base_backoff: Duration::from_millis(200),
            last_rate_limit: Arc::new(RwLock::new(None)),
            etag_cache: opts.etag_cache.then(|| {
                Arc::new(RwLock::new(EtagCache::new(
                    MAX_ETAG_ENTRIES,
                    MAX_ETAG_BYTES,
                    MAX_ETAG_ENTRY_BYTES,
                )))
            }),
            sign_in_detection: false,
        })
    }

    /// Report a redirect to a sign-in page (`.../_signin`), or a `203` HTML page, as
    /// [`Error::Auth`].
    ///
    /// Azure DevOps answers calls without (valid) credentials this way instead of with a `401`.
    pub fn with_sign_in_detection(mut self) -> Result<Self> {
        let cross_origin = cross_origin_redirects(self.auth_scheme, self.token.is_some());
        self.client = build_client(&self.user_agent, self.timeout, cross_origin, true)?;
        self.anonymous_client = Arc::new(OnceLock::new());
        self.sign_in_detection = true;
        Ok(self)
    }

    /// For a forge with routes to write to that end with a slash. Elsewhere it means that the name
    /// after it is empty, and some servers then take the route without it.
    #[cfg_attr(not(feature = "gitcafe"), allow(dead_code))]
    pub(crate) fn with_slash_at_end(mut self) -> Self {
        self.slash_at_end = true;
        self
    }

    /// The same client (credentials, caches, retries) for another base URL.
    ///
    /// This deliberately sends the credentials to `base_url`: only use it for a fixed, trusted
    /// origin of the same service, never for a URL taken from a response without checking it.
    #[must_use]
    pub fn for_base_url(&self, base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            ..self.clone()
        }
    }

    fn check_sign_in(&self, resp: &Response) -> Result<()> {
        if self.sign_in_detection && is_sign_in_response(resp) {
            return Err(Error::Auth(
                "the server asked for a sign-in: the token is missing, invalid or expired, or the \
                 resource does not exist for anonymous users"
                    .into(),
            ));
        }
        Ok(())
    }

    fn anonymous_client(&self) -> Result<&reqwest::Client> {
        if let Some(c) = self.anonymous_client.get() {
            return Ok(c);
        }
        let built = build_client(
            &self.user_agent,
            self.timeout,
            CrossOrigin::Follow,
            self.sign_in_detection,
        )?;
        let _ = self.anonymous_client.set(built);
        Ok(self.anonymous_client.get().expect("just initialized"))
    }

    /// Send a request of `self.client`. A redirect of a `GET` to another origin (such as GitHub's
    /// job logs in Azure Blob Storage) is followed without credentials, here and at every further
    /// redirect.
    async fn send(
        &self,
        req: reqwest::RequestBuilder,
        extra_req_headers: Option<&HeaderMap>,
    ) -> Result<Response> {
        let (client, req) = req.build_split();
        let req = req?;
        let method = req.method().clone();
        if method != Method::GET && method != Method::HEAD {
            return self.send_write(req).await;
        }
        let start = Instant::now();
        let resp = client.execute(req).await?;
        let Some(target) = redirect_target(&resp) else {
            return Ok(resp);
        };
        if self.sign_in_detection && is_sign_in_url(&target) {
            return Ok(resp);
        }
        let req = self
            .anonymous_client()?
            .request(method, target)
            .timeout(self.timeout.saturating_sub(start.elapsed()));
        // The URL is left out of the error: that of a storage is often signed, thus a secret.
        self.apply_headers(req, extra_req_headers, false)
            .send()
            .await
            .map_err(|e| Error::Http(e.without_url()))
    }

    /// Send a request that writes. It only follows its endpoint to a new address, and keeps its
    /// method and body on the way: after a `301` or `302`, HTTP clients turn a `POST` into a `GET`,
    /// whose answer would pass for a success although nothing was written.
    async fn send_write(&self, mut req: reqwest::Request) -> Result<Response> {
        let client = self.no_redirect_client()?;
        let start = Instant::now();
        let (method, asked) = (req.method().clone(), req.url().clone());
        let base_len = Url::parse(&self.base_url).map_or(0, |base| path_names(&base).len());
        for _ in 0..10 {
            let next = req.try_clone();
            let resp = client.execute(req).await?;
            let Some(target) = redirect_target(&resp) else {
                return Ok(resp);
            };
            if self.sign_in_detection && is_sign_in_url(&target) {
                return Ok(resp);
            }
            let origin = |url: &Url| url.origin().ascii_serialization();
            if origin(&asked) != origin(&target) {
                let (from, to) = (origin(&asked), origin(&target));
                return Err(Error::Validation(format!(
                    "refusing cross-origin redirect of a {method} request: {from} -> {to}"
                )));
            }
            // `303` is the address of an answer, not of the endpoint.
            let moved = resp.status() != StatusCode::SEE_OTHER
                && is_same_endpoint(&asked, &target, base_len);
            let (true, Some(again)) = (moved, next) else {
                let (from, to) = (asked.path(), target.path());
                return Err(Error::Validation(format!(
                    "refusing redirect of a {method} request to another endpoint: {from} -> {to}"
                )));
            };
            req = again;
            *req.url_mut() = target;
            *req.timeout_mut() = Some(self.timeout.saturating_sub(start.elapsed()));
        }
        Err(Error::Validation(format!(
            "too many redirects from '{}'",
            asked.path()
        )))
    }

    fn no_redirect_client(&self) -> Result<&reqwest::Client> {
        if let Some(c) = self.no_redirect_client.get() {
            return Ok(c);
        }
        let built = reqwest::Client::builder()
            .user_agent(&self.user_agent)
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let _ = self.no_redirect_client.set(built);
        Ok(self.no_redirect_client.get().expect("just initialized"))
    }

    #[cfg(test)]
    pub(crate) fn with_base_backoff(mut self, d: Duration) -> Self {
        self.base_backoff = d;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_etag_limits(
        mut self,
        max_entries: usize,
        max_bytes: usize,
        max_entry_bytes: usize,
    ) -> Self {
        self.etag_cache = Some(Arc::new(RwLock::new(EtagCache::new(
            max_entries,
            max_bytes,
            max_entry_bytes,
        ))));
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn last_rate_limit(&self) -> Option<RateLimit> {
        *self.last_rate_limit.read().ok()?
    }

    /// The URL as it is written. [`Self::request_url`] is the one to send a request to.
    fn join_url(&self, path_or_url: &str) -> String {
        if is_absolute(path_or_url) {
            path_or_url.to_string()
        } else {
            let path = path_or_url.strip_prefix('/').unwrap_or(path_or_url);
            format!("{}/{path}", self.base_url)
        }
    }

    /// The URL of a request, or an error when it would go to another endpoint than the one that is
    /// written there.
    ///
    /// URL parsers and servers resolve `..`, also as `%2e%2e`, and some servers skip empty names. A
    /// name from outside that is one of these would move a request, so every request has to pass here.
    fn request_url(&self, method: &Method, path_or_url: &str) -> Result<String> {
        let url = self.join_url(path_or_url);
        let refuse = |why: &str| {
            let shown = without_credentials(path_or_url);
            Err(Error::Validation(format!(
                "refusing a request to '{}': {why}",
                shown.escape_debug()
            )))
        };
        let path = path_of(&url);
        let mut names = path.split('/').map(|name| percent_decode_str(name));
        if names.any(|name| has_relative_name(&name.decode_utf8_lossy())) {
            return refuse("a name in it is '.' or '..', which leads to another endpoint");
        }
        if !is_absolute(path_or_url) {
            let asked = path_or_url.strip_prefix('/').unwrap_or(path_or_url);
            let asked = asked.split('?').next().unwrap_or_default();
            if asked.contains('#') {
                return refuse("'#' must be percent-encoded");
            }
            let reads = *method == Method::GET || *method == Method::HEAD;
            let (inner, last) = asked.rsplit_once('/').unwrap_or(("-", asked));
            let last_is_missing =
                last.is_empty() && !asked.is_empty() && !reads && !self.slash_at_end;
            if inner.split('/').any(str::is_empty) || last_is_missing {
                return refuse("a name in it is empty");
            }
        }
        // Whatever else the parser changes, such as `\` and line breaks.
        let parsed = Url::parse(&url).map_err(|e| {
            Error::InvalidUrl(format!("invalid URL '{}': {e}", without_credentials(&url)))
        })?;
        let same = percent_decode_str(parsed.path()).eq(percent_decode_str(path));
        if !same && !(path.is_empty() && parsed.path() == "/") {
            return refuse("it has characters that must be percent-encoded");
        }
        Ok(url)
    }

    /// Whether something can be written at `path`, before another request that belongs to it.
    #[cfg_attr(not(feature = "gitlab"), allow(dead_code))]
    pub(crate) fn check_path(&self, path: &str) -> Result<()> {
        self.request_url(&Method::POST, path).map(|_| ())
    }

    fn apply_headers(
        &self,
        mut req: reqwest::RequestBuilder,
        overrides: Option<&HeaderMap>,
        include_auth: bool,
    ) -> reqwest::RequestBuilder {
        for (name, value) in &self.extra_headers {
            if overrides.is_some_and(|o| o.contains_key(name)) {
                continue;
            }
            req = req.header(name, value);
        }
        if let Some(hdrs) = overrides {
            for (name, value) in hdrs {
                req = req.header(name, value);
            }
        }
        if include_auth && let Some(ref secret) = self.token {
            let raw = secret.expose_secret();
            let (header_name, header_val) = match self.auth_scheme {
                AuthScheme::Bearer => ("Authorization", format!("Bearer {raw}")),
                AuthScheme::PrivateToken => ("PRIVATE-TOKEN", raw.to_string()),
                AuthScheme::Token => ("Authorization", format!("token {raw}")),
                AuthScheme::Basic => {
                    let (user, password) = raw.split_once(':').unwrap_or((raw, ""));
                    return req.basic_auth(user, Some(password));
                }
            };
            if let Ok(mut hv) = HeaderValue::from_str(&header_val) {
                hv.set_sensitive(true);
                req = req.header(header_name, hv);
            } else {
                req = req.header(header_name, header_val);
            }
        }
        req
    }

    fn record_rate_limit(&self, headers: &HeaderMap) {
        if let Some(rl) = parse_rate_limit_headers(headers)
            && let Ok(mut guard) = self.last_rate_limit.write()
        {
            *guard = Some(rl);
        }
    }

    /// Execute an HTTP request with retry handling for idempotent `GET` requests.
    ///
    /// Credentials are only attached when the resolved URL shares origin with `self.base_url`.
    async fn send_raw(
        &self,
        method: Method,
        path_or_url: &str,
        query: &[(&str, String)],
        json_body: Option<&serde_json::Value>,
        extra_req_headers: Option<&HeaderMap>,
    ) -> Result<Response> {
        self.send_with_retries(
            method,
            path_or_url,
            query,
            json_body,
            extra_req_headers,
            false,
        )
        .await
    }

    /// `leave_origin`: follow redirects of a `GET` with [`Self::follow_redirects`].
    async fn send_with_retries(
        &self,
        method: Method,
        path_or_url: &str,
        query: &[(&str, String)],
        json_body: Option<&serde_json::Value>,
        extra_req_headers: Option<&HeaderMap>,
        leave_origin: bool,
    ) -> Result<Response> {
        let url = self.request_url(&method, path_or_url)?;
        let include_auth = same_origin(&self.base_url, &url);
        let idempotent = method == Method::GET || method == Method::HEAD;
        let max_attempts = if idempotent {
            self.max_retries.saturating_add(1)
        } else {
            1
        };

        for attempt in 0..max_attempts {
            let sent = if leave_origin {
                self.follow_redirects(&url, query, extra_req_headers).await
            } else {
                let mut req = self.client.request(method.clone(), &url);
                req = self.apply_headers(req, extra_req_headers, include_auth);
                if !query.is_empty() {
                    req = req.query(query);
                }
                if let Some(body) = json_body {
                    req = req.json(body);
                }
                self.send(req, extra_req_headers).await
            };
            let resp = match sent {
                Ok(r) => r,
                Err(Error::Http(err))
                    if idempotent && attempt + 1 < max_attempts && is_retryable_err(&err) =>
                {
                    tokio::time::sleep(self.backoff_for(attempt, None)).await;
                    continue;
                }
                Err(err) => return Err(err),
            };

            if !leave_origin {
                self.record_rate_limit(resp.headers());
            }
            self.check_sign_in(&resp)?;
            let status = resp.status();

            if status.is_success() || status == StatusCode::NOT_MODIFIED {
                return Ok(resp);
            }

            if idempotent && attempt + 1 < max_attempts {
                let is_rate_limit = is_retryable_rate_limit(status, resp.headers());
                if is_rate_limit || is_retryable_status(status) {
                    let retry_after = parse_retry_after(resp.headers());
                    if is_rate_limit && retry_after.is_some_and(|d| d > MAX_RETRY_WAIT) {
                        // Quota reset is further out than our retry cap; fail fast with RateLimited
                        // rather than sleeping repeatedly on an exhausted window.
                        return Err(map_error_response(resp).await);
                    }
                    let wait = self.backoff_for(attempt, retry_after);
                    tracing::debug!(%url, %status, attempt, ?wait, "retrying forge request");
                    tokio::time::sleep(wait).await;
                    continue;
                }
            }

            return Err(map_error_response(resp).await);
        }

        unreachable!("loop returns on final attempt")
    }

    fn cache_key(&self, path: &str, query: &[(&str, String)]) -> String {
        let mut key = self.join_url(path);
        if !query.is_empty() {
            key.push('?');
            let encoded = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(query.iter().map(|(k, v)| (*k, v.as_str())))
                .finish();
            key.push_str(&encoded);
        }
        key
    }

    fn backoff_for(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        if let Some(d) = retry_after {
            return d.min(MAX_RETRY_WAIT);
        }
        let mult = 1u32.checked_shl(attempt).unwrap_or(u32::MAX);
        self.base_backoff.saturating_mul(mult).min(MAX_RETRY_WAIT)
    }

    pub async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        let (data, _) = self.get_json_with_headers(path, query).await?;
        Ok(data)
    }

    pub async fn get_json_with_headers<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<(T, HeaderMap)> {
        let key = self.cache_key(path, query);
        let cached = self
            .etag_cache
            .as_ref()
            .and_then(|c| c.write().ok()?.get(&key));

        let mut req_headers = HeaderMap::new();
        if let Some(ref entry) = cached
            && let Ok(hv) = HeaderValue::from_str(&entry.etag)
        {
            req_headers.insert(IF_NONE_MATCH, hv);
        }

        let resp = self
            .send_raw(
                Method::GET,
                path,
                query,
                None,
                (!req_headers.is_empty()).then_some(&req_headers),
            )
            .await?;

        if resp.status() == StatusCode::NOT_MODIFIED
            && let Some(entry) = cached
        {
            let data = serde_json::from_str(&entry.body).map_err(|e| Error::Decode {
                context: path.to_string(),
                message: e.to_string(),
            })?;
            return Ok((data, entry.headers));
        }

        let headers = resp.headers().clone();
        let text = resp.text().await?;

        if let Some(ref cache) = self.etag_cache
            && let Some(etag) = headers.get(ETAG).and_then(|v| v.to_str().ok())
            && let Ok(mut cache) = cache.write()
        {
            cache.insert(key, etag.to_string(), text.clone(), headers.clone());
        }

        let data = serde_json::from_str(&text).map_err(|e| Error::Decode {
            context: path.to_string(),
            message: format!("{e} (body prefix: {})", truncate_preview(&text, 200)),
        })?;
        Ok((data, headers))
    }

    /// Fetch raw bytes, following cross-origin redirects without custom credentials (e.g. GitLab
    /// artifact/log redirects to signed object-storage URLs).
    pub async fn get_bytes(&self, path_or_url: &str, query: &[(&str, String)]) -> Result<Vec<u8>> {
        if self.token.is_some() && self.auth_scheme == AuthScheme::PrivateToken {
            let resp = self
                .send_with_retries(Method::GET, path_or_url, query, None, None, true)
                .await?;
            return Ok(resp.bytes().await?.to_vec());
        }
        let resp = self
            .send_raw(Method::GET, path_or_url, query, None, None)
            .await?;
        Ok(resp.bytes().await?.to_vec())
    }

    /// Fetch raw bytes from the API origin with an explicit `Accept` header (e.g. GitHub raw
    /// contents for files > 1 MB without leaking credentials to another origin).
    pub async fn get_bytes_with_accept(
        &self,
        path: &str,
        query: &[(&str, String)],
        accept: &str,
    ) -> Result<Vec<u8>> {
        let mut hdrs = HeaderMap::new();
        if let Ok(hv) = HeaderValue::from_str(accept) {
            hdrs.insert(reqwest::header::ACCEPT, hv);
        }
        let resp = self
            .send_raw(
                Method::GET,
                path,
                query,
                None,
                (!hdrs.is_empty()).then_some(&hdrs),
            )
            .await?;
        Ok(resp.bytes().await?.to_vec())
    }

    pub async fn get_text_with_accept(&self, path: &str, accept: Option<&str>) -> Result<String> {
        Ok(self.text_response(path, accept).await?.text().await?)
    }

    /// The start of a text of up to `max` bytes, and whether that is all of it.
    #[cfg_attr(not(feature = "gitlab"), allow(dead_code))]
    pub(crate) async fn get_text_up_to(&self, path: &str, max: usize) -> Result<(String, bool)> {
        let mut resp = self.text_response(path, None).await?;
        let mut read = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            let room = max - read.len();
            if chunk.len() > room {
                read.extend_from_slice(&chunk[..room]);
                return Ok((String::from_utf8_lossy(&read).into_owned(), false));
            }
            read.extend_from_slice(&chunk);
        }
        let text = String::from_utf8(read)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        Ok((text, true))
    }

    async fn text_response(&self, path: &str, accept: Option<&str>) -> Result<Response> {
        let mut hdrs = HeaderMap::new();
        if let Some(a) = accept
            && let Ok(hv) = HeaderValue::from_str(a)
        {
            hdrs.insert(reqwest::header::ACCEPT, hv);
        }
        let hdrs_opt = (!hdrs.is_empty()).then_some(&hdrs);
        if self.token.is_some() && self.auth_scheme == AuthScheme::PrivateToken {
            return self
                .send_with_retries(Method::GET, path, &[], None, hdrs_opt, true)
                .await;
        }
        self.send_raw(Method::GET, path, &[], None, hdrs_opt).await
    }

    /// Manually follow up to 10 redirects for `GET`, dropping auth headers whenever a hop leaves
    /// `self.base_url`'s origin. Used for `AuthScheme::PrivateToken` binary/text downloads where
    /// the forge redirects to signed object storage (S3/GCS).
    async fn follow_redirects(
        &self,
        url: &str,
        query: &[(&str, String)],
        extra_req_headers: Option<&HeaderMap>,
    ) -> Result<Response> {
        let client = self.no_redirect_client()?;
        let mut current_url = url.to_string();
        let mut current_query = query;

        for _hop in 0..=10 {
            let include_auth = same_origin(&self.base_url, &current_url);
            let mut req = client.request(Method::GET, &current_url);
            req = self.apply_headers(req, extra_req_headers, include_auth);
            if !current_query.is_empty() {
                req = req.query(current_query);
            }
            let resp = req.send().await.map_err(|e| {
                // The URL of a storage is often signed, thus a secret
                Error::Http(if include_auth { e } else { e.without_url() })
            })?;
            if include_auth {
                self.record_rate_limit(resp.headers());
            }
            let status = resp.status();
            if status.is_redirection()
                && let Some(loc) = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
            {
                let base = url::Url::parse(&current_url).map_err(|e| {
                    Error::InvalidUrl(format!("invalid redirect base '{current_url}': {e}"))
                })?;
                let next = base.join(loc).map_err(|e| {
                    Error::InvalidUrl(format!("invalid redirect target '{loc}': {e}"))
                })?;
                current_url = next.to_string();
                current_query = &[];
                continue;
            }
            return Ok(resp);
        }
        Err(Error::Validation(format!(
            "too many redirects fetching '{url}'"
        )))
    }

    pub async fn get_json_with_accept<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        accept: &str,
    ) -> Result<T> {
        let (data, _) = self
            .get_json_with_accept_and_headers(path, query, accept)
            .await?;
        Ok(data)
    }

    pub(crate) async fn get_json_with_accept_and_headers<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        accept: &str,
    ) -> Result<(T, HeaderMap)> {
        let mut hdrs = HeaderMap::new();
        if let Ok(hv) = HeaderValue::from_str(accept) {
            hdrs.insert(reqwest::header::ACCEPT, hv);
        }
        let resp = self
            .send_raw(Method::GET, path, query, None, Some(&hdrs))
            .await?;
        let headers = resp.headers().clone();
        let data = decode_json(path, resp).await?;
        Ok((data, headers))
    }

    /// Execute a `POST` request with raw binary body and explicit `Content-Type`.
    pub async fn post_bytes<T: DeserializeOwned>(
        &self,
        path_or_url: &str,
        query: &[(&str, String)],
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<T> {
        self.send_bytes(Method::POST, path_or_url, query, content_type, None, bytes)
            .await
    }

    /// Execute a `PUT` request with raw binary body and explicit `Content-Type`.
    pub async fn put_bytes<T: DeserializeOwned>(
        &self,
        path_or_url: &str,
        query: &[(&str, String)],
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<T> {
        self.send_bytes(Method::PUT, path_or_url, query, content_type, None, bytes)
            .await
    }

    /// Execute a `PATCH` request with a raw binary body and explicit `Content-Type`.
    pub async fn patch_bytes<T: DeserializeOwned>(
        &self,
        path_or_url: &str,
        query: &[(&str, String)],
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<T> {
        self.send_bytes(Method::PATCH, path_or_url, query, content_type, None, bytes)
            .await
    }

    /// [`Self::put_bytes`] with extra request headers (e.g. the checksum of the body).
    pub async fn put_bytes_with_headers<T: DeserializeOwned>(
        &self,
        path_or_url: &str,
        content_type: &str,
        headers: &HeaderMap,
        bytes: Vec<u8>,
    ) -> Result<T> {
        self.send_bytes(
            Method::PUT,
            path_or_url,
            &[],
            content_type,
            Some(headers),
            bytes,
        )
        .await
    }

    /// Execute a non-retried request with a raw binary body and explicit `Content-Type`.
    async fn send_bytes<T: DeserializeOwned>(
        &self,
        method: Method,
        path_or_url: &str,
        query: &[(&str, String)],
        content_type: &str,
        extra_req_headers: Option<&HeaderMap>,
        bytes: Vec<u8>,
    ) -> Result<T> {
        let resp = self
            .send_bytes_response(
                method,
                path_or_url,
                query,
                content_type,
                extra_req_headers,
                bytes,
            )
            .await?;
        decode_json(path_or_url, resp).await
    }

    /// Execute a `POST` request with raw binary body and explicit `Content-Type`, ignoring the
    /// response body.
    pub async fn post_bytes_empty(
        &self,
        path: &str,
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<()> {
        self.send_bytes_response(Method::POST, path, &[], content_type, None, bytes)
            .await?;
        Ok(())
    }

    async fn send_bytes_response(
        &self,
        method: Method,
        path_or_url: &str,
        query: &[(&str, String)],
        content_type: &str,
        extra_req_headers: Option<&HeaderMap>,
        bytes: Vec<u8>,
    ) -> Result<Response> {
        let url = self.request_url(&method, path_or_url)?;
        if !same_origin(&self.base_url, &url) {
            return Err(Error::Validation(format!(
                "refusing cross-origin {method} request to '{}'",
                without_credentials(&url)
            )));
        }
        let mut req = self.client.request(method, &url);
        req = self.apply_headers(req, extra_req_headers, true);
        req = req.header(reqwest::header::CONTENT_TYPE, content_type);
        if !query.is_empty() {
            req = req.query(query);
        }
        req = req.body(bytes);

        let resp = self.send(req, extra_req_headers).await?;
        self.record_rate_limit(resp.headers());
        self.check_sign_in(&resp)?;
        if !resp.status().is_success() {
            return Err(map_error_response(resp).await);
        }
        Ok(resp)
    }

    /// Execute a `POST` request with a single-file `multipart/form-data` payload.
    pub async fn post_multipart_file<T: DeserializeOwned>(
        &self,
        path_or_url: &str,
        query: &[(&str, String)],
        field_name: &str,
        file_name: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> Result<T> {
        let (boundary, body) =
            build_multipart_file_body(field_name, file_name, content_type, bytes);
        let ct = format!("multipart/form-data; boundary={boundary}");
        self.post_bytes(path_or_url, query, &ct, body).await
    }

    /// Execute a `POST` request with an `application/x-www-form-urlencoded` body.
    pub async fn post_form<T: DeserializeOwned>(
        &self,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<T> {
        let encoded = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        self.post_bytes(
            path,
            &[],
            "application/x-www-form-urlencoded",
            encoded.into_bytes(),
        )
        .await
    }

    /// Execute a `POST` request with an `application/x-www-form-urlencoded` body, ignoring the response body.
    pub async fn post_form_empty(&self, path: &str, form: &[(&str, &str)]) -> Result<()> {
        let encoded = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        self.post_bytes_empty(
            path,
            "application/x-www-form-urlencoded",
            encoded.into_bytes(),
        )
        .await
    }

    pub async fn post_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let val = serde_json::to_value(body).map_err(|e| Error::Decode {
            context: path.to_string(),
            message: e.to_string(),
        })?;
        let resp = self
            .send_raw(Method::POST, path, &[], Some(&val), None)
            .await?;
        decode_json(path, resp).await
    }

    /// Like [`Self::post_json`], also returning the response headers.
    pub async fn post_json_with_headers<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<(T, HeaderMap)> {
        let val = serde_json::to_value(body).map_err(|e| Error::Decode {
            context: path.to_string(),
            message: e.to_string(),
        })?;
        let resp = self
            .send_raw(Method::POST, path, &[], Some(&val), None)
            .await?;
        let headers = resp.headers().clone();
        Ok((decode_json(path, resp).await?, headers))
    }

    /// Execute a `POST` request and return the success status, headers, and raw body, for endpoints
    /// that answer either with a result (`200`) or with a task to poll (`202` + `Location`).
    pub async fn post_json_raw(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<(StatusCode, HeaderMap, String)> {
        let resp = self
            .send_raw(Method::POST, path, &[], Some(body), None)
            .await?;
        let status = resp.status();
        let headers = resp.headers().clone();
        Ok((status, headers, resp.text().await?))
    }

    pub async fn post_empty(&self, path: &str, body: Option<&serde_json::Value>) -> Result<()> {
        self.send_raw(Method::POST, path, &[], body, None).await?;
        Ok(())
    }

    pub async fn put_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let val = serde_json::to_value(body).map_err(|e| Error::Decode {
            context: path.to_string(),
            message: e.to_string(),
        })?;
        let resp = self
            .send_raw(Method::PUT, path, &[], Some(&val), None)
            .await?;
        decode_json(path, resp).await
    }

    pub async fn put_empty<B: Serialize>(&self, path: &str, body: &B) -> Result<()> {
        let val = serde_json::to_value(body).map_err(|e| Error::Decode {
            context: path.to_string(),
            message: e.to_string(),
        })?;
        self.send_raw(Method::PUT, path, &[], Some(&val), None)
            .await?;
        Ok(())
    }

    pub async fn patch_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let val = serde_json::to_value(body).map_err(|e| Error::Decode {
            context: path.to_string(),
            message: e.to_string(),
        })?;
        let resp = self
            .send_raw(Method::PATCH, path, &[], Some(&val), None)
            .await?;
        decode_json(path, resp).await
    }

    pub async fn delete_with_body<B: Serialize>(&self, path: &str, body: Option<&B>) -> Result<()> {
        let val = match body {
            Some(b) => Some(serde_json::to_value(b).map_err(|e| Error::Decode {
                context: path.to_string(),
                message: e.to_string(),
            })?),
            None => None,
        };
        self.send_raw(Method::DELETE, path, &[], val.as_ref(), None)
            .await?;
        Ok(())
    }

    pub async fn delete(&self, path: &str) -> Result<()> {
        self.send_raw(Method::DELETE, path, &[], None, None).await?;
        Ok(())
    }

    /// Raw escape hatch: execute an arbitrary HTTP request against the forge REST base URL.
    ///
    /// Rejects absolute or cross-origin URLs so credentials are never sent to a third-party host.
    pub async fn request_json(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value> {
        let trimmed = path.trim();
        if trimmed.contains("://")
            || trimmed.starts_with("//")
            || trimmed.contains('\r')
            || trimmed.contains('\n')
        {
            return Err(Error::Validation(format!(
                "request_json requires a relative API path, got '{path}'"
            )));
        }
        let resolved = self.join_url(trimmed);
        if !same_origin(&self.base_url, &resolved) {
            return Err(Error::Validation(format!(
                "refusing cross-origin request_json target: '{path}'"
            )));
        }
        let http_method = Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
            .map_err(|_| Error::Validation(format!("invalid HTTP method: '{method}'")))?;
        let resp = self.send_raw(http_method, trimmed, &[], body, None).await?;
        let text = resp.text().await?;
        if text.trim().is_empty() {
            return Ok(serde_json::Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| Error::Decode {
            context: path.to_string(),
            message: e.to_string(),
        })
    }

    /// Resolve a pagination target (`Link: rel="next"` or a body `next` URL) against
    /// `self.base_url` and verify same-origin.
    pub fn resolve_next_link(&self, next_url: &str) -> Result<String> {
        let base = url::Url::parse(&format!("{}/", self.base_url)).map_err(|e| {
            let base = without_credentials(&self.base_url);
            Error::InvalidUrl(format!("invalid base URL '{base}': {e}"))
        })?;
        let resolved = base
            .join(next_url)
            .map_err(|e| Error::Validation(format!("invalid pagination link '{next_url}': {e}")))?;
        let resolved_str = resolved.to_string();
        if !same_origin(&self.base_url, &resolved_str) {
            return Err(Error::Validation(format!(
                "refusing to follow cross-origin pagination link: '{next_url}'"
            )));
        }
        Ok(resolved_str)
    }

    async fn get_json_vec_with_headers<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<(Vec<T>, HeaderMap)> {
        let key = self.cache_key(path, query);
        let cached = self
            .etag_cache
            .as_ref()
            .and_then(|c| c.write().ok()?.get(&key));

        let mut req_headers = HeaderMap::new();
        if let Some(ref entry) = cached
            && let Ok(hv) = HeaderValue::from_str(&entry.etag)
        {
            req_headers.insert(IF_NONE_MATCH, hv);
        }

        let resp = self
            .send_raw(
                Method::GET,
                path,
                query,
                None,
                (!req_headers.is_empty()).then_some(&req_headers),
            )
            .await?;

        if resp.status() == StatusCode::NO_CONTENT {
            return Ok((Vec::new(), resp.headers().clone()));
        }

        if resp.status() == StatusCode::NOT_MODIFIED
            && let Some(entry) = cached
        {
            let data = serde_json::from_str(&entry.body).map_err(|e| Error::Decode {
                context: path.to_string(),
                message: e.to_string(),
            })?;
            return Ok((data, entry.headers));
        }

        let headers = resp.headers().clone();
        let text = resp.text().await?;
        if text.trim().is_empty() {
            return Ok((Vec::new(), headers));
        }

        if let Some(ref cache) = self.etag_cache
            && let Some(etag) = headers.get(ETAG).and_then(|v| v.to_str().ok())
            && let Ok(mut cache) = cache.write()
        {
            cache.insert(key, etag.to_string(), text.clone(), headers.clone());
        }

        let data = serde_json::from_str(&text).map_err(|e| Error::Decode {
            context: path.to_string(),
            message: format!("{e} (body prefix: {})", truncate_preview(&text, 200)),
        })?;
        Ok((data, headers))
    }

    /// Paginate a JSON array endpoint using RFC 5988 `Link: <...>; rel="next"` headers
    /// (GitHub & Gitea/Forgejo).
    pub async fn paginate_link<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        limit: Option<usize>,
    ) -> Result<Vec<T>> {
        self.paginate_link_filtered(path, query, limit, |_| true)
            .await
    }

    /// Paginate a `Link: rel="next"` endpoint for at most `max_pages` HTTP requests.
    ///
    /// Refuses cross-origin `next` URLs to prevent credential leakage.
    #[cfg_attr(not(feature = "github"), allow(dead_code))]
    pub(crate) async fn paginate_link_max_pages<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        max_pages: usize,
    ) -> Result<Vec<T>> {
        if max_pages == 0 {
            return Ok(Vec::new());
        }
        let mut results = Vec::new();
        let mut seen_urls = HashSet::new();
        let mut next_target = Some((path.to_string(), query.to_vec()));
        let mut pages = 0usize;

        while let Some((target, q)) = next_target.take() {
            let (page, headers): (Vec<T>, HeaderMap) =
                self.get_json_vec_with_headers(&target, &q).await?;
            pages += 1;
            let page_empty = page.is_empty();
            results.extend(page);
            if page_empty || pages >= max_pages {
                break;
            }
            if let Some(next_url) = parse_next_link(&headers) {
                let resolved = self.resolve_next_link(&next_url)?;
                if !seen_urls.insert(resolved.clone()) {
                    return Err(Error::Validation(format!(
                        "server returned a repeated pagination link: '{resolved}'"
                    )));
                }
                next_target = Some((resolved, Vec::new()));
            }
        }
        Ok(results)
    }

    /// Paginate a `Link: rel="next"` endpoint while filtering each page in flight, stopping as
    /// soon as `limit` matching items have been collected.
    ///
    /// Refuses cross-origin `next` URLs to prevent credential leakage.
    pub async fn paginate_link_filtered<T, F>(
        &self,
        path: &str,
        query: &[(&str, String)],
        limit: Option<usize>,
        mut predicate: F,
    ) -> Result<Vec<T>>
    where
        T: DeserializeOwned,
        F: FnMut(&T) -> bool,
    {
        if limit == Some(0) {
            return Ok(Vec::new());
        }
        let mut results = Vec::new();
        let mut seen_urls = HashSet::new();
        let mut next_target = Some((path.to_string(), query.to_vec()));

        while let Some((target, q)) = next_target.take() {
            let (page, headers): (Vec<T>, HeaderMap) =
                self.get_json_vec_with_headers(&target, &q).await?;
            let page_empty = page.is_empty();
            for item in page {
                if predicate(&item) {
                    results.push(item);
                    if let Some(max) = limit
                        && results.len() >= max
                    {
                        return Ok(results);
                    }
                }
            }
            if page_empty {
                break;
            }
            if let Some(next_url) = parse_next_link(&headers) {
                let resolved = self.resolve_next_link(&next_url)?;
                if !seen_urls.insert(resolved.clone()) {
                    return Err(Error::Validation(format!(
                        "server returned a repeated pagination link: '{resolved}'"
                    )));
                }
                next_target = Some((resolved, Vec::new()));
            }
        }

        Ok(results)
    }

    /// Paginate an envelope JSON object endpoint (e.g. GitHub Actions `{ "workflow_runs": [...] }`
    /// or Search `{ "items": [...] }`) using RFC 5988 `Link: rel="next"` headers.
    pub async fn paginate_link_envelope<R, T, F>(
        &self,
        path: &str,
        query: &[(&str, String)],
        limit: Option<usize>,
        extract: F,
    ) -> Result<Vec<T>>
    where
        R: DeserializeOwned,
        F: FnMut(R) -> Vec<T>,
    {
        self.paginate_link_envelope_inner(path, query, None, limit, extract)
            .await
    }

    /// Like [`Self::paginate_link_envelope`], sending an explicit `Accept` header on every page.
    #[cfg_attr(not(feature = "github"), allow(dead_code))]
    pub(crate) async fn paginate_link_envelope_with_accept<R, T, F>(
        &self,
        path: &str,
        query: &[(&str, String)],
        accept: &str,
        limit: Option<usize>,
        extract: F,
    ) -> Result<Vec<T>>
    where
        R: DeserializeOwned,
        F: FnMut(R) -> Vec<T>,
    {
        self.paginate_link_envelope_inner(path, query, Some(accept), limit, extract)
            .await
    }

    async fn paginate_link_envelope_inner<R, T, F>(
        &self,
        path: &str,
        query: &[(&str, String)],
        accept: Option<&str>,
        limit: Option<usize>,
        mut extract: F,
    ) -> Result<Vec<T>>
    where
        R: DeserializeOwned,
        F: FnMut(R) -> Vec<T>,
    {
        if limit == Some(0) {
            return Ok(Vec::new());
        }
        let mut results = Vec::new();
        let mut seen_urls = HashSet::new();
        let mut next_target = Some((path.to_string(), query.to_vec()));

        while let Some((target, q)) = next_target.take() {
            let (envelope, headers): (R, HeaderMap) = match accept {
                Some(accept) => {
                    self.get_json_with_accept_and_headers(&target, &q, accept)
                        .await?
                }
                None => self.get_json_with_headers(&target, &q).await?,
            };
            let page = extract(envelope);
            let page_empty = page.is_empty();
            for item in page {
                results.push(item);
                if let Some(max) = limit
                    && results.len() >= max
                {
                    return Ok(results);
                }
            }
            if page_empty {
                break;
            }
            if let Some(next_url) = parse_next_link(&headers) {
                let resolved = self.resolve_next_link(&next_url)?;
                if !seen_urls.insert(resolved.clone()) {
                    return Err(Error::Validation(format!(
                        "server returned a repeated pagination link: '{resolved}'"
                    )));
                }
                next_target = Some((resolved, Vec::new()));
            }
        }

        Ok(results)
    }

    /// Read whole pages of a `Link: rel="next"` endpoint while the page passes `more`, until there are
    /// `max` items that pass `keep`. The flag says whether it stopped for that with pages left.
    #[cfg_attr(not(any(feature = "github", feature = "gitea")), allow(dead_code))]
    pub(crate) async fn paginate_link_while<R, T>(
        &self,
        path: &str,
        query: &[(&str, String)],
        max: usize,
        extract: impl Fn(R) -> Vec<T>,
        more: impl Fn(&[T]) -> bool,
        keep: impl Fn(&T) -> bool,
    ) -> Result<(Vec<T>, bool)>
    where
        R: DeserializeOwned,
    {
        let mut results = Vec::new();
        let mut seen_urls = HashSet::new();
        let mut target = (path.to_string(), query.to_vec());
        loop {
            let (envelope, headers): (R, HeaderMap) =
                self.get_json_with_headers(&target.0, &target.1).await?;
            let page = extract(envelope);
            let go_on = !page.is_empty() && more(&page);
            results.extend(page.into_iter().filter(&keep));
            let Some(next_url) = parse_next_link(&headers).filter(|_| go_on) else {
                return Ok((results, false));
            };
            if results.len() >= max {
                return Ok((results, true));
            }
            let resolved = self.resolve_next_link(&next_url)?;
            if !seen_urls.insert(resolved.clone()) {
                return Err(Error::Validation(format!(
                    "server returned a repeated pagination link: '{resolved}'"
                )));
            }
            target = (resolved, Vec::new());
        }
    }

    /// Read whole pages of an endpoint with page numbers (GitLab, and lists of Gitea without a `Link`
    /// header) until there are `max` items, or `more` says no: it gets each page, and whether there
    /// is another one. The flag says whether it stopped for `max` with pages left.
    #[cfg_attr(not(any(feature = "gitlab", feature = "gitea")), allow(dead_code))]
    pub(crate) async fn paginate_numbered_while<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        max: usize,
        mut more: impl FnMut(&[T], bool) -> bool,
    ) -> Result<(Vec<T>, bool)> {
        let mut results = Vec::new();
        for number in 1.. {
            let mut query = query.to_vec();
            query.push(("page", number.to_string()));
            let (page, headers): (Vec<T>, HeaderMap) =
                self.get_json_vec_with_headers(path, &query).await?;
            let read = results.len() + page.len();
            let header = |name: &str| headers.get(name)?.to_str().ok().map(str::trim);
            let pages_left = match (header("x-next-page"), total_count(&headers)) {
                (Some(next), _) => !next.is_empty(),
                (None, Some(total)) => read < total,
                (None, None) => parse_next_link(&headers).is_some(),
            };
            let go_on = more(&page, pages_left) && pages_left && !page.is_empty();
            results.extend(page);
            if !go_on {
                break;
            }
            if results.len() >= max {
                return Ok((results, true));
            }
        }
        Ok((results, false))
    }

    /// Paginate a JSON array endpoint using GitLab's `x-next-page` header.
    pub async fn paginate_next_page<T: DeserializeOwned>(
        &self,
        path: &str,
        base_query: &[(&str, String)],
        limit: Option<usize>,
    ) -> Result<Vec<T>> {
        self.paginate_next_page_filtered(path, base_query, limit, |_| true)
            .await
    }

    /// Paginate a GitLab `x-next-page` endpoint while filtering each page in flight, stopping as
    /// soon as `limit` matching items have been collected.
    pub async fn paginate_next_page_filtered<T, F>(
        &self,
        path: &str,
        base_query: &[(&str, String)],
        limit: Option<usize>,
        mut predicate: F,
    ) -> Result<Vec<T>>
    where
        T: DeserializeOwned,
        F: FnMut(&T) -> bool,
    {
        if limit == Some(0) {
            return Ok(Vec::new());
        }
        let mut results = Vec::new();
        let mut seen_pages = HashSet::new();
        let mut page_num: Option<String> = Some("1".to_string());

        while let Some(page_str) = page_num.take() {
            seen_pages.insert(page_str.clone());
            let mut query = base_query.to_vec();
            query.push(("page", page_str));
            if !query.iter().any(|(k, _)| *k == "per_page") {
                query.push(("per_page", "100".to_string()));
            }

            let (page, headers): (Vec<T>, HeaderMap) =
                self.get_json_vec_with_headers(path, &query).await?;
            let page_empty = page.is_empty();
            for item in page {
                if predicate(&item) {
                    results.push(item);
                    if let Some(max) = limit
                        && results.len() >= max
                    {
                        return Ok(results);
                    }
                }
            }
            if page_empty {
                break;
            }
            if let Some(next) = headers
                .get("x-next-page")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "0")
            {
                if seen_pages.contains(next) {
                    return Err(Error::Validation(format!(
                        "server returned a repeated pagination page: '{next}'"
                    )));
                }
                page_num = Some(next.to_string());
            }
        }

        Ok(results)
    }
}

fn build_multipart_file_body(
    field_name: &str,
    file_name: &str,
    content_type: &str,
    bytes: &[u8],
) -> (String, Vec<u8>) {
    let mut counter: u64 = 0;
    let boundary = loop {
        let candidate = format!("----githarborBoundary{counter:016x}");
        if !bytes
            .windows(candidate.len())
            .any(|w| w == candidate.as_bytes())
        {
            break candidate;
        }
        counter += 1;
    };

    let safe_field: String = field_name
        .chars()
        .filter(|c| !matches!(c, '"' | '\r' | '\n'))
        .collect();
    let safe_file: String = file_name
        .chars()
        .filter(|c| !matches!(c, '"' | '\r' | '\n'))
        .collect();
    let safe_ct: String = content_type
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n'))
        .collect();

    let mut body = Vec::with_capacity(bytes.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{safe_field}\"; filename=\"{safe_file}\"\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(format!("Content-Type: {safe_ct}\r\n\r\n").as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (boundary, body)
}

async fn decode_json<T: DeserializeOwned>(context: &str, resp: Response) -> Result<T> {
    let text = resp.text().await?;
    serde_json::from_str(&text).map_err(|e| Error::Decode {
        context: context.to_string(),
        message: format!("{e} (body prefix: {})", truncate_preview(&text, 200)),
    })
}

fn truncate_preview(s: &str, max: usize) -> &str {
    if s.len() <= max {
        s
    } else {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        &s[..end]
    }
}

/// Sign-in page of Azure DevOps Services (`https://{host}.vssps.visualstudio.com/_signin`) or of an
/// Azure DevOps Server (`https://{server}/{collection}/_signin`).
fn is_sign_in_url(url: &url::Url) -> bool {
    url.path()
        .rsplit('/')
        .next()
        .is_some_and(|last| last.eq_ignore_ascii_case("_signin"))
}

/// Never [`CrossOrigin::Follow`]: without a token the base URL can still have credentials in it.
fn cross_origin_redirects(auth_scheme: AuthScheme, has_token: bool) -> CrossOrigin {
    if has_token && auth_scheme == AuthScheme::PrivateToken {
        CrossOrigin::Refuse
    } else {
        CrossOrigin::Stop
    }
}

fn is_absolute(path_or_url: &str) -> bool {
    path_or_url.starts_with("http://") || path_or_url.starts_with("https://")
}

/// The path of a URL as it is written, before a parser resolves or encodes anything.
fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest
        .find(['/', '\\', '?', '#'])
        .map_or("", |start| &rest[start..]);
    path.split(['?', '#']).next().unwrap_or_default()
}

/// Whether a server that decodes this name could read a `.` or `..` between slashes in it.
fn has_relative_name(name: &str) -> bool {
    name.split(['/', '\\'])
        .any(|part| matches!(part, "." | ".."))
}

/// The decoded names in the path of a URL, without a slash at the end.
fn path_names(url: &Url) -> Vec<String> {
    let path = url.path().trim_matches('/').split('/');
    path.filter(|name| !name.is_empty())
        .map(|name| percent_decode_str(name).decode_utf8_lossy().into_owned())
        .collect()
}

/// Whether a redirect of a request to `from` leads to the same endpoint, which may have moved together
/// with its repository, or its organization. `base_len`: names in the path of the base URL.
fn is_same_endpoint(from: &Url, to: &Url, base_len: usize) -> bool {
    let (from, to) = (path_names(from), path_names(to));
    if from == to {
        return true;
    }
    let base_len = base_len.min(from.len());
    let (from, to_end) = (&from[base_len..], to.get(base_len..).unwrap_or_default());
    // `repos/{owner}/{name}`, or GitLab's `projects/{group%2Fname}`.
    let repository = match from.get(1) {
        Some(id) if id.contains('/') => 2,
        _ => 3,
    };
    if from.len() > repository {
        // Azure DevOps has the repository further behind.
        let other_repository = |i: usize| i > 0 && from[i - 1] == "repositories";
        let renamed = from.len() == to_end.len()
            && (0..from.len())
                .all(|i| i < repository || from[i] == to_end[i] || other_repository(i));
        return renamed || to.ends_with(&from[repository..]);
    }
    // The repository itself, or a list such as `orgs/{name}/repos`.
    let (Some(first), Some(first_to)) = (from.first(), to_end.first()) else {
        return false;
    };
    if matches!(first.as_str(), "repos" | "repositories" | "projects") {
        return (first == first_to || first_to == "repositories")
            && (2..=repository).contains(&to_end.len());
    }
    first == first_to && from.last() == to_end.last() && from.len() == to_end.len()
}

/// Where a redirect leads that was not followed.
fn redirect_target(resp: &Response) -> Option<Url> {
    if !matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    // Not `to_str`: some servers don't percent-encode other characters than ASCII.
    let location = resp.headers().get(reqwest::header::LOCATION)?;
    let location = std::str::from_utf8(location.as_bytes()).ok()?;
    resp.url().join(location).ok()
}

fn is_sign_in_response(resp: &Response) -> bool {
    let header = |name| resp.headers().get(name).and_then(|v| v.to_str().ok());
    if resp.status().is_redirection() {
        return header(reqwest::header::LOCATION)
            .and_then(|location| resp.url().join(location).ok())
            .is_some_and(|url| is_sign_in_url(&url));
    }
    resp.status() == StatusCode::NON_AUTHORITATIVE_INFORMATION
        && header(reqwest::header::CONTENT_TYPE).is_some_and(|ct| ct.starts_with("text/html"))
}

fn is_retryable_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

fn parse_structured_ratelimit_state(
    headers: &HeaderMap,
) -> Option<(Option<String>, HashMap<String, u64>)> {
    let current = headers.get("ratelimit")?.to_str().ok()?;
    let first = current.split(',').next()?;
    Some(parse_structured_params(first))
}

fn parse_structured_params(raw: &str) -> (Option<String>, HashMap<String, u64>) {
    let mut parts = raw.split(';').map(str::trim);
    let name = parts
        .next()
        .map(|n| n.trim_matches('"').to_string())
        .filter(|n| !n.is_empty());
    let values = parts
        .filter_map(|p| p.split_once('='))
        .filter_map(|(k, v)| Some((k.trim().to_string(), v.trim().parse::<u64>().ok()?)))
        .collect();
    (name, values)
}

fn is_retryable_rate_limit(status: StatusCode, headers: &HeaderMap) -> bool {
    if status == StatusCode::TOO_MANY_REQUESTS {
        return true;
    }
    status == StatusCode::FORBIDDEN
        && (headers.contains_key(RETRY_AFTER)
            || parse_u64_header(headers, &["x-ratelimit-remaining", "ratelimit-remaining"])
                == Some(0)
            || parse_structured_ratelimit_state(headers)
                .and_then(|(_, vals)| vals.get("r").copied())
                == Some(0))
}

fn is_retryable_err(err: &reqwest::Error) -> bool {
    err.is_timeout() || err.is_connect()
}

pub(crate) fn same_origin(base: &str, candidate: &str) -> bool {
    let Ok(a) = url::Url::parse(base) else {
        return false;
    };
    let Ok(b) = url::Url::parse(candidate) else {
        return false;
    };
    a.origin() == b.origin()
}

fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
    if let Some(raw) = headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok()) {
        let trimmed = raw.trim();
        if let Ok(secs) = trimmed.parse::<u64>() {
            return Some(Duration::from_secs(secs));
        }
        // RFC 7231 HTTP-date (IMF-fixdate is a subset of RFC 2822, e.g. "Sun, 06 Dec 2026 18:35:00 GMT")
        if let Ok(dt) = DateTime::parse_from_rfc2822(trimmed) {
            let delta = dt.signed_duration_since(Utc::now()).num_seconds();
            return Some(Duration::from_secs(delta.max(0) as u64));
        }
    }
    if let Some(reset_ts) = parse_u64_header(headers, &["x-ratelimit-reset", "ratelimit-reset"]) {
        let now = Utc::now().timestamp().max(0) as u64;
        if reset_ts > now {
            return Some(Duration::from_secs(reset_ts - now));
        }
    }
    if let Some((_, vals)) = parse_structured_ratelimit_state(headers)
        && let Some(&delta_secs) = vals.get("t")
    {
        return Some(Duration::from_secs(delta_secs));
    }
    None
}

fn parse_u64_header(headers: &HeaderMap, names: &[&str]) -> Option<u64> {
    for name in names {
        if let Some(val) = headers
            .get(*name)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
        {
            return Some(val);
        }
    }
    None
}

pub fn parse_rate_limit_headers(headers: &HeaderMap) -> Option<RateLimit> {
    let Some(limit) = parse_u64_header(headers, &["x-ratelimit-limit", "ratelimit-limit"]) else {
        return parse_structured_rate_limit(headers);
    };
    let remaining = parse_u64_header(headers, &["x-ratelimit-remaining", "ratelimit-remaining"])?;
    let reset_ts = parse_u64_header(headers, &["x-ratelimit-reset", "ratelimit-reset"]);
    let reset_at = reset_ts.and_then(|ts| DateTime::from_timestamp(ts as i64, 0));
    Some(RateLimit {
        limit,
        remaining,
        reset_at,
    })
}

/// Parse IETF structured rate-limit headers (`RateLimit: "api";r=0;t=17` plus
/// `RateLimit-Policy: "api";q=2000;w=60`, as sent by GitCafe). Both headers are required: the
/// policy alone carries no remaining quota.
fn parse_structured_rate_limit(headers: &HeaderMap) -> Option<RateLimit> {
    let (name, state) = parse_structured_ratelimit_state(headers)?;
    let remaining = *state.get("r")?;
    let policies = headers.get("ratelimit-policy")?.to_str().ok()?;
    let limit = policies.split(',').find_map(|p| {
        let (pname, values) = parse_structured_params(p);
        (name.is_none() || pname == name)
            .then(|| values.get("q").copied())
            .flatten()
    })?;
    let reset_at = state.get("t").and_then(|secs| {
        chrono::TimeDelta::try_seconds(i64::try_from(*secs).ok()?).map(|d| Utc::now() + d)
    });
    Some(RateLimit {
        limit,
        remaining,
        reset_at,
    })
}

/// Split an RFC 5988 `Link` header value on commas that lie outside `<...>` and `"..."`.
fn split_link_entries(raw: &str) -> Vec<&str> {
    let mut entries = Vec::new();
    let mut start = 0usize;
    let mut in_angles = false;
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' if !in_angles => in_quotes = !in_quotes,
            '<' if !in_quotes => in_angles = true,
            '>' if !in_quotes => in_angles = false,
            ',' if !in_angles && !in_quotes => {
                entries.push(&raw[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    entries.push(&raw[start..]);
    entries
}

/// Number of items in all pages, as Gitea says it.
#[cfg_attr(not(any(feature = "gitlab", feature = "gitea")), allow(dead_code))]
pub(crate) fn total_count(headers: &HeaderMap) -> Option<usize> {
    let value = headers.get("x-total-count")?.to_str().ok()?;
    value.trim().parse().ok()
}

/// Parse `Link: <https://...>; rel="next"` header(s) to extract the `rel="next"` URL.
pub fn parse_next_link(headers: &HeaderMap) -> Option<String> {
    for val in headers.get_all("link") {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for part in split_link_entries(raw) {
            let trimmed = part.trim();
            let Some(after_open) = trimmed.strip_prefix('<') else {
                continue;
            };
            let Some((url_str, params)) = after_open.split_once('>') else {
                continue;
            };
            let is_next = params.split(';').any(|p| {
                let p = p.trim();
                p.eq_ignore_ascii_case(r#"rel="next""#) || p.eq_ignore_ascii_case("rel=next")
            });
            if is_next {
                return Some(url_str.to_string());
            }
        }
    }
    None
}

/// The non-empty `errors` of a GraphQL answer.
pub fn graphql_errors(resp: &serde_json::Value) -> Option<&Vec<serde_json::Value>> {
    resp.get("errors")
        .and_then(|e| e.as_array())
        .filter(|e| !e.is_empty())
}

/// Add the GraphQL errors of a partial answer that concern list node `index` to its `warnings`. An
/// error that names no node concerns all of them. Those of another root field than `root` are skipped.
pub fn attribute_graphql_errors(
    errors: &[serde_json::Value],
    root: &str,
    index: usize,
    warnings: &mut Vec<String>,
) {
    for error in errors {
        // Such as `["viewer", "repositories", "nodes", 3, "issues"]`.
        let path = error.get("path").and_then(|p| p.as_array());
        let field = path.and_then(|p| p.first()).and_then(|f| f.as_str());
        if field.is_some_and(|field| field != root) {
            continue;
        }
        let mut in_node = path
            .into_iter()
            .flatten()
            .skip_while(|part| part.as_str() != Some("nodes"))
            .skip(1);
        let at = in_node.next().and_then(serde_json::Value::as_u64);
        if at.is_some_and(|at| at != index as u64) {
            continue;
        }
        let field = in_node.next().and_then(|f| f.as_str()).unwrap_or("data");
        let message = error.get("message").and_then(|m| m.as_str());
        warnings.push(format!(
            "{field} unavailable: {}",
            message.unwrap_or("unknown error")
        ));
    }
}

/// When a rate-limited request may be sent again: `Retry-After`, else the quota's reset time.
pub fn retry_at_from_headers(headers: &HeaderMap) -> Option<DateTime<Utc>> {
    let wait = chrono::TimeDelta::from_std(parse_retry_after(headers)?).ok()?;
    Utc::now().checked_add_signed(wait)
}

async fn map_error_response(resp: Response) -> Error {
    let status = resp.status();
    let headers = resp.headers().clone();
    let rl = parse_rate_limit_headers(&headers);
    let body = resp.text().await.unwrap_or_default();
    let message = extract_error_message(&body).unwrap_or_else(|| {
        if body.trim().is_empty() {
            status.to_string()
        } else {
            truncate_preview(body.trim(), 300).to_string()
        }
    });

    if status == StatusCode::TOO_MANY_REQUESTS
        || (status == StatusCode::FORBIDDEN
            && (headers.contains_key(RETRY_AFTER)
                || rl.is_some_and(|r| r.remaining == 0)
                || message.to_ascii_lowercase().contains("rate limit")))
    {
        let reset_at = rl
            .and_then(|r| r.reset_at)
            .or_else(|| retry_at_from_headers(&headers));
        return Error::RateLimited { reset_at, message };
    }

    // Azure DevOps' search service reports a missing permission as HTTP 500.
    if body.contains("\"typeKey\":\"VssUnauthorizedException\"") {
        return Error::Auth(message);
    }

    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Error::Auth(message),
        // Gone: such as an expired artifact, or the issues of a repository that has them turned off.
        StatusCode::NOT_FOUND | StatusCode::GONE => Error::NotFound(message),
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY | StatusCode::CONFLICT => {
            Error::Validation(message)
        }
        // Other refusals, such as 405 for "not mergeable" and 406 for a diff that is too large. After a
        // timeout the same request can work.
        _ if status.is_client_error() && status != StatusCode::REQUEST_TIMEOUT => {
            Error::Validation(if message == status.to_string() {
                format!("HTTP {status}")
            } else {
                format!("HTTP {status}: {message}")
            })
        }
        _ => Error::Decode {
            context: format!("HTTP {status}"),
            message,
        },
    }
}

fn extract_error_message(body: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(body).ok()?;
    if let Some(msg) = val.get("message").and_then(|v| v.as_str()) {
        // GitHub says only here which line of a review it did not find.
        let details: Vec<&str> = val
            .get("errors")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|e| e.as_str().or_else(|| e.get("message")?.as_str()))
            .filter(|detail| !msg.contains(detail))
            .collect();
        return Some(if details.is_empty() {
            msg.to_string()
        } else {
            format!("{msg}: {}", details.join("; "))
        });
    }
    if let Some(msg) = val.get("error_description").and_then(|v| v.as_str()) {
        return Some(msg.to_string());
    }
    if let Some(msg) = val.get("error").and_then(|v| v.as_str()) {
        return Some(msg.to_string());
    }
    // Bitbucket Cloud: `{"type": "error", "error": {"message": ..., "detail": ...}}`.
    if let Some(err) = val.get("error").filter(|e| e.is_object())
        && let Some(msg) = err.get("message").and_then(|v| v.as_str())
    {
        return Some(match err.get("detail").and_then(|v| v.as_str()) {
            Some(detail) if !detail.trim().is_empty() && detail != msg => {
                format!("{msg}: {detail}")
            }
            _ => msg.to_string(),
        });
    }
    // RFC 9457 `application/problem+json` (GitCafe): prefer `detail`, fall back to `title`.
    if let Some(msg) = val.get("detail").and_then(|v| v.as_str()) {
        return Some(match val.get("code").and_then(|v| v.as_str()) {
            Some(code) => format!("{msg} ({code})"),
            None => msg.to_string(),
        });
    }
    if let Some(msg) = val.get("title").and_then(|v| v.as_str()) {
        return Some(msg.to_string());
    }
    None
}

pub fn header_map(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in pairs {
        map.insert(HeaderName::from_static(k), HeaderValue::from_static(v));
    }
    map
}

/// Probe an unknown self-hosted origin (`scheme://host[:port]`) to identify whether it runs
/// Forgejo/Gitea, GitLab, or GitHub Enterprise.
pub async fn probe_forge(origin: &str, opts: &ClientOptions) -> Result<ForgeKind> {
    let base = origin.trim_end_matches('/');
    let client = reqwest::Client::builder()
        .user_agent(opts.user_agent.as_deref().unwrap_or(DEFAULT_USER_AGENT))
        .timeout(opts.timeout.min(Duration::from_secs(10)))
        .build()?;

    // 1. Forgejo / Gitea (`/api/forgejo/v1/version` or `/api/v1/version` returning `{"version": ...}`)
    for ep in ["/api/forgejo/v1/version", "/api/v1/version"] {
        if let Ok(resp) = client.get(format!("{base}{ep}")).send().await
            && resp.status().is_success()
            && let Ok(val) = resp.json::<serde_json::Value>().await
            && val.get("version").is_some()
        {
            return Ok(ForgeKind::Gitea);
        }
    }

    // 2. GitLab (`/api/v4/version` returns 200 with `version`, GitLab headers, or 401 JSON on
    //    private instances). Defer the generic 401 JSON match until after Gitly/GitCafe probes so
    //    auth-gated non-GitLab servers aren't misidentified.
    let mut gitlab_401_fallback = false;
    if let Ok(resp) = client.get(format!("{base}/api/v4/version")).send().await {
        let status = resp.status();
        let is_gitlab_hdr = resp.headers().contains_key("x-gitlab-meta")
            || resp.headers().contains_key("gitlab-lb");
        if is_gitlab_hdr {
            return Ok(ForgeKind::GitLab);
        }
        if (status.is_success() || status == StatusCode::UNAUTHORIZED)
            && let Ok(val) = resp.json::<serde_json::Value>().await
        {
            if status.is_success() && val.get("version").is_some() {
                return Ok(ForgeKind::GitLab);
            }
            if status == StatusCode::UNAUTHORIZED && val.get("message").is_some() {
                gitlab_401_fallback = true;
            }
        }
    }

    // 3. GitHub Enterprise (`/api/v3/meta`)
    if let Ok(resp) = client.get(format!("{base}/api/v3/meta")).send().await {
        let has_gh_hdr = resp.headers().contains_key("x-github-request-id")
            || resp.headers().contains_key("x-github-enterprise-version");
        if has_gh_hdr {
            return Ok(ForgeKind::GitHub);
        }
        if resp.status().is_success()
            && let Ok(val) = resp.json::<serde_json::Value>().await
            && (val.get("verifiable_password_authentication").is_some()
                || val.get("hooks").is_some()
                || val.get("git").is_some())
        {
            return Ok(ForgeKind::GitHub);
        }
    }

    // 4. Gitly (`/api/v1/me` returns 401 `{"success":false,"message":...}` or 200 user view)
    if let Ok(resp) = client.get(format!("{base}/api/v1/me")).send().await {
        let status = resp.status();
        if let Ok(val) = resp.json::<serde_json::Value>().await {
            let is_gitly_err = status == StatusCode::UNAUTHORIZED
                && val.get("success") == Some(&serde_json::Value::Bool(false))
                && val.get("message").is_some();
            let is_gitly_user = status.is_success()
                && val.get("username").is_some()
                && val.get("full_name").is_some();
            if is_gitly_err || is_gitly_user {
                return Ok(ForgeKind::Gitly);
            }
        }
    }

    // 5. GitCafe (`/api/auth/principal` returns RFC 9457 problem+json typed under
    //    `https://cafe.sh/errors/` when anonymous, or the principal when authenticated)
    if let Ok(resp) = client
        .get(format!("{base}/api/auth/principal"))
        .send()
        .await
        && let Ok(val) = resp.json::<serde_json::Value>().await
    {
        let is_cafe_problem = val
            .get("type")
            .and_then(|v| v.as_str())
            .is_some_and(|t| t.starts_with("https://cafe.sh/errors/"));
        let is_cafe_principal = val.get("actorId").is_some() && val.get("handle").is_some();
        if is_cafe_problem || is_cafe_principal {
            return Ok(ForgeKind::GitCafe);
        }
    }

    // 6. Bitbucket Data Center / Server: recognized only to refuse it with a clear message.
    if let Ok(resp) = client
        .get(format!("{base}/rest/api/1.0/application-properties"))
        .send()
        .await
        && let Ok(val) = resp.json::<serde_json::Value>().await
        && val.get("displayName").and_then(|v| v.as_str()) == Some("Bitbucket")
    {
        return Err(crate::url::bitbucket_data_center_error(
            &without_credentials(base),
        ));
    }

    if gitlab_401_fallback {
        return Ok(ForgeKind::GitLab);
    }

    Err(Error::InvalidUrl(format!(
        "could not auto-detect forge at '{}'; pass ClientOptions::with_forge(...)",
        without_credentials(base)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[derive(Debug, Deserialize, PartialEq)]
    struct Item {
        id: u64,
    }

    #[test]
    fn graphql_errors_stay_with_their_root_and_node() {
        let errors = serde_json::json!([
            {"path": ["group", "projects", "nodes", 0, "issues"], "message": "denied"},
            {"path": ["namespace", "projects", "nodes", 0, "issues"], "message": "denied"},
            {"path": ["namespace"], "message": "gone"},
            {"message": "timeout"}
        ]);
        let of = |root, index| {
            let mut warnings = Vec::new();
            attribute_graphql_errors(errors.as_array().unwrap(), root, index, &mut warnings);
            warnings
        };
        assert_eq!(
            of("group", 0),
            ["issues unavailable: denied", "data unavailable: timeout"]
        );
        assert_eq!(of("group", 1), ["data unavailable: timeout"]);
        assert_eq!(of("namespace", 0).len(), 3);
    }

    #[tokio::test]
    async fn retries_on_503_then_succeeds() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/items"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/items"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 7})))
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(2),
        )
        .unwrap()
        .with_base_backoff(Duration::from_millis(1));

        let item: Item = http.get_json("/items", &[]).await.unwrap();
        assert_eq!(item, Item { id: 7 });
    }

    #[tokio::test]
    async fn post_does_not_retry_on_500() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/items"))
            .respond_with(
                ResponseTemplate::new(500).set_body_json(serde_json::json!({"message": "boom"})),
            )
            .expect(1)
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(3),
        )
        .unwrap()
        .with_base_backoff(Duration::from_millis(1));

        let err = http
            .post_json::<_, Item>("/items", &serde_json::json!({"id": 1}))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Decode { .. }));
    }

    /// GitLab redirects job logs and artifacts to its storage, which can be busy, too.
    #[tokio::test]
    async fn downloads_with_a_private_token_are_retried() {
        let storage = MockServer::start().await;
        let forge = MockServer::start().await;
        let busy = |status: u16| ResponseTemplate::new(status).insert_header("retry-after", "0");
        for (server, status) in [(&forge, 503), (&forge, 429), (&storage, 503)] {
            Mock::given(wiremock::matchers::any())
                .respond_with(busy(status))
                .up_to_n_times(1)
                .mount(server)
                .await;
        }
        let log = format!("{}/log", storage.uri());
        Mock::given(path("/trace"))
            .and(header("PRIVATE-TOKEN", "secret"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", log))
            .mount(&forge)
            .await;
        Mock::given(path("/log"))
            .respond_with(ResponseTemplate::new(200).set_body_string("done"))
            .mount(&storage)
            .await;
        let http = |retries: u32| {
            HttpClient::new(
                forge.uri(),
                AuthScheme::PrivateToken,
                Some(SecretString::from("secret")),
                HeaderMap::new(),
                &ClientOptions::default().with_max_retries(retries),
            )
            .unwrap()
            .with_base_backoff(Duration::from_millis(1))
        };
        assert_eq!(http(3).get_bytes("/trace", &[]).await.unwrap(), b"done");
        assert_eq!(forge.received_requests().await.unwrap().len(), 4);
        let asked = storage.received_requests().await.unwrap();
        assert_eq!(asked.len(), 2);
        assert!(
            asked
                .iter()
                .all(|r| !r.headers.contains_key("private-token"))
        );
        assert_eq!(
            http(0).get_text_with_accept("/trace", None).await.unwrap(),
            "done"
        );
        let missing = http(3).get_bytes("/missing", &[]).await;
        assert!(matches!(missing, Err(Error::NotFound(_))), "{missing:?}");
    }

    /// A clear no is not an answer that could not be read, after which a write may have happened.
    #[tokio::test]
    async fn refusals_are_not_decoding_errors() {
        let server = MockServer::start().await;
        for status in [402, 405, 406, 408, 410, 413, 423, 451, 501] {
            Mock::given(path(format!("/{status}")))
                .respond_with(
                    ResponseTemplate::new(status)
                        .set_body_json(serde_json::json!({ "message": "because" })),
                )
                .mount(&server)
                .await;
        }
        Mock::given(path("/empty"))
            .respond_with(ResponseTemplate::new(405))
            .mount(&server)
            .await;
        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(0),
        )
        .unwrap();
        let answer = async |path: &str| http.put_empty(path, &serde_json::json!({})).await;
        for status in ["402", "405", "406", "413", "423", "451"] {
            let error = answer(status).await.unwrap_err();
            let Error::Validation(ref message) = error else {
                panic!("{error:?}");
            };
            assert!(message.starts_with(&format!("HTTP {status} ")), "{message}");
            assert!(message.ends_with(": because"), "{message}");
        }
        assert!(matches!(answer("410").await, Err(Error::NotFound(m)) if m == "because"));
        assert!(matches!(answer("408").await, Err(Error::Decode { .. })));
        assert!(matches!(answer("501").await, Err(Error::Decode { .. })));
        let error = answer("empty").await.unwrap_err().to_string();
        assert_eq!(error, "validation error: HTTP 405 Method Not Allowed");
    }

    #[tokio::test]
    async fn maps_status_codes_and_rate_limits() {
        let server = MockServer::start().await;
        Mock::given(path("/401"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_json(serde_json::json!({"message": "Bad credentials"})),
            )
            .mount(&server)
            .await;
        Mock::given(path("/404"))
            .respond_with(
                ResponseTemplate::new(404)
                    .set_body_json(serde_json::json!({"message": "Not Found"})),
            )
            .mount(&server)
            .await;
        Mock::given(path("/429"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("x-ratelimit-limit", "60")
                    .insert_header("x-ratelimit-remaining", "0")
                    .insert_header("x-ratelimit-reset", "1700000000")
                    .set_body_json(serde_json::json!({"message": "slow down"})),
            )
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            Some(SecretString::from("tok".to_string())),
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(0),
        )
        .unwrap();

        assert!(matches!(
            http.get_json::<Item>("/401", &[]).await,
            Err(Error::Auth(_))
        ));
        assert!(matches!(
            http.get_json::<Item>("/404", &[]).await,
            Err(Error::NotFound(_))
        ));
        assert!(matches!(
            http.get_json::<Item>("/429", &[]).await,
            Err(Error::RateLimited {
                reset_at: Some(_),
                ..
            })
        ));
        let rl = http.last_rate_limit().unwrap();
        assert_eq!(rl.limit, 60);
        assert_eq!(rl.remaining, 0);
    }

    #[tokio::test]
    async fn paginates_link_header_with_early_limit() {
        let server = MockServer::start().await;
        let next = format!("<{}/items?page=2>; rel=\"next\"", server.uri());

        Mock::given(method("GET"))
            .and(path("/items"))
            .and(header("Authorization", "Bearer secret"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("link", next.as_str())
                    .set_body_json(serde_json::json!([{"id": 1}, {"id": 2}])),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/items"))
            .and(query_param("page", "2"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{"id": 3}, {"id": 4}])),
            )
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            Some(SecretString::from("secret".to_string())),
            HeaderMap::new(),
            &ClientOptions::default(),
        )
        .unwrap();

        let all: Vec<Item> = http.paginate_link("/items", &[], Some(3)).await.unwrap();
        assert_eq!(all, vec![Item { id: 1 }, Item { id: 2 }, Item { id: 3 }]);
    }

    fn client(base_url: &str) -> HttpClient {
        let opts = ClientOptions::default().with_max_retries(0);
        let token = Some(SecretString::from("secret"));
        HttpClient::new(base_url, AuthScheme::Bearer, token, HeaderMap::new(), &opts).unwrap()
    }

    #[test]
    fn a_request_goes_where_its_path_says() {
        let http = client("https://forge.example/api/v1/");
        let refused = |method: Method, path: &str| {
            let url = http.request_url(&method, path);
            assert!(matches!(url, Err(Error::Validation(_))), "{path}: {url:?}");
        };
        for path in [
            "/a/..",
            "/a/../b",
            "/../b",
            "/a/./b",
            "/a/.",
            "/a/%2e%2E/b",
            "/a/.%2e/b",
            "/a/%2E.",
            "/a/%2e",
            "/a/x%2F..%2Fy",
            "/a/..%2f..%2fb",
            "/a/..%5C..%5cb",
            "/a\\..\\b",
            "/a\\b",
            "/a/.\t./b",
            "/a/.\n./b",
            "/a/b ",
            "//a",
            "/a//b",
            "/a#b",
            "/a#b?c",
            "https://forge.example/api/v1/a/../b",
            "https://forge.example/%2e%2e/b",
            "https://forge.example\\..\\b",
        ] {
            refused(Method::GET, path);
            refused(Method::DELETE, path);
        }
        refused(Method::DELETE, "/labels/");
        refused(Method::PUT, "/labels/?x=y");

        let sent = |method: Method, path: &str| {
            let url = http.request_url(&method, path);
            Url::parse(&url.unwrap()).unwrap().to_string()
        };
        for (path, url) in [
            ("", "/"),
            ("/a", "/a"),
            ("a", "/a"),
            ("/a/..foo/a..b/x../...", "/a/..foo/a..b/x../..."),
            ("/compare/a...b", "/compare/a...b"),
            ("/a/%C3%BC", "/a/%C3%BC"),
            ("/a/\u{fc} b", "/a/%C3%BC%20b"),
            ("/a/x%5Cy%2Fz%23%3F", "/a/x%5Cy%2Fz%23%3F"),
            // A file that is called `%2e%2e`
            ("/a/%252e%252e", "/a/%252e%252e"),
            ("/a?path=../b//c", "/a?path=../b//c"),
        ] {
            let url = format!("https://forge.example/api/v1{url}");
            assert_eq!(sent(Method::GET, path), url);
        }
        assert_eq!(
            sent(Method::GET, "https://forge.example//x?a=/../b#c"),
            "https://forge.example//x?a=/../b#c"
        );
        assert_eq!(sent(Method::GET, "https://x.example"), "https://x.example/");
        assert!(sent(Method::GET, "/src/HEAD/").ends_with("/src/HEAD/"));
        let with_slash = client("https://forge.example").with_slash_at_end();
        assert!(with_slash.request_url(&Method::POST, "/x/").is_ok());
        assert!(with_slash.request_url(&Method::DELETE, "/x//").is_err());
    }

    #[tokio::test]
    async fn a_redirect_of_a_write_stays_at_its_endpoint() {
        async fn sent(verb: &str, from: &str, to: &str) -> (Result<()>, Vec<String>) {
            redirected(308, verb, from, to).await
        }
        async fn redirected(
            status: u16,
            verb: &str,
            from: &str,
            to: &str,
        ) -> (Result<()>, Vec<String>) {
            let server = MockServer::start().await;
            Mock::given(path(format!("/api/v1{from}")))
                .respond_with(ResponseTemplate::new(status).insert_header("location", to))
                .with_priority(1)
                .mount(&server)
                .await;
            Mock::given(wiremock::matchers::any())
                .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
                .mount(&server)
                .await;
            let http = client(&format!("{}/api/v1", server.uri()));
            let done = match verb {
                "DELETE" => http.delete(from).await,
                "FORM" => http.post_form_empty(from, &[("a", "b")]).await,
                "BYTES" => http.post_bytes_empty(from, "text/plain", vec![1]).await,
                "GET" => http
                    .get_json::<serde_json::Value>(from, &[])
                    .await
                    .map(|_| ()),
                _ => http.put_empty(from, &serde_json::json!({})).await,
            };
            let requests = server.received_requests().await.unwrap();
            // Every request has the method and the body of the first one.
            let is_same = |r: &wiremock::Request| {
                r.method == requests[0].method && r.body == requests[0].body
            };
            assert!(requests.iter().all(is_same), "{status} {verb} {from}");
            let paths = requests.iter().map(|r| r.url.path().to_string());
            (done, paths.collect())
        }
        let repo = "/repos/o/r";
        let from = |end: &str| format!("{repo}{end}");
        for (from, to) in [
            (from("/labels/x"), "/api/v1/repos/o/r"),
            (from("/labels/x"), "/api/v1/repos/o/r/"),
            (from("/labels/x"), "../../r"),
            (from("/contents/x"), "/api/v1/repos/o/r/pulls/7/merge"),
            (from("/contents/a/b"), "/api/v1/repos/o/r/collaborators/b"),
            (from("/issues/5/comments/x"), "/api/v1/repos/o/r/issues/5"),
            (from("/labels/x"), "/api/v1/repos/o/r/keys/x"),
            (from("/labels/x"), "/api/v1/repos/o/r/labels/y"),
            (from("/labels"), "/api/v1/repos/o/r/hooks"),
            (from("/labels"), "/api/v1/user/keys"),
            (repo.to_string(), "/api/v1/user"),
            (repo.to_string(), "/api/v1/repos/o/r/labels"),
            ("/user/repos".into(), "/api/v1/user/keys"),
            (
                "/projects/o%2Fr/labels/x".into(),
                "/api/v1/projects/o%2Fr/protected_branches/x",
            ),
            (
                "/projects/o%2Fr/issues".into(),
                "/api/v1/projects/o%2Fr/hooks",
            ),
            ("/projects/o%2Fr/issues".into(), "/api/v1/projects/o%2Fr"),
        ] {
            for verb in ["DELETE", "PUT", "FORM", "BYTES"] {
                let (done, paths) = sent(verb, &from, to).await;
                assert!(matches!(done, Err(Error::Validation(_))), "{from} {to}");
                assert_eq!(paths.len(), 1, "{verb} {from} {to}");
            }
            let (done, paths) = sent("GET", &from, to).await;
            done.unwrap();
            assert_eq!(paths.len(), 2, "{from} {to}");
        }
        // The repository was renamed, or the server wants another slash.
        for (from, to) in [
            (from("/labels/x"), "/api/v1/repositories/1/labels/x"),
            (from("/labels/x"), "/api/v1/repos/o/new/labels/x"),
            (from("/labels/x"), "/api/v1/repos/o/r/labels/x/"),
            (repo.to_string(), "/api/v1/repositories/1"),
            (from("/labels"), "/api/v1/repositories/1/labels"),
            (repo.to_string(), "/api/v1/repos/new/name"),
            ("/projects/o%2Fr/issues".into(), "/api/v1/projects/7/issues"),
            (
                "/projects/o%2Fr/labels/x".into(),
                "/api/v1/projects/a%2Fb%2Fc/labels/x",
            ),
            ("/projects/o%2Fr".into(), "/api/v1/projects/n%2Fr"),
            ("/orgs/old/repos".into(), "/api/v1/orgs/new/repos"),
            (
                "/org/p/_apis/git/repositories/old/pullRequests/5".into(),
                "/api/v1/org/q/_apis/git/repositories/new/pullRequests/5",
            ),
        ] {
            for verb in ["DELETE", "PUT", "FORM", "BYTES", "GET"] {
                let (done, paths) = sent(verb, &from, to).await;
                done.unwrap();
                assert_eq!(paths.len(), 2, "{verb} {from} {to}");
            }
        }
        // Gitea answers with 301 for a renamed repository.
        let (old, new) = (from("/labels/x"), "/api/v1/repos/o/new/labels/x");
        for verb in ["DELETE", "PUT", "FORM", "BYTES"] {
            for status in [301, 302, 307] {
                let (done, paths) = redirected(status, verb, &old, new).await;
                done.unwrap();
                assert_eq!(paths.len(), 2, "{status} {verb}");
            }
            let (done, paths) = redirected(303, verb, &old, new).await;
            assert!(matches!(done, Err(Error::Validation(_))), "{verb}");
            assert_eq!(paths.len(), 1, "{verb}");
        }
    }

    #[tokio::test]
    async fn paginates_gitlab_next_page_header() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/gl"))
            .and(query_param("page", "1"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-next-page", "2")
                    .set_body_json(serde_json::json!([{"id": 10}])),
            )
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/gl"))
            .and(query_param("page", "2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-next-page", "")
                    .set_body_json(serde_json::json!([{"id": 20}])),
            )
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::PrivateToken,
            None,
            HeaderMap::new(),
            &ClientOptions::default(),
        )
        .unwrap();

        let all: Vec<Item> = http.paginate_next_page("/gl", &[], None).await.unwrap();
        assert_eq!(all, vec![Item { id: 10 }, Item { id: 20 }]);
    }

    #[tokio::test]
    async fn etag_cache_serves_304_from_memory() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/cached"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("etag", "\"v1\"")
                    .set_body_json(serde_json::json!({"id": 99})),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/cached"))
            .and(header("if-none-match", "\"v1\""))
            .respond_with(ResponseTemplate::new(304))
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default(),
        )
        .unwrap();

        let first: Item = http.get_json("/cached", &[]).await.unwrap();
        let second: Item = http.get_json("/cached", &[]).await.unwrap();
        assert_eq!(first, Item { id: 99 });
        assert_eq!(second, Item { id: 99 });
    }

    #[tokio::test]
    async fn probes_self_hosted_forgejo_and_gitlab() {
        let gitea_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/forgejo/v1/version"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"version": "10.0.0+gitea-1.22.0"})),
            )
            .mount(&gitea_server)
            .await;

        assert_eq!(
            probe_forge(&gitea_server.uri(), &ClientOptions::default())
                .await
                .unwrap(),
            ForgeKind::Gitea
        );

        let gl_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v4/version"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"version": "17.5.0"})),
            )
            .mount(&gl_server)
            .await;

        assert_eq!(
            probe_forge(&gl_server.uri(), &ClientOptions::default())
                .await
                .unwrap(),
            ForgeKind::GitLab
        );

        let gitly_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/me"))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "success": false,
                "message": "authentication required"
            })))
            .mount(&gitly_server)
            .await;

        assert_eq!(
            probe_forge(&gitly_server.uri(), &ClientOptions::default())
                .await
                .unwrap(),
            ForgeKind::Gitly
        );

        let cafe_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/auth/principal"))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "type": "https://cafe.sh/errors/authentication-required",
                "title": "Authentication required",
                "status": 401,
                "detail": "Valid credentials are required for this operation."
            })))
            .mount(&cafe_server)
            .await;

        assert_eq!(
            probe_forge(&cafe_server.uri(), &ClientOptions::default())
                .await
                .unwrap(),
            ForgeKind::GitCafe
        );
    }

    #[test]
    fn src_token_is_only_for_the_host_that_src_host_names() {
        let host = "source.tanstack.com";
        assert_eq!(src_env_vars(None, host), ["SRC_TOKEN"]);
        assert_eq!(src_env_vars(Some(" "), host), ["SRC_TOKEN"]);
        assert_eq!(
            src_env_vars(Some("Source.TanStack.com"), host),
            ["SRC_TOKEN"]
        );
        assert!(src_env_vars(Some("source.example.org"), host).is_empty());
        assert!(src_env_vars(None, "source.tanstack.com:8443").is_empty());
    }

    #[test]
    fn only_src_logins_are_for_one_port() {
        let host = |forge, url| cli_host(forge, url).unwrap();
        let source = ForgeKind::TanStackSource;
        assert_eq!(
            host(source, "https://source.tanstack.com/api/v1"),
            "source.tanstack.com"
        );
        assert_eq!(
            host(source, "https://source.tanstack.com:443/api/v1"),
            "source.tanstack.com"
        );
        assert_eq!(
            host(source, "http://localhost:5173/api/v1"),
            "localhost:5173"
        );
        assert_eq!(
            host(ForgeKind::GitLab, "http://localhost:8080/api/v4"),
            "localhost"
        );
        assert!(cli_host(source, "not a url").is_none());
    }

    #[test]
    fn bitbucket_api_token_needs_the_email_only_for_basic_auth() {
        let resolve = |vars: &[(&str, &str)]| {
            bitbucket_api_token(|name| {
                vars.iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.to_string())
            })
            .map(|t| t.expose_secret().to_string())
        };
        assert_eq!(resolve(&[("BITBUCKET_EMAIL", "me@example.com")]), None);
        assert_eq!(resolve(&[("BITBUCKET_API_TOKEN", " ")]), None);
        assert_eq!(
            resolve(&[("BITBUCKET_API_TOKEN", "ATATT\n")]).as_deref(),
            Some("ATATT")
        );
        assert_eq!(
            resolve(&[
                ("BITBUCKET_API_TOKEN", "ATATT"),
                ("BITBUCKET_EMAIL", "me@example.com")
            ])
            .as_deref(),
            Some("me@example.com:ATATT")
        );
    }

    #[tokio::test]
    async fn detect_forge_does_not_probe_past_a_bitbucket_refusal() {
        // This host would be detected as Gitea.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/version"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"version": "1.27"})),
            )
            .mount(&server)
            .await;
        let url = format!("{}/team/app", server.uri());
        let forced = ClientOptions::default().with_forge(ForgeKind::Bitbucket);
        let rest = ClientOptions::default().with_base_url(format!("{}/rest/api/1.0", server.uri()));
        for (url, opts) in [
            (url.as_str(), &forced),
            ("https://bitbucket.org/team/app", &rest),
        ] {
            let err = crate::detect_forge(url, opts).await.unwrap_err();
            assert!(err.to_string().contains("Data Center"), "{url}: {err}");
        }
        assert!(server.received_requests().await.unwrap().is_empty());
        let found = crate::detect_forge(&url, &ClientOptions::default()).await;
        assert_eq!(found.unwrap(), ForgeKind::Gitea);
    }

    #[tokio::test]
    async fn probe_refuses_bitbucket_data_center() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/1.0/application-properties"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "version": "9.4.0",
                "buildNumber": "9004000",
                "buildDate": "1723680000000",
                "displayName": "Bitbucket"
            })))
            .mount(&server)
            .await;
        let err = probe_forge(&server.uri(), &ClientOptions::default())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Data Center"), "{err}");
    }

    #[test]
    fn parses_structured_ratelimit_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "ratelimit-policy",
            HeaderValue::from_static("\"api\";q=1000;w=60"),
        );
        // Policy alone carries no remaining quota.
        assert!(parse_rate_limit_headers(&headers).is_none());

        headers.insert("ratelimit", HeaderValue::from_static("\"api\";r=42;t=17"));
        let rl = parse_rate_limit_headers(&headers).unwrap();
        assert_eq!(rl.limit, 1000);
        assert_eq!(rl.remaining, 42);
        let reset = rl.reset_at.unwrap();
        let delta = (reset - Utc::now()).num_seconds();
        assert!((15..=17).contains(&delta), "{delta}");

        // A mismatching policy name is ignored.
        let mut other = HeaderMap::new();
        other.insert("ratelimit", HeaderValue::from_static("\"api\";r=1;t=5"));
        other.insert(
            "ratelimit-policy",
            HeaderValue::from_static("\"api-anon\";q=1200;w=3600"),
        );
        assert!(parse_rate_limit_headers(&other).is_none());
    }

    #[tokio::test]
    async fn maps_problem_json_detail_into_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/conflict"))
            .respond_with(
                ResponseTemplate::new(409)
                    .insert_header("content-type", "application/problem+json")
                    .set_body_json(serde_json::json!({
                        "type": "https://cafe.sh/errors/conflict",
                        "title": "Conflict",
                        "status": 409,
                        "detail": "The resource changed.",
                        "code": "VERSION_MISMATCH"
                    })),
            )
            .mount(&server)
            .await;
        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(0),
        )
        .unwrap();
        let err = http
            .get_json::<serde_json::Value>("/conflict", &[])
            .await
            .unwrap_err();
        match err {
            Error::Validation(msg) => {
                assert_eq!(msg, "The resource changed. (VERSION_MISMATCH)");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn never_reads_env_token_for_custom_host() {
        let opts = ClientOptions::default();
        assert!(resolve_token(ForgeKind::GitHub, "git.corp.internal", false, &opts).is_none());

        // Custom base_url redirects the effective host to 127.0.0.1, so neither default env vars
        // nor CLI credentials for github.com are sent to the redirected host.
        let redirected = ClientOptions::default().with_base_url("http://127.0.0.1:9999");
        assert!(resolve_token(ForgeKind::GitHub, "github.com", false, &redirected).is_none());

        let with_explicit = ClientOptions::default().with_token("custom-tok");
        let resolved = resolve_token(
            ForgeKind::GitHub,
            "git.corp.internal",
            false,
            &with_explicit,
        )
        .unwrap();
        assert_eq!(resolved.expose_secret(), "custom-tok");
    }

    #[test]
    fn a_bound_token_is_for_one_scheme_host_and_port() {
        let opts = ClientOptions::default()
            .with_token("tok")
            .with_token_origin("https://git.corp.example/api/v1");
        let has_token = |url: &str| opts.for_api(url).token.is_some();
        assert!(has_token("https://git.corp.example/api/v1"));
        assert!(has_token("https://git.corp.example:443/api/v4"));
        assert!(!has_token("https://other.example/api/v1"));
        assert!(!has_token("https://git.corp.example.other.example/api/v1"));
        assert!(!has_token("https://git.corp.example:8443/api/v1"));
        assert!(!has_token("http://git.corp.example/api/v1"));
        assert!(!has_token("http://git.corp.example:443/api/v1"));
        assert!(!has_token(""));

        let nowhere = ClientOptions::default()
            .with_token("tok")
            .with_token_origin("");
        assert!(nowhere.for_api("https://git.corp.example").token.is_none());
        let unbound = ClientOptions::default().with_token("tok");
        assert!(unbound.for_api("https://other.example").token.is_some());
    }

    #[test]
    fn multipart_body_avoids_boundary_collision() {
        let payload = b"contains ----githarborBoundary0000000000000000 inside";
        let (boundary, body) =
            build_multipart_file_body("attachment", "tool.tar.gz", "application/gzip", payload);
        assert_ne!(boundary, "----githarborBoundary0000000000000000");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains(&format!("--{boundary}\r\n")));
        assert!(text.contains("name=\"attachment\"; filename=\"tool.tar.gz\""));
        assert!(text.contains("Content-Type: application/gzip"));
        assert!(text.ends_with(&format!("\r\n--{boundary}--\r\n")));
    }

    #[tokio::test]
    async fn filtered_pagination_stops_before_unneeded_pages() {
        let server = MockServer::start().await;
        let next_p2 = format!("{}/items?page=2", server.uri());
        let next_p3 = format!("{}/items?page=3", server.uri());

        Mock::given(method("GET"))
            .and(path("/items"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", format!("<{next_p2}>; rel=\"next\""))
                    .set_body_json(serde_json::json!([{"id": 1}, {"id": 2}])),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/items"))
            .and(query_param("page", "2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", format!("<{next_p3}>; rel=\"next\""))
                    .set_body_json(serde_json::json!([{"id": 3}, {"id": 4}])),
            )
            .expect(1)
            .mount(&server)
            .await;

        // Page 3 must NEVER be requested once we have 2 even items (id=2 and id=4).
        Mock::given(method("GET"))
            .and(path("/items"))
            .and(query_param("page", "3"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default(),
        )
        .unwrap();

        let evens: Vec<Item> = http
            .paginate_link_filtered("/items", &[], Some(2), |item: &Item| {
                item.id.is_multiple_of(2)
            })
            .await
            .unwrap();
        assert_eq!(evens, vec![Item { id: 2 }, Item { id: 4 }]);
    }

    #[tokio::test]
    async fn paginate_link_rejects_cross_origin_next_url() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/items"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", "<https://evil.example/steal?page=2>; rel=\"next\"")
                    .set_body_json(serde_json::json!([{"id": 1}])),
            )
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            Some(SecretString::from("secret-tok")),
            HeaderMap::new(),
            &ClientOptions::default(),
        )
        .unwrap();

        let err = http
            .paginate_link::<Item>("/items", &[], None)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Validation(_)));
    }

    #[tokio::test]
    async fn refuses_cross_origin_redirect_with_token() {
        let origin_server = MockServer::start().await;
        let other_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/secret"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", format!("{}/stolen", other_server.uri())),
            )
            .mount(&origin_server)
            .await;

        // Destination must NEVER receive the redirected request with PRIVATE-TOKEN
        Mock::given(method("GET"))
            .and(path("/stolen"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 1})))
            .expect(0)
            .mount(&other_server)
            .await;

        let http = HttpClient::new(
            origin_server.uri(),
            AuthScheme::PrivateToken,
            Some(SecretString::from("glpat-secret")),
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(0),
        )
        .unwrap();

        let err = http.get_json::<Item>("/secret", &[]).await.unwrap_err();
        assert!(matches!(err, Error::Http(_)));
    }

    #[tokio::test]
    async fn credentials_do_not_follow_redirects_on_another_origin() {
        let home = MockServer::start().await;
        let other = MockServer::start().await;
        let to = |location: String| ResponseTemplate::new(302).insert_header("location", location);
        Mock::given(path("/start"))
            .respond_with(to("/moved".into())) // Keeps the credentials: the same origin
            .mount(&home)
            .await;
        Mock::given(path("/moved"))
            .and(wiremock::matchers::header_exists("authorization"))
            .respond_with(to(format!("{}/a", other.uri())))
            .mount(&home)
            .await;
        // `reqwest` alone would send them again from the second request to this origin on.
        Mock::given(path("/a"))
            .respond_with(to("/b".into()))
            .mount(&other)
            .await;
        Mock::given(path("/b"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 5})))
            .mount(&other)
            .await;

        let mut seen = 0;
        for scheme in [AuthScheme::Bearer, AuthScheme::Token, AuthScheme::Basic] {
            let http = HttpClient::new(
                home.uri(),
                scheme,
                Some("me:secret".into()),
                HeaderMap::new(),
                &ClientOptions::default().with_max_retries(0),
            )
            .unwrap();
            for http in [http.clone(), http.with_sign_in_detection().unwrap()] {
                let item: Item = http.get_json("/start", &[]).await.unwrap();
                assert_eq!(item.id, 5);
                let received = other.received_requests().await.unwrap();
                let received = &received[seen..];
                let paths: Vec<_> = received.iter().map(|r| r.url.path()).collect();
                assert_eq!(paths, ["/a", "/b"]);
                assert!(
                    received
                        .iter()
                        .all(|r| !r.headers.contains_key("authorization"))
                );

                // Nothing that is written goes to another origin.
                for err in [
                    http.post_json::<_, Item>("/start", &1).await.unwrap_err(),
                    http.post_form_empty("/moved", &[]).await.unwrap_err(),
                    http.post_bytes_empty("/moved", "text/plain", vec![1])
                        .await
                        .unwrap_err(),
                ] {
                    assert!(matches!(err, Error::Validation(_)), "{err:?}");
                }
                seen += 2;
            }
        }
    }

    #[tokio::test]
    async fn credentials_of_the_base_url_do_not_follow_redirects_either() {
        let home = MockServer::start().await;
        let other = MockServer::start().await;
        Mock::given(path("/start"))
            .and(wiremock::matchers::header_exists("authorization"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/a/\u{fc}", other.uri()).as_bytes()),
            )
            .mount(&home)
            .await;
        Mock::given(path("/a/%C3%BC")) // Sent as it is, not percent-encoded
            .respond_with(ResponseTemplate::new(302).insert_header("location", "/b"))
            .mount(&other)
            .await;
        Mock::given(path("/b"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 5})))
            .mount(&other)
            .await;
        let http = HttpClient::new(
            home.uri().replace("://", "://me:secret@"),
            AuthScheme::Token,
            None,
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(0),
        )
        .unwrap();
        let item: Item = http.get_json("/start", &[]).await.unwrap();
        assert_eq!(item.id, 5);
        let received = other.received_requests().await.unwrap();
        assert_eq!(received.len(), 2);
        assert!(
            received
                .iter()
                .all(|r| !r.headers.contains_key("authorization"))
        );
    }

    #[tokio::test]
    async fn redirects_to_a_storage_share_the_timeout_and_keep_its_url_out_of_errors() {
        let home = MockServer::start().await;
        let storage = MockServer::start().await;
        let delay = Duration::from_millis(400);
        for (at, to) in [
            ("/slow", format!("{}/slow?sig=SIGNED", storage.uri())),
            ("/dead", "http://127.0.0.1:1/x?sig=SIGNED".to_string()),
        ] {
            Mock::given(path(at))
                .respond_with(
                    ResponseTemplate::new(302)
                        .insert_header("location", to)
                        .set_delay(delay),
                )
                .mount(&home)
                .await;
        }
        Mock::given(path("/slow"))
            .respond_with(ResponseTemplate::new(200).set_delay(delay))
            .mount(&storage)
            .await;
        for scheme in [AuthScheme::Bearer, AuthScheme::PrivateToken] {
            let opts = ClientOptions::default().with_max_retries(0);
            let http = HttpClient::new(
                home.uri(),
                scheme,
                Some("secret".into()),
                HeaderMap::new(),
                &ClientOptions {
                    timeout: Duration::from_millis(600),
                    ..opts
                },
            )
            .unwrap();
            let err = http.get_bytes("/dead", &[]).await.unwrap_err();
            assert!(matches!(err, Error::Http(_)), "{err:?}");
            assert!(!format!("{err} {err:?}").contains("SIGNED"), "{err:?}");
            if scheme == AuthScheme::Bearer {
                let err = http.get_bytes("/slow", &[]).await.unwrap_err();
                assert!(matches!(&err, Error::Http(e) if e.is_timeout()), "{err:?}");
                assert!(!format!("{err} {err:?}").contains("SIGNED"), "{err:?}");
            }
        }
    }

    #[tokio::test]
    async fn etag_cache_lru_evicts_coldest_entry_and_respects_byte_budget() {
        let server = MockServer::start().await;
        for id in 1..=3 {
            Mock::given(method("GET"))
                .and(path(format!("/item/{id}")))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("ETag", format!("\"v{id}\""))
                        .set_body_json(serde_json::json!({"id": id})),
                )
                .mount(&server)
                .await;
        }
        // Oversized response (> max_entry_bytes) should bypass cache without evicting existing entries.
        Mock::given(method("GET"))
            .and(path("/huge"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("ETag", "\"huge\"")
                    .set_body_string(format!(r#"{{"id": 99, "pad": "{}"}}"#, "x".repeat(400))),
            )
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default(),
        )
        .unwrap()
        .with_etag_limits(2, 512, 200);

        let _: Item = http.get_json("/item/1", &[]).await.unwrap();
        let _: Item = http.get_json("/item/2", &[]).await.unwrap();
        // Touch /item/1 so /item/2 becomes the coldest entry.
        let _: Item = http.get_json("/item/1", &[]).await.unwrap();
        // Inserting /item/3 should evict /item/2 while keeping /item/1 warm.
        let _: Item = http.get_json("/item/3", &[]).await.unwrap();

        let key1 = http.cache_key("/item/1", &[]);
        let key2 = http.cache_key("/item/2", &[]);
        let key3 = http.cache_key("/item/3", &[]);
        {
            let guard = http.etag_cache.as_ref().unwrap().read().unwrap();
            assert_eq!(guard.len(), 2);
            assert!(guard.contains(&key1));
            assert!(!guard.contains(&key2));
            assert!(guard.contains(&key3));
            assert!(guard.total_bytes() <= 512);
        }

        // Oversized response must NOT be cached or evict /item/1 & /item/3.
        let huge: Item = http.get_json("/huge", &[]).await.unwrap();
        assert_eq!(huge.id, 99);
        {
            let guard = http.etag_cache.as_ref().unwrap().read().unwrap();
            assert_eq!(guard.len(), 2);
            assert!(guard.contains(&key1));
            assert!(guard.contains(&key3));
        }
    }

    #[tokio::test]
    async fn retries_on_403_secondary_rate_limit_with_retry_after() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/secondary"))
            .respond_with(
                ResponseTemplate::new(403)
                    .insert_header("Retry-After", "0")
                    .set_body_json(serde_json::json!({
                        "message": "You have exceeded a secondary rate limit."
                    })),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/secondary"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 42})))
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(2),
        )
        .unwrap()
        .with_base_backoff(Duration::from_millis(1));

        let item: Item = http.get_json("/secondary", &[]).await.unwrap();
        assert_eq!(item, Item { id: 42 });
    }

    #[tokio::test]
    async fn rate_limit_fails_fast_when_retry_after_exceeds_cap() {
        let server = MockServer::start().await;
        // Must only be hit ONCE (does not sleep/retry when Retry-After is 1 hour).
        Mock::given(method("GET"))
            .and(path("/exhausted"))
            .respond_with(
                ResponseTemplate::new(403)
                    .insert_header("Retry-After", "3600")
                    .set_body_json(serde_json::json!({
                        "message": "secondary rate limit exceeded"
                    })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(3),
        )
        .unwrap()
        .with_base_backoff(Duration::from_millis(1));

        let err = http.get_json::<Item>("/exhausted", &[]).await.unwrap_err();
        assert!(matches!(
            err,
            Error::RateLimited {
                reset_at: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn parse_retry_after_supports_seconds_http_date_and_reset_header() {
        let mut h_sec = HeaderMap::new();
        h_sec.insert(RETRY_AFTER, HeaderValue::from_static("5"));
        assert_eq!(parse_retry_after(&h_sec), Some(Duration::from_secs(5)));

        let future = Utc::now() + chrono::TimeDelta::seconds(30);
        let mut h_date = HeaderMap::new();
        h_date.insert(
            RETRY_AFTER,
            HeaderValue::from_str(&future.to_rfc2822()).unwrap(),
        );
        let parsed = parse_retry_after(&h_date).unwrap();
        assert!(parsed.as_secs() >= 25 && parsed.as_secs() <= 35);

        let mut h_reset = HeaderMap::new();
        let reset_ts = (Utc::now().timestamp() + 12).to_string();
        h_reset.insert(
            HeaderName::from_static("x-ratelimit-reset"),
            HeaderValue::from_str(&reset_ts).unwrap(),
        );
        let reset_dur = parse_retry_after(&h_reset).unwrap();
        assert!(reset_dur.as_secs() >= 10 && reset_dur.as_secs() <= 13);
    }

    #[tokio::test]
    async fn http_timeout_returns_http_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/slow"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(300))
                    .set_body_json(serde_json::json!({"id": 1})),
            )
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default()
                .with_timeout(Duration::from_millis(50))
                .with_max_retries(0),
        )
        .unwrap();

        let err = http.get_json::<Item>("/slow", &[]).await.unwrap_err();
        assert!(matches!(err, Error::Http(ref e) if e.is_timeout()));
    }

    #[tokio::test]
    async fn request_json_rejects_absolute_and_cross_origin_urls() {
        let server = MockServer::start().await;
        let attacker = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/steal"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .expect(0)
            .mount(&attacker)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            Some(SecretString::from("super-secret".to_string())),
            HeaderMap::new(),
            &ClientOptions::default(),
        )
        .unwrap();

        let abs = format!("{}/steal", attacker.uri());
        let err = http.request_json("GET", &abs, None).await.unwrap_err();
        assert!(matches!(err, Error::Validation(_)));

        let err2 = http
            .request_json("GET", "//attacker.example/steal", None)
            .await
            .unwrap_err();
        assert!(matches!(err2, Error::Validation(_)));
    }

    #[test]
    fn parse_next_link_handles_commas_in_urls_and_multiple_headers() {
        let mut headers = HeaderMap::new();
        headers.append(
            "link",
            HeaderValue::from_static(
                r#"<https://example.com/issues?labels=bug,urgent&page=1>; rel="prev""#,
            ),
        );
        headers.append(
            "link",
            HeaderValue::from_static(
                r#"<https://example.com/issues?labels=bug,urgent&page=3>; rel="next""#,
            ),
        );
        assert_eq!(
            parse_next_link(&headers).as_deref(),
            Some("https://example.com/issues?labels=bug,urgent&page=3")
        );
    }

    #[tokio::test]
    async fn basic_auth_encodes_a_user_password_pair() {
        let server = MockServer::start().await;
        // base64("me:a:b")
        Mock::given(header("authorization", "Basic bWU6YTpi"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Basic,
            Some("me:a:b".into()),
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(0),
        )
        .unwrap();
        http.get_bytes("/", &[]).await.unwrap();
    }

    #[tokio::test]
    async fn sign_in_pages_are_auth_errors_only_where_enabled() {
        let server = MockServer::start().await;
        Mock::given(path("/redirect"))
            .respond_with(ResponseTemplate::new(302).insert_header(
                "location",
                "https://spsprodcus4.vssps.visualstudio.com/_signin?realm=dev.azure.com",
            ))
            .mount(&server)
            .await;
        Mock::given(path("/page"))
            .respond_with(
                ResponseTemplate::new(203).set_body_raw("<html>", "text/html; charset=utf-8"),
            )
            .mount(&server)
            .await;
        // An Azure DevOps Server signs in on its own host.
        for (from, to) in [
            ("/relative", "/tfs/_signin?realm=x"),
            ("/elsewhere", "/json"),
        ] {
            Mock::given(path(from))
                .respond_with(ResponseTemplate::new(302).insert_header("location", to))
                .mount(&server)
                .await;
        }
        Mock::given(path("/tfs/_signin"))
            .respond_with(ResponseTemplate::new(200).set_body_string("page"))
            .mount(&server)
            .await;
        Mock::given(path("/json"))
            .respond_with(ResponseTemplate::new(203).set_body_json(serde_json::json!({"id": 7})))
            .mount(&server)
            .await;
        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Basic,
            None,
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(0),
        )
        .unwrap();
        assert_eq!(http.get_bytes("/page", &[]).await.unwrap(), b"<html>");
        // Other providers follow a redirect to such a path like any other.
        assert_eq!(http.get_bytes("/relative", &[]).await.unwrap(), b"page");

        let http = http.with_sign_in_detection().unwrap();
        let item: Item = http.get_json("/elsewhere", &[]).await.unwrap();
        assert_eq!(item.id, 7);
        for at in ["/redirect", "/relative", "/page"] {
            let err = http.get_bytes(at, &[]).await.unwrap_err();
            assert!(matches!(err, Error::Auth(_)), "{at}: {err:?}");
        }
        let item: Item = http.get_json("/json", &[]).await.unwrap();
        assert_eq!(item.id, 7);
    }

    #[tokio::test]
    async fn get_bytes_follows_cross_origin_redirect_without_private_token() {
        let origin_server = MockServer::start().await;
        let storage_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/projects/1/jobs/9/artifacts"))
            .and(header("PRIVATE-TOKEN", "glpat-secret"))
            .respond_with(ResponseTemplate::new(302).insert_header(
                "Location",
                format!("{}/signed/archive.zip", storage_server.uri()),
            ))
            .mount(&origin_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/signed/archive.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PK\x03\x04ok".to_vec()))
            .mount(&storage_server)
            .await;

        let http = HttpClient::new(
            origin_server.uri(),
            AuthScheme::PrivateToken,
            Some(SecretString::from("glpat-secret".to_string())),
            HeaderMap::new(),
            &ClientOptions::default(),
        )
        .unwrap();

        let bytes = http
            .get_bytes("/projects/1/jobs/9/artifacts", &[])
            .await
            .unwrap();
        assert_eq!(bytes, b"PK\x03\x04ok");

        // Verify the storage server NEVER received PRIVATE-TOKEN!
        let received = storage_server.received_requests().await.unwrap();
        assert_eq!(received.len(), 1);
        assert!(!received[0].headers.contains_key("private-token"));
    }

    #[tokio::test]
    async fn max_retries_u32_max_does_not_overflow() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 42})))
            .mount(&server)
            .await;

        let http = HttpClient::new(
            server.uri(),
            AuthScheme::Bearer,
            None,
            HeaderMap::new(),
            &ClientOptions::default().with_max_retries(u32::MAX),
        )
        .unwrap();

        let item: Item = http.get_json("/ok", &[]).await.unwrap();
        assert_eq!(item, Item { id: 42 });
    }

    #[tokio::test]
    async fn send_bytes_rejects_cross_origin_urls_without_sending_credentials() {
        let home = MockServer::start().await;
        let other = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 1})))
            .mount(&other)
            .await;

        let http = HttpClient::new(
            home.uri(),
            AuthScheme::Bearer,
            Some(SecretString::from("ghp_secret_token".to_string())),
            HeaderMap::new(),
            &ClientOptions::default(),
        )
        .unwrap();

        let target = format!("{}/steal", other.uri());
        for err in [
            http.post_bytes::<Item>(&target, &[], "application/octet-stream", b"secret".to_vec())
                .await
                .unwrap_err(),
            http.put_bytes::<Item>(&target, &[], "application/octet-stream", b"secret".to_vec())
                .await
                .unwrap_err(),
            http.post_bytes_empty(&target, "application/octet-stream", b"secret".to_vec())
                .await
                .unwrap_err(),
            http.post_form_empty(&target, &[("k", "v")])
                .await
                .unwrap_err(),
        ] {
            assert!(matches!(err, Error::Validation(_)), "{err:?}");
        }
        assert!(other.received_requests().await.unwrap().is_empty());
    }
}
