#[cfg(feature = "azure_devops")]
pub mod azure_devops;
#[cfg(feature = "bitbucket")]
pub mod bitbucket;
#[cfg(feature = "cursor_origin")]
pub mod cursor_origin;
#[cfg(feature = "gitcafe")]
pub mod gitcafe;
#[cfg(feature = "gitea")]
pub mod gitea;
#[cfg(feature = "github")]
pub mod github;
#[cfg(feature = "gitlab")]
pub mod gitlab;
#[cfg(feature = "gitly")]
pub mod gitly;
#[cfg(feature = "tanstack_source")]
pub mod tanstack_source;

#[cfg_attr(
    not(any(
        feature = "github",
        feature = "gitlab",
        feature = "azure_devops",
        feature = "bitbucket",
        feature = "gitcafe",
        feature = "tanstack_source"
    )),
    allow(dead_code)
)]
pub(crate) fn json_id_string(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        serde_json::Value::Number(n) if n.is_u64() || n.is_i64() => Some(n.to_string()),
        _ => None,
    }
}

#[cfg_attr(
    not(any(
        feature = "github",
        feature = "gitlab",
        feature = "azure_devops",
        feature = "tanstack_source"
    )),
    allow(dead_code)
)]
pub(crate) fn json_non_empty_str(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Parse a successful `dispatch_workflow` response body into [`crate::model::DispatchedRun`].
///
/// Empty or non-JSON bodies succeed with `None` fields rather than failing after the forge already
/// started the run (a caller retrying on a decode error would start a second run).
#[cfg_attr(
    not(any(
        feature = "github",
        feature = "gitlab",
        feature = "azure_devops",
        feature = "bitbucket",
        feature = "gitcafe",
        feature = "tanstack_source"
    )),
    allow(dead_code)
)]
pub(crate) fn parse_dispatched_run<F>(body: &str, extract: F) -> crate::model::DispatchedRun
where
    F: FnOnce(&serde_json::Value) -> crate::model::DispatchedRun,
{
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return crate::model::DispatchedRun::default();
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(val) => extract(&val),
        Err(_) => crate::model::DispatchedRun::default(),
    }
}
