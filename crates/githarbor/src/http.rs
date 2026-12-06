use std::sync::{Arc, RwLock};
use std::time::Duration;

use chrono::DateTime;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};

/// RFC 3986 unreserved characters (`-`, `_`, `.`, `~`) remain unencoded; everything else
/// (including `/`, spaces, `#`, `?`) is percent-encoded for safe path-segment interpolation.
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Percent-encode a single URL path segment (preserves `-`, `_`, `.`, `~`; encodes `/`).
pub fn encode_segment(s: &str) -> String {
    utf8_percent_encode(s, PATH_SEGMENT).to_string()
}

/// Percent-encode a `/` separated file path segment-by-segment.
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
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::{Error, Result};
use crate::model::{ClientOptions, ForgeKind, RateLimit};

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
}

/// Resolve an API token from explicit options or (only on default hosts) environment variables.
///
/// Never sends default env tokens (`GITHUB_TOKEN`, `GITLAB_TOKEN`, etc.) to custom hosts.
pub fn resolve_token(
    forge: ForgeKind,
    is_default_host: bool,
    opts: &ClientOptions,
) -> Option<SecretString> {
    if let Some(ref token) = opts.token {
        return Some(token.clone());
    }
    if !is_default_host {
        return None;
    }

    let env_vars: &[&str] = match forge {
        ForgeKind::GitHub => &["GITHUB_TOKEN", "GH_TOKEN"],
        ForgeKind::GitLab => &["GITLAB_TOKEN"],
        ForgeKind::Gitea => &["CODEBERG_TOKEN", "GITEA_TOKEN"],
    };

    for var in env_vars {
        if let Ok(val) = std::env::var(var)
            && !val.trim().is_empty()
        {
            return Some(SecretString::from(val));
        }
    }
    None
}

/// Shared HTTP client used by all remote forge providers.
#[derive(Clone)]
pub struct HttpClient {
    client: reqwest::Client,
    base_url: String,
    auth_scheme: AuthScheme,
    token: Option<SecretString>,
    extra_headers: HeaderMap,
    max_retries: u32,
    base_backoff: Duration,
    last_rate_limit: Arc<RwLock<Option<RateLimit>>>,
}

