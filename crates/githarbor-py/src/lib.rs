mod error;
mod model;
mod repository;
mod workspace;

use std::time::Duration;

use githarbor::{ClientOptions, ForgeKind};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::error::{err_to_py, register_exceptions};
use crate::model::register_models;
use crate::repository::{PyOwner, PyRepository};
use crate::workspace::PyWorkspace;

fn build_opts(
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
    timeout: Option<f64>,
    max_retries: Option<u32>,
) -> PyResult<ClientOptions> {
    let mut opts = ClientOptions::default().with_cli_credentials(cli_credentials);
    if let Some(t) = token {
        opts = opts.with_token(t);
    }
    if let Some(f) = forge {
        let parsed: ForgeKind = f.parse().map_err(err_to_py)?;
        opts = opts.with_forge(parsed);
    }
    if let Some(b) = base_url {
        opts = opts.with_base_url(b);
    }
    if let Some(secs) = timeout {
        if !secs.is_finite() || secs <= 0.0 {
            return Err(PyValueError::new_err(
                "timeout must be a positive finite number of seconds",
            ));
        }
        let dur = Duration::try_from_secs_f64(secs)
            .map_err(|_| PyValueError::new_err("timeout is out of range for Duration"))?;
        opts = opts.with_timeout(dur);
    }
    if let Some(retries) = max_retries {
        opts = opts.with_max_retries(retries);
    }
    Ok(opts)
}

#[pyfunction]
#[pyo3(signature = (target, *, token = None, forge = None, base_url = None, cli_credentials = true, timeout = None, max_retries = None))]
#[allow(clippy::too_many_arguments)]
fn open(
    py: Python<'_>,
    target: &str,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
    timeout: Option<f64>,
    max_retries: Option<u32>,
) -> PyResult<PyRepository> {
    let opts = build_opts(
        token,
        forge,
        base_url,
        cli_credentials,
        timeout,
        max_retries,
    )?;
    let repo = py
        .detach(|| githarbor::open(target, opts))
        .map_err(err_to_py)?;
    Ok(PyRepository { inner: repo })
}

#[pyfunction]
#[pyo3(signature = (path = ".", *, remote = None, token = None, forge = None, base_url = None, cli_credentials = true, timeout = None, max_retries = None))]
#[allow(clippy::too_many_arguments)]
fn open_local(
    py: Python<'_>,
    path: &str,
    remote: Option<&str>,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
    timeout: Option<f64>,
    max_retries: Option<u32>,
) -> PyResult<PyRepository> {
    let opts = build_opts(
        token,
        forge,
        base_url,
        cli_credentials,
        timeout,
        max_retries,
    )?;
    let repo = py
        .detach(|| githarbor::open_local(path, remote, opts))
        .map_err(err_to_py)?;
    Ok(PyRepository { inner: repo })
}

#[pyfunction]
#[pyo3(signature = (url, *, token = None, forge = None, base_url = None, cli_credentials = true, timeout = None, max_retries = None))]
#[allow(clippy::too_many_arguments)]
fn open_owner(
    py: Python<'_>,
    url: &str,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
    timeout: Option<f64>,
    max_retries: Option<u32>,
) -> PyResult<PyOwner> {
    let opts = build_opts(
        token,
        forge,
        base_url,
        cli_credentials,
        timeout,
        max_retries,
    )?;
    let owner = py
        .detach(|| githarbor::open_owner(url, opts))
        .map_err(err_to_py)?;
    Ok(PyOwner { inner: owner })
}

#[pyfunction]
#[pyo3(signature = (target, *, token = None, forge = None, base_url = None, cli_credentials = true, timeout = None, max_retries = None))]
#[allow(clippy::too_many_arguments)]
fn open_auto<'py>(
    py: Python<'py>,
    target: String,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
    timeout: Option<f64>,
    max_retries: Option<u32>,
) -> PyResult<Bound<'py, PyAny>> {
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let opts = build_opts(
            token,
            forge,
            base_url,
            cli_credentials,
            timeout,
            max_retries,
        )?;
        let repo = githarbor::open_auto(&target, opts)
            .await
            .map_err(err_to_py)?;
        Ok(PyRepository { inner: repo })
    })
}

#[pyfunction]
#[pyo3(signature = (path = ".", *, remote = None, token = None, forge = None, base_url = None, cli_credentials = true, timeout = None, max_retries = None))]
#[allow(clippy::too_many_arguments)]
fn open_workspace(
    py: Python<'_>,
    path: &str,
    remote: Option<&str>,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
    timeout: Option<f64>,
    max_retries: Option<u32>,
) -> PyResult<PyWorkspace> {
    let opts = build_opts(
        token,
        forge,
        base_url,
        cli_credentials,
        timeout,
        max_retries,
    )?;
    let ws = py
        .detach(|| githarbor::open_workspace(path, remote, opts))
        .map_err(err_to_py)?;
    Ok(PyWorkspace { inner: ws })
}

#[pyfunction]
#[pyo3(signature = (path = ".", *, remote = None, token = None, forge = None, base_url = None, cli_credentials = true, timeout = None, max_retries = None))]
#[allow(clippy::too_many_arguments)]
fn open_workspace_auto<'py>(
    py: Python<'py>,
    path: &str,
    remote: Option<String>,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
    timeout: Option<f64>,
    max_retries: Option<u32>,
) -> PyResult<Bound<'py, PyAny>> {
    let path = path.to_string();
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let opts = build_opts(
            token,
            forge,
            base_url,
            cli_credentials,
            timeout,
            max_retries,
        )?;
        let ws = githarbor::open_workspace_auto(&path, remote.as_deref(), opts)
            .await
            .map_err(err_to_py)?;
        Ok(PyWorkspace { inner: ws })
    })
}

#[pyfunction]
#[pyo3(signature = (path = ".", *, remote = None))]
fn resolve_local_remote(py: Python<'_>, path: &str, remote: Option<&str>) -> PyResult<String> {
    py.detach(|| githarbor::resolve_local_remote(path, remote))
        .map_err(err_to_py)
}

#[pymodule]
fn _githarbor_rs(m: &Bound<'_, PyModule>) -> PyResult<()> {
    register_exceptions(m)?;
    register_models(m)?;
    m.add_class::<PyRepository>()?;
    m.add_class::<PyOwner>()?;
    m.add_class::<PyWorkspace>()?;
    m.add_function(wrap_pyfunction!(open, m)?)?;
    m.add_function(wrap_pyfunction!(open_auto, m)?)?;
    m.add_function(wrap_pyfunction!(open_local, m)?)?;
    m.add_function(wrap_pyfunction!(open_owner, m)?)?;
    m.add_function(wrap_pyfunction!(open_workspace, m)?)?;
    m.add_function(wrap_pyfunction!(open_workspace_auto, m)?)?;
    m.add_function(wrap_pyfunction!(resolve_local_remote, m)?)?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
