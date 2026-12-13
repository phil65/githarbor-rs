mod models;
mod repository;
mod workspace;

pub use models::*;
pub use repository::*;
pub use workspace::*;

use chrono::{DateTime, Utc};
use githarbor::{ClientOptions, ForgeKind};
use napi::bindgen_prelude::{Error as NapiError, Status};
use napi_derive::napi;

pub(crate) fn dt_opt(dt: Option<DateTime<Utc>>) -> Option<String> {
    dt.map(|d| d.to_rfc3339())
}

pub(crate) fn to_napi_err(err: githarbor::Error) -> NapiError {
    let status = match &err {
        githarbor::Error::Validation(_)
        | githarbor::Error::InvalidUrl(_)
        | githarbor::Error::Diff(_) => Status::InvalidArg,
        // Its own `code`, as that is all that JavaScript sees next to the message.
        githarbor::Error::HeadMoved { .. } => Status::Cancelled,
        _ => Status::GenericFailure,
    };
    NapiError::new(status, err.to_string())
}

#[napi(object)]
#[derive(Default)]
pub struct JsClientOptions {
    pub token: Option<String>,
    pub forge: Option<String>,
    pub base_url: Option<String>,
    pub cli_credentials: Option<bool>,
    pub timeout_secs: Option<f64>,
    pub max_retries: Option<u32>,
}

pub(crate) fn build_opts(opts: Option<JsClientOptions>) -> napi::Result<ClientOptions> {
    let mut out = ClientOptions::default();
    if let Some(o) = opts {
        if let Some(t) = o.token {
            out = out.with_token(t);
        }
        if let Some(f) = o.forge {
            let parsed: ForgeKind = f.parse().map_err(to_napi_err)?;
            out = out.with_forge(parsed);
        }
        if let Some(b) = o.base_url {
            out = out.with_base_url(b);
        }
        if let Some(cc) = o.cli_credentials {
            out = out.with_cli_credentials(cc);
        }
        if let Some(secs) = o.timeout_secs {
            if !secs.is_finite() || secs <= 0.0 {
                return Err(NapiError::new(
                    Status::InvalidArg,
                    "timeoutSecs must be a positive finite number",
                ));
            }
            let dur = std::time::Duration::try_from_secs_f64(secs)
                .map_err(|_| NapiError::new(Status::InvalidArg, "timeoutSecs is out of range"))?;
            out = out.with_timeout(dur);
        }
        if let Some(retries) = o.max_retries {
            out = out.with_max_retries(retries);
        }
    }
    Ok(out)
}

#[napi]
pub fn open(target: String, options: Option<JsClientOptions>) -> napi::Result<JsRepository> {
    let opts = build_opts(options)?;
    let inner = githarbor::open(&target, opts).map_err(to_napi_err)?;
    Ok(JsRepository::new(inner))
}

#[napi]
pub async fn open_auto(
    target: String,
    options: Option<JsClientOptions>,
) -> napi::Result<JsRepository> {
    let opts = build_opts(options)?;
    let inner = githarbor::open_auto(&target, opts)
        .await
        .map_err(to_napi_err)?;
    Ok(JsRepository::new(inner))
}

#[napi]
pub fn open_local(
    path: Option<String>,
    remote: Option<String>,
    options: Option<JsClientOptions>,
) -> napi::Result<JsRepository> {
    let opts = build_opts(options)?;
    let inner = githarbor::open_local(path.as_deref().unwrap_or("."), remote.as_deref(), opts)
        .map_err(to_napi_err)?;
    Ok(JsRepository::new(inner))
}

#[napi]
pub fn open_owner(url: String, options: Option<JsClientOptions>) -> napi::Result<JsOwner> {
    let opts = build_opts(options)?;
    let inner = githarbor::open_owner(&url, opts).map_err(to_napi_err)?;
    Ok(JsOwner::new(inner))
}

#[napi]
pub fn open_workspace(
    path: Option<String>,
    remote: Option<String>,
    options: Option<JsClientOptions>,
) -> napi::Result<JsWorkspace> {
    let opts = build_opts(options)?;
    let inner = githarbor::open_workspace(path.as_deref().unwrap_or("."), remote.as_deref(), opts)
        .map_err(to_napi_err)?;
    Ok(JsWorkspace::new(inner))
}

#[napi]
pub async fn open_workspace_auto(
    path: Option<String>,
    remote: Option<String>,
    options: Option<JsClientOptions>,
) -> napi::Result<JsWorkspace> {
    let opts = build_opts(options)?;
    let inner =
        githarbor::open_workspace_auto(path.as_deref().unwrap_or("."), remote.as_deref(), opts)
            .await
            .map_err(to_napi_err)?;
    Ok(JsWorkspace::new(inner))
}

#[napi]
pub fn resolve_local_remote(path: Option<String>, remote: Option<String>) -> napi::Result<String> {
    githarbor::resolve_local_remote(path.as_deref().unwrap_or("."), remote.as_deref())
        .map_err(to_napi_err)
}

#[napi]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
