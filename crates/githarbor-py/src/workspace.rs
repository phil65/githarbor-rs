use githarbor::{
    CiLogMode, CiTriageOpts, CreatePrFromCurrentBranch, CreatePrFromLocalDiff, PrContextOpts,
    Workspace, WorkspaceBriefOpts,
};
use pyo3::prelude::*;

use crate::error::err_to_py;
use crate::model::{
    PyCiTriage, PyCommitStatus, PyPrContext, PyPullRequest, PyWorkspaceBrief, PyWorkspaceStatus,
};
use crate::repository::PyRepository;

#[pyclass(name = "Workspace")]
#[derive(Clone)]
pub struct PyWorkspace {
    pub(crate) inner: Workspace,
}

#[pymethods]
impl PyWorkspace {
    #[getter]
    fn root(&self) -> String {
        self.inner.root().display().to_string()
    }

    #[getter]
    fn remote_name(&self) -> &str {
        self.inner.remote_name()
    }

    #[getter]
    fn remote_url(&self) -> &str {
        self.inner.remote_url()
    }

    #[getter]
    fn remote(&self) -> PyRepository {
        PyRepository {
            inner: self.inner.remote().clone(),
        }
    }

    fn current_branch(&self, py: Python<'_>) -> PyResult<Option<String>> {
        py.detach(|| self.inner.current_branch()).map_err(err_to_py)
    }

    fn head_sha(&self, py: Python<'_>) -> PyResult<Option<String>> {
        py.detach(|| self.inner.head_sha()).map_err(err_to_py)
    }

    fn local_branches(&self, py: Python<'_>) -> PyResult<Vec<String>> {
        py.detach(|| self.inner.local_branches()).map_err(err_to_py)
    }

    fn local_tags(&self, py: Python<'_>) -> PyResult<Vec<String>> {
        py.detach(|| self.inner.local_tags()).map_err(err_to_py)
    }

    fn is_dirty(&self, py: Python<'_>) -> PyResult<bool> {
        py.detach(|| self.inner.is_dirty()).map_err(err_to_py)
    }

    fn status(&self, py: Python<'_>) -> PyResult<PyWorkspaceStatus> {
        py.detach(|| self.inner.status())
            .map(PyWorkspaceStatus::from)
            .map_err(err_to_py)
    }

    #[pyo3(signature = (*, base_ref = None, include_untracked = false))]
    fn local_diff(
        &self,
        py: Python<'_>,
        base_ref: Option<&str>,
        include_untracked: bool,
    ) -> PyResult<String> {
        py.detach(|| self.inner.local_diff(base_ref, include_untracked))
            .map_err(err_to_py)
    }

    fn current_pr<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let ws = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let pr = ws.current_pr().await.map_err(err_to_py)?;
            Ok(pr.map(PyPullRequest::from))
        })
    }

    fn current_status<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let ws = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            ws.current_status()
                .await
                .map(PyCommitStatus::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (title, body = "", *, base_branch = None, draft = false))]
    fn create_pr_from_current_branch<'py>(
        &self,
        py: Python<'py>,
        title: String,
        body: &str,
        base_branch: Option<String>,
        draft: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let ws = self.inner.clone();
        let req = CreatePrFromCurrentBranch {
            title,
            body: body.to_string(),
            base_branch,
            draft,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            ws.create_pr_from_current_branch(&req)
                .await
                .map(PyPullRequest::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (title, body = "", *, base_branch = None, head_branch = None, draft = false, include_untracked = false))]
    #[allow(clippy::too_many_arguments)]
    fn create_pr_from_local_diff<'py>(
        &self,
        py: Python<'py>,
        title: String,
        body: &str,
        base_branch: Option<String>,
        head_branch: Option<String>,
        draft: bool,
        include_untracked: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let ws = self.inner.clone();
        let req = CreatePrFromLocalDiff {
            title,
            body: body.to_string(),
            base_branch,
            head_branch,
            draft,
            include_untracked,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            ws.create_pr_from_local_diff(&req)
                .await
                .map(PyPullRequest::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, include_diff = true, max_diff_bytes = None, unresolved_threads_only = true))]
    fn current_pr_context<'py>(
        &self,
        py: Python<'py>,
        include_diff: bool,
        max_diff_bytes: Option<usize>,
        unresolved_threads_only: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let mut opts = PrContextOpts {
            include_diff,
            unresolved_threads_only,
            ..Default::default()
        };
        if let Some(max) = max_diff_bytes {
            opts.max_diff_bytes = max;
        }
        let ws = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let ctx = ws.current_pr_context(&opts).await.map_err(err_to_py)?;
            Ok(ctx.map(PyPrContext::from))
        })
    }

    #[pyo3(signature = (*, run_id = None, branch = None, log_mode = "error", max_failed_jobs = None, max_log_bytes_per_job = None, max_log_lines_per_job = None, strip_ansi = true))]
    #[allow(clippy::too_many_arguments)]
    fn ci_triage<'py>(
        &self,
        py: Python<'py>,
        run_id: Option<String>,
        branch: Option<String>,
        log_mode: &str,
        max_failed_jobs: Option<usize>,
        max_log_bytes_per_job: Option<usize>,
        max_log_lines_per_job: Option<usize>,
        strip_ansi: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let log_mode = match log_mode {
            "error" => CiLogMode::Error,
            "tail" => CiLogMode::Tail,
            other => {
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "unknown log_mode '{other}' (expected 'error' or 'tail')"
                )));
            }
        };
        let mut opts = CiTriageOpts {
            run_id,
            branch,
            log_mode,
            max_log_bytes_per_job,
            max_log_lines_per_job,
            strip_ansi,
            ..Default::default()
        };
        if let Some(n) = max_failed_jobs {
            opts.max_failed_jobs = n;
        }
        let ws = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            ws.ci_triage(&opts)
                .await
                .map(PyCiTriage::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, include_ci_triage = true, max_failed_jobs = None, max_log_bytes_per_job = None, max_log_lines_per_job = None))]
    fn brief<'py>(
        &self,
        py: Python<'py>,
        include_ci_triage: bool,
        max_failed_jobs: Option<usize>,
        max_log_bytes_per_job: Option<usize>,
        max_log_lines_per_job: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let mut opts = WorkspaceBriefOpts {
            include_ci_triage,
            max_log_bytes_per_job,
            max_log_lines_per_job,
            ..Default::default()
        };
        if let Some(n) = max_failed_jobs {
            opts.max_failed_jobs = n;
        }
        let ws = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            ws.brief(&opts)
                .await
                .map(PyWorkspaceBrief::from)
                .map_err(err_to_py)
        })
    }
}
