//! Request plumbing shared by the repository and the owner provider: auth, paths, pagination.

use std::collections::HashSet;
use std::future::Future;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::header::HeaderMap;
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use tokio::task::JoinSet;

use super::types::AzList;
use crate::error::{Error, Result};
use crate::http::{AuthScheme, HttpClient, encode_segment, resolve_token};
use crate::model::{ClientOptions, ForgeKind};

/// Pinned REST API version: the newest one Azure DevOps marks as released (7.2 is a preview).
pub(super) const API_VERSION: &str = "7.1";

/// Requests in flight for per-item lookups (blobs, full messages).
const CONCURRENCY: usize = 8;

pub(super) const PAGE: usize = 100;

pub(super) fn not_supported(feature: &'static str) -> Error {
    Error::NotSupported {
        feature,
        forge: ForgeKind::AzureDevOps,
    }
}

/// A Microsoft Entra access token (JWT) as opposed to a personal access token.
fn is_jwt(token: &str) -> bool {
    token.starts_with("eyJ") && token.split('.').count() == 3
}

pub(super) fn make_http(
    api_base_url: &str,
    host: &str,
    is_default_host: bool,
    opts: &ClientOptions,
) -> Result<HttpClient> {
    let token = resolve_token(ForgeKind::AzureDevOps, host, is_default_host, opts);
    let (scheme, token) = match token {
        Some(t) if is_jwt(t.expose_secret()) => (AuthScheme::Bearer, Some(t)),
        // A personal access token is the password of an empty user name.
        Some(t) => {
            let pair = SecretString::from(format!(":{}", t.expose_secret()));
            let encoded = BASE64.encode(pair.expose_secret());
            (AuthScheme::Basic, Some(SecretString::from(encoded)))
        }
        None => (AuthScheme::Basic, None),
    };
    Ok(
        HttpClient::new(api_base_url, scheme, token, HeaderMap::new(), opts)?
            .with_sign_in_detection(),
    )
}

/// Percent-encode a decoded `a/b c` name path segment by segment.
pub(super) fn encode_path(path: &str) -> String {
    path.split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// `{scope}/_apis/{suffix}` with the `api-version`; `suffix` may carry a query already.
pub(super) fn api_path(scope: &str, suffix: &str, version: &str) -> String {
    let separator = if suffix.contains('?') { '&' } else { '?' };
    format!("{scope}/_apis/{suffix}{separator}api-version={version}")
}

/// Split an owner into `(organization, project)`. The last segment is the project, unless the
/// owner is an organization or the `DefaultCollection` of an Azure DevOps Server.
pub(super) fn split_owner(owner: &str) -> (String, Option<String>) {
    match owner.rsplit_once('/') {
        Some((org, project)) if !project.eq_ignore_ascii_case("DefaultCollection") => {
            (org.to_string(), Some(project.to_string()))
        }
        _ => (owner.to_string(), None),
    }
}

/// Filtered, limited accumulation of pages.
struct Collector<T, F> {
    items: Vec<T>,
    limit: Option<usize>,
    predicate: F,
}

impl<T, F: FnMut(&T) -> bool> Collector<T, F> {
    /// Add a page; `true` once `limit` is reached.
    fn add(&mut self, page: Vec<T>) -> bool {
        for item in page {
            if (self.predicate)(&item) {
                self.items.push(item);
                if self.limit.is_some_and(|max| self.items.len() >= max) {
                    return true;
                }
            }
        }
        false
    }
}

/// Page through a list that returns `x-ms-continuationtoken` until the header is gone.
pub(super) async fn paginate_token<T: DeserializeOwned>(
    http: &HttpClient,
    path: &str,
    query: &[(&str, String)],
    limit: Option<usize>,
    predicate: impl FnMut(&T) -> bool,
) -> Result<Vec<T>> {
    let mut out = Collector {
        items: Vec::new(),
        limit,
        predicate,
    };
    if limit == Some(0) {
        return Ok(out.items);
    }
    let mut seen = HashSet::new();
    let mut token: Option<String> = None;
    loop {
        let mut q = query.to_vec();
        q.push(("$top", PAGE.to_string()));
        if let Some(ref t) = token {
            q.push(("continuationToken", t.clone()));
        }
        let (page, headers): (AzList<T>, HeaderMap) = http.get_json_with_headers(path, &q).await?;
        if out.add(page.value) {
            return Ok(out.items);
        }
        token = headers
            .get("x-ms-continuationtoken")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        match token {
            Some(ref t) if !seen.insert(t.clone()) => {
                return Err(Error::Validation(format!(
                    "Azure DevOps returned a repeated continuation token for '{path}'"
                )));
            }
            Some(_) => {}
            None => return Ok(out.items),
        }
    }
}

/// Page through a list with skip / top parameters (`names`) until a page is not full.
pub(super) async fn paginate_skip<T: DeserializeOwned>(
    http: &HttpClient,
    path: &str,
    query: &[(&str, String)],
    names: (&str, &str),
    limit: Option<usize>,
    predicate: impl FnMut(&T) -> bool,
) -> Result<Vec<T>> {
    let mut out = Collector {
        items: Vec::new(),
        limit,
        predicate,
    };
    if limit == Some(0) {
        return Ok(out.items);
    }
    let mut skip = 0;
    loop {
        let mut q = query.to_vec();
        q.push((names.0, skip.to_string()));
        q.push((names.1, PAGE.to_string()));
        let page: AzList<T> = http.get_json(path, &q).await?;
        let count = page.value.len();
        if out.add(page.value) || count < PAGE {
            return Ok(out.items);
        }
        skip += count;
    }
}

/// Run `f` over `items` with bounded concurrency, keeping the order; the first error wins.
pub(super) async fn map_concurrent<T, R, F, Fut>(items: Vec<T>, f: F) -> Result<Vec<R>>
where
    R: Send + 'static,
    F: Fn(T) -> Fut,
    Fut: Future<Output = Result<R>> + Send + 'static,
{
    let mut results: Vec<Option<R>> = std::iter::repeat_with(|| None).take(items.len()).collect();
    let mut pending = items.into_iter().enumerate();
    let mut running = JoinSet::new();
    loop {
        while running.len() < CONCURRENCY {
            let Some((index, item)) = pending.next() else {
                break;
            };
            let task = f(item);
            running.spawn(async move { (index, task.await) });
        }
        let Some(joined) = running.join_next().await else {
            break;
        };
        let (index, result) = joined.map_err(|e| Error::Io(std::io::Error::other(e)))?;
        results[index] = Some(result?);
    }
    Ok(results.into_iter().flatten().collect())
}
