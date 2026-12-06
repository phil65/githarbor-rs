use githarbor::{CreatePrFromCurrentBranch, CreatePrFromLocalDiff, Workspace};
use pyo3::prelude::*;

use crate::error::err_to_py;
use crate::model::{PyCommitStatus, PyPullRequest, PyWorkspaceStatus};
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

    fn current_branch(&self) -> PyResult<Option<String>> {
        self.inner.current_branch().map_err(err_to_py)
    }

    fn head_sha(&self) -> PyResult<Option<String>> {
        self.inner.head_sha().map_err(err_to_py)
    }

    fn local_branches(&self) -> PyResult<Vec<String>> {
        self.inner.local_branches().map_err(err_to_py)
    }

    fn local_tags(&self) -> PyResult<Vec<String>> {
        self.inner.local_tags().map_err(err_to_py)
    }

    fn is_dirty(&self) -> PyResult<bool> {
        self.inner.is_dirty().map_err(err_to_py)
    }

    fn status(&self) -> PyResult<PyWorkspaceStatus> {
        self.inner
            .status()
            .map(PyWorkspaceStatus::from)
            .map_err(err_to_py)
    }

    #[pyo3(signature = (*, base_ref = None, include_untracked = false))]
    fn local_diff(&self, base_ref: Option<&str>, include_untracked: bool) -> PyResult<String> {
        self.inner
            .local_diff(base_ref, include_untracked)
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
}