impl HttpClient {
    pub fn new(
        base_url: impl Into<String>,
        auth_scheme: AuthScheme,
        token: Option<SecretString>,
        extra_headers: HeaderMap,
        opts: &ClientOptions,
    ) -> Result<Self> {
        let user_agent = opts.user_agent.as_deref().unwrap_or(DEFAULT_USER_AGENT);
        let client = reqwest::Client::builder()
            .user_agent(user_agent)
            .timeout(opts.timeout)
            .build()?;

        Ok(Self {
            client,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            auth_scheme,
            token,
            extra_headers,
            max_retries: opts.max_retries,
            base_backoff: Duration::from_millis(200),
            last_rate_limit: Arc::new(RwLock::new(None)),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_base_backoff(mut self, d: Duration) -> Self {
        self.base_backoff = d;
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn last_rate_limit(&self) -> Option<RateLimit> {
        *self.last_rate_limit.read().ok()?
    }

    fn build_url(&self, path_or_url: &str) -> String {
        if path_or_url.starts_with("http://") || path_or_url.starts_with("https://") {
            path_or_url.to_string()
        } else {
            let trimmed = path_or_url.trim_start_matches('/');
            format!("{}/{trimmed}", self.base_url)
        }
    }

    fn apply_headers(&self, mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        for (name, value) in &self.extra_headers {
            req = req.header(name, value);
        }
        if let Some(ref secret) = self.token {
            let raw = secret.expose_secret();
            req = match self.auth_scheme {
                AuthScheme::Bearer => req.header("Authorization", format!("Bearer {raw}")),
                AuthScheme::PrivateToken => req.header("PRIVATE-TOKEN", raw),
                AuthScheme::Token => req.header("Authorization", format!("token {raw}")),
            };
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
    async fn send_raw(
        &self,
        method: Method,
        path_or_url: &str,
        query: &[(&str, String)],
        json_body: Option<&serde_json::Value>,
    ) -> Result<Response> {
        let url = self.build_url(path_or_url);
        let idempotent = method == Method::GET || method == Method::HEAD;
        let max_attempts = if idempotent { self.max_retries + 1 } else { 1 };

        for attempt in 0..max_attempts {
            let mut req = self.client.request(method.clone(), &url);
            req = self.apply_headers(req);
            if !query.is_empty() {
                req = req.query(query);
            }
            if let Some(body) = json_body {
                req = req.json(body);
            }

            let resp = match req.send().await {
                Ok(r) => r,
                Err(err) if idempotent && attempt + 1 < max_attempts && is_retryable_err(&err) => {
                    tokio::time::sleep(self.backoff_for(attempt, None)).await;
                    continue;
                }
                Err(err) => return Err(Error::Http(err)),
            };

            self.record_rate_limit(resp.headers());
            let status = resp.status();

            if status.is_success() {
                return Ok(resp);
            }

            if idempotent && attempt + 1 < max_attempts && is_retryable_status(status) {
                let retry_after = parse_retry_after(resp.headers());
                let wait = self.backoff_for(attempt, retry_after);
                tracing::debug!(%url, %status, attempt, ?wait, "retrying forge request");
                tokio::time::sleep(wait).await;
                continue;
            }

            return Err(map_error_response(resp).await);
        }

        unreachable!("loop returns on final attempt")
    }

    fn backoff_for(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        let cap = Duration::from_secs(10);
        if let Some(d) = retry_after {
            return d.min(cap);
        }
        let mult = 1u32.checked_shl(attempt).unwrap_or(u32::MAX);
        self.base_backoff.saturating_mul(mult).min(cap)
    }

    pub async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        let resp = self.send_raw(Method::GET, path, query, None).await?;
        decode_json(path, resp).await
    }

    pub async fn get_json_with_headers<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<(T, HeaderMap)> {
        let resp = self.send_raw(Method::GET, path, query, None).await?;
        let headers = resp.headers().clone();
        let data = decode_json(path, resp).await?;
        Ok((data, headers))
    }

    pub async fn get_bytes(&self, path_or_url: &str, query: &[(&str, String)]) -> Result<Vec<u8>> {
        let resp = self.send_raw(Method::GET, path_or_url, query, None).await?;
        Ok(resp.bytes().await?.to_vec())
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
        let resp = self.send_raw(Method::POST, path, &[], Some(&val)).await?;
        decode_json(path, resp).await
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
        let resp = self.send_raw(Method::PUT, path, &[], Some(&val)).await?;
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
        self.send_raw(Method::DELETE, path, &[], val.as_ref())
            .await?;
        Ok(())
    }

    pub async fn delete(&self, path: &str) -> Result<()> {
        self.send_raw(Method::DELETE, path, &[], None).await?;
        Ok(())
    }

    /// Paginate a JSON array endpoint using RFC 5988 `Link: <...>; rel="next"` headers
    /// (GitHub & Gitea/Forgejo).
    pub async fn paginate_link<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        limit: Option<usize>,
    ) -> Result<Vec<T>> {
        let mut results = Vec::new();
        let mut next_target = Some((path.to_string(), query.to_vec()));

        while let Some((target, q)) = next_target.take() {
            let (page, headers): (Vec<T>, HeaderMap) =
                self.get_json_with_headers(&target, &q).await?;
            let page_empty = page.is_empty();
            results.extend(page);

            if let Some(max) = limit
                && results.len() >= max
            {
                results.truncate(max);
                break;
            }
            if page_empty {
                break;
            }
            if let Some(next_url) = parse_next_link(&headers) {
                next_target = Some((next_url, Vec::new()));
            }
        }

        Ok(results)
    }

    /// Paginate a JSON array endpoint using GitLab's `x-next-page` header.
    pub async fn paginate_next_page<T: DeserializeOwned>(
        &self,
        path: &str,
        base_query: &[(&str, String)],
        limit: Option<usize>,
    ) -> Result<Vec<T>> {
        let mut results = Vec::new();
        let mut page_num: Option<String> = Some("1".to_string());

        while let Some(page_str) = page_num.take() {
            let mut query = base_query.to_vec();
            query.push(("page", page_str));
            if !query.iter().any(|(k, _)| *k == "per_page") {
                query.push(("per_page", "100".to_string()));
            }

            let (page, headers): (Vec<T>, HeaderMap) =
                self.get_json_with_headers(path, &query).await?;
            let page_empty = page.is_empty();
            results.extend(page);

            if let Some(max) = limit
                && results.len() >= max
            {
                results.truncate(max);
                break;
            }
            if page_empty {
                break;
            }
            if let Some(next) = headers
                .get("x-next-page")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                page_num = Some(next.to_string());
            }
        }

        Ok(results)
    }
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

fn is_retryable_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS
            | StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

fn is_retryable_err(err: &reqwest::Error) -> bool {
    err.is_timeout() || err.is_connect()
}

fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
    let val = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(secs) = val.parse::<u64>() {
        return Some(Duration::from_secs(secs));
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
    let limit = parse_u64_header(headers, &["x-ratelimit-limit", "ratelimit-limit"])?;
    let remaining = parse_u64_header(headers, &["x-ratelimit-remaining", "ratelimit-remaining"])?;
    let reset_ts = parse_u64_header(headers, &["x-ratelimit-reset", "ratelimit-reset"]);
    let reset_at = reset_ts.and_then(|ts| DateTime::from_timestamp(ts as i64, 0));
    Some(RateLimit {
        limit,
        remaining,
        reset_at,
    })
}

/// Parse `Link: <https://...>; rel="next"` header to extract the `rel="next"` URL.
pub fn parse_next_link(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get("link")?.to_str().ok()?;
    for part in raw.split(',') {
        let mut pieces = part.split(';');
        let url_part = pieces.next()?.trim();
        let is_next = pieces.any(|p| {
            let p = p.trim();
            p == r#"rel="next""# || p == "rel=next"
        });
        if is_next
            && let Some(stripped) = url_part.strip_prefix('<').and_then(|s| s.strip_suffix('>'))
        {
            return Some(stripped.to_string());
        }
    }
    None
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
            && (rl.is_some_and(|r| r.remaining == 0)
                || message.to_ascii_lowercase().contains("rate limit")))
    {
        return Error::RateLimited {
            reset_at: rl.and_then(|r| r.reset_at),
            message,
        };
    }

    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Error::Auth(message),
        StatusCode::NOT_FOUND => Error::NotFound(message),
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY | StatusCode::CONFLICT => {
            Error::Validation(message)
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
        return Some(msg.to_string());
    }
    if let Some(msg) = val.get("error_description").and_then(|v| v.as_str()) {
        return Some(msg.to_string());
    }
    if let Some(msg) = val.get("error").and_then(|v| v.as_str()) {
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

    #[test]
    fn never_reads_env_token_for_custom_host() {
        let opts = ClientOptions::default();
        assert!(resolve_token(ForgeKind::GitHub, false, &opts).is_none());

        let with_explicit = ClientOptions::default().with_token("custom-tok");
        let resolved = resolve_token(ForgeKind::GitHub, false, &with_explicit).unwrap();
        assert_eq!(resolved.expose_secret(), "custom-tok");
    }
}
