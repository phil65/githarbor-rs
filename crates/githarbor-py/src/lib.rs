mod error;
mod model;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use githarbor::{
    ClientOptions, ContributorSort, CreateIssue, CreateLabel, CreateMilestone,
    CreatePrFromCurrentBranch, CreatePrFromLocalDiff, CreatePullRequest, CreatePullRequestFromDiff,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DispatchWorkflow,
    DownloadOpts, ForgeKind, GetLatestReleaseOpts, IssueState, IssueStateFilter, ListCommitsOpts,
    ListContributorsOpts, ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts,
    ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod, MergePullRequest, Owner,
    PullRequestStateFilter, Repository, ReviewEvent, SearchCodeOpts, SearchCommitsOpts,
    SearchIssuesOpts, SubmitReview, UpdateIssue, UpdatePullRequest, UploadReleaseAsset, Workspace,
};
use pyo3::prelude::*;

use crate::error::{err_to_py, register_exceptions};
use crate::model::{
    PyAsset, PyBranch, PyCapabilities, PyCodeSearchResult, PyComment, PyCommit, PyCommitStatus,
    PyCompareResult, PyDiffFile, PyFileContent, PyFileEntry, PyIssue, PyLabel, PyLanguageStats,
    PyMilestone, PyPullRequest, PyRateLimit, PyReaction, PyRelease, PyRepoInfo, PyReviewThread,
    PyTag, PyUser, PyWorkflow, PyWorkflowArtifact, PyWorkflowJob, PyWorkflowRun, PyWorkspaceStatus,
    json_to_py, register_models,
};

fn build_opts(
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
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
    Ok(opts)
}

#[pyclass(name = "Repository")]
#[derive(Clone)]
pub struct PyRepository {
    inner: Repository,
}

#[pymethods]
impl PyRepository {
    #[getter]
    fn forge(&self) -> String {
        self.inner.forge().to_string()
    }

    #[getter]
    fn owner(&self) -> &str {
        self.inner.owner()
    }

    #[getter]
    fn name(&self) -> &str {
        self.inner.name()
    }

    #[getter]
    fn capabilities(&self) -> PyCapabilities {
        self.inner.capabilities().into()
    }

    fn __repr__(&self) -> String {
        format!(
            "<Repository {} {}/{}>",
            self.inner.forge(),
            self.inner.owner(),
            self.inner.name()
        )
    }

    fn get_info<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_info()
                .await
                .map(PyRepoInfo::from)
                .map_err(err_to_py)
        })
    }

    fn get_owner_user<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_owner_user()
                .await
                .map(PyUser::from)
                .map_err(err_to_py)
        })
    }

    fn get_languages<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_languages()
                .await
                .map(PyLanguageStats::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, sort_by = "commits", limit = None))]
    fn get_contributors<'py>(
        &self,
        py: Python<'py>,
        sort_by: &str,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let sort_by = match sort_by {
            "name" => ContributorSort::Name,
            _ => ContributorSort::Commits,
        };
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let users = repo
                .get_contributors(&ListContributorsOpts { sort_by, limit })
                .await
                .map_err(err_to_py)?;
            Ok(users.into_iter().map(PyUser::from).collect::<Vec<_>>())
        })
    }

    fn get_rate_limit<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let rl = repo.get_rate_limit().await.map_err(err_to_py)?;
            Ok(rl.map(PyRateLimit::from))
        })
    }

    fn get_commit_status<'py>(
        &self,
        py: Python<'py>,
        git_ref: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_commit_status(&git_ref)
                .await
                .map(PyCommitStatus::from)
                .map_err(err_to_py)
        })
    }

    fn get_branch<'py>(&self, py: Python<'py>, name: String) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_branch(&name)
                .await
                .map(PyBranch::from)
                .map_err(err_to_py)
        })
    }

    fn list_branches<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_branches().await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyBranch::from).collect::<Vec<_>>())
        })
    }

    fn create_branch<'py>(
        &self,
        py: Python<'py>,
        name: String,
        base_commit: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.create_branch(&name, &base_commit)
                .await
                .map(PyBranch::from)
                .map_err(err_to_py)
        })
    }

    fn compare_branches<'py>(
        &self,
        py: Python<'py>,
        base: String,
        head: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.compare_branches(&base, &head)
                .await
                .map(PyCompareResult::from)
                .map_err(err_to_py)
        })
    }

    fn get_tag<'py>(&self, py: Python<'py>, name: String) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_tag(&name)
                .await
                .map(PyTag::from)
                .map_err(err_to_py)
        })
    }

    fn list_tags<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_tags().await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyTag::from).collect::<Vec<_>>())
        })
    }

    fn get_commit<'py>(&self, py: Python<'py>, sha: String) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_commit(&sha)
                .await
                .map(PyCommit::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, branch = None, author = None, path = None, limit = None))]
    fn list_commits<'py>(
        &self,
        py: Python<'py>,
        branch: Option<String>,
        author: Option<String>,
        path: Option<String>,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo
                .list_commits(&ListCommitsOpts {
                    branch,
                    author,
                    path,
                    limit,
                    ..Default::default()
                })
                .await
                .map_err(err_to_py)?;
            Ok(items.into_iter().map(PyCommit::from).collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (query, *, branch = None, path = None, limit = None))]
    fn search_commits<'py>(
        &self,
        py: Python<'py>,
        query: String,
        branch: Option<String>,
        path: Option<String>,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo
                .search_commits(
                    &query,
                    &SearchCommitsOpts {
                        branch,
                        path,
                        limit,
                    },
                )
                .await
                .map_err(err_to_py)?;
            Ok(items.into_iter().map(PyCommit::from).collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (path, *, git_ref = None))]
    fn get_file<'py>(
        &self,
        py: Python<'py>,
        path: String,
        git_ref: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_file(&path, git_ref.as_deref())
                .await
                .map(PyFileContent::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (path = "", *, git_ref = None, recursive = false))]
    fn list_tree<'py>(
        &self,
        py: Python<'py>,
        path: &str,
        git_ref: Option<String>,
        recursive: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let path = path.to_string();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo
                .list_tree(&path, git_ref.as_deref(), recursive)
                .await
                .map_err(err_to_py)?;
            Ok(items.into_iter().map(PyFileEntry::from).collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (path, destination, *, git_ref = None, recursive = false))]
    fn download<'py>(
        &self,
        py: Python<'py>,
        path: String,
        destination: PathBuf,
        git_ref: Option<String>,
        recursive: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let paths = repo
                .download(&path, destination, &DownloadOpts { git_ref, recursive })
                .await
                .map_err(err_to_py)?;
            Ok(paths
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect::<Vec<_>>())
        })
    }

    fn get_issue<'py>(&self, py: Python<'py>, number: u64) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_issue(number)
                .await
                .map(PyIssue::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, state = "open", labels = None, limit = None))]
    fn list_issues<'py>(
        &self,
        py: Python<'py>,
        state: &str,
        labels: Option<Vec<String>>,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let state: IssueStateFilter = state.parse().map_err(err_to_py)?;
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo
                .list_issues(&ListIssuesOpts {
                    state,
                    labels: labels.unwrap_or_default(),
                    limit,
                })
                .await
                .map_err(err_to_py)?;
            Ok(items.into_iter().map(PyIssue::from).collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (title, body = "", *, labels = None, assignees = None))]
    fn create_issue<'py>(
        &self,
        py: Python<'py>,
        title: String,
        body: &str,
        labels: Option<Vec<String>>,
        assignees: Option<Vec<String>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let req = CreateIssue {
            title,
            body: body.to_string(),
            labels: labels.unwrap_or_default(),
            assignees: assignees.unwrap_or_default(),
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.create_issue(&req)
                .await
                .map(PyIssue::from)
                .map_err(err_to_py)
        })
    }

    fn add_issue_comment<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        body: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.add_issue_comment(number, &body)
                .await
                .map(PyComment::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (number, *, title = None, body = None, state = None, labels = None, assignees = None))]
    #[allow(clippy::too_many_arguments)]
    fn update_issue<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        title: Option<String>,
        body: Option<String>,
        state: Option<&str>,
        labels: Option<Vec<String>>,
        assignees: Option<Vec<String>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let state = match state {
            Some("open") => Some(IssueState::Open),
            Some("closed") => Some(IssueState::Closed),
            Some(other) => {
                return Err(err_to_py(githarbor::Error::Validation(format!(
                    "invalid issue state: '{other}'"
                ))));
            }
            None => None,
        };
        let repo = self.inner.clone();
        let req = UpdateIssue {
            title,
            body,
            state,
            labels,
            assignees,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.update_issue(number, &req)
                .await
                .map(PyIssue::from)
                .map_err(err_to_py)
        })
    }

    fn list_issue_comments<'py>(
        &self,
        py: Python<'py>,
        number: u64,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_issue_comments(number).await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyComment::from).collect::<Vec<_>>())
        })
    }

    fn list_issue_reactions<'py>(
        &self,
        py: Python<'py>,
        number: u64,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_issue_reactions(number).await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyReaction::from).collect::<Vec<_>>())
        })
    }

    fn add_issue_reaction<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        content: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.add_issue_reaction(number, &content)
                .await
                .map(PyReaction::from)
                .map_err(err_to_py)
        })
    }

    fn remove_issue_reaction<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        reaction: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.remove_issue_reaction(number, &reaction)
                .await
                .map_err(err_to_py)
        })
    }

    fn list_pr_reactions<'py>(&self, py: Python<'py>, number: u64) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_pr_reactions(number).await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyReaction::from).collect::<Vec<_>>())
        })
    }

    fn add_pr_reaction<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        content: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.add_pr_reaction(number, &content)
                .await
                .map(PyReaction::from)
                .map_err(err_to_py)
        })
    }

    fn remove_pr_reaction<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        reaction: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.remove_pr_reaction(number, &reaction)
                .await
                .map_err(err_to_py)
        })
    }

    fn update_issue_comment<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        comment_id: String,
        body: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.update_issue_comment(number, &comment_id, &body)
                .await
                .map(PyComment::from)
                .map_err(err_to_py)
        })
    }

    fn delete_issue_comment<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        comment_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.delete_issue_comment(number, &comment_id)
                .await
                .map_err(err_to_py)
        })
    }

    fn update_pr_comment<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        comment_id: String,
        body: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.update_pr_comment(number, &comment_id, &body)
                .await
                .map(PyComment::from)
                .map_err(err_to_py)
        })
    }

    fn delete_pr_comment<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        comment_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.delete_pr_comment(number, &comment_id)
                .await
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (number, comment_id, *, is_pr = false))]
    fn list_comment_reactions<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        comment_id: String,
        is_pr: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo
                .list_comment_reactions(number, &comment_id, is_pr)
                .await
                .map_err(err_to_py)?;
            Ok(items.into_iter().map(PyReaction::from).collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (number, comment_id, content, *, is_pr = false))]
    fn add_comment_reaction<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        comment_id: String,
        content: String,
        is_pr: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.add_comment_reaction(number, &comment_id, &content, is_pr)
                .await
                .map(PyReaction::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (number, comment_id, reaction, *, is_pr = false))]
    fn remove_comment_reaction<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        comment_id: String,
        reaction: String,
        is_pr: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.remove_comment_reaction(number, &comment_id, &reaction, is_pr)
                .await
                .map_err(err_to_py)
        })
    }

    fn list_pr_review_threads<'py>(
        &self,
        py: Python<'py>,
        number: u64,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo
                .list_pr_review_threads(number)
                .await
                .map_err(err_to_py)?;
            Ok(items
                .into_iter()
                .map(PyReviewThread::from)
                .collect::<Vec<_>>())
        })
    }

    fn reply_pr_review_thread<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        thread_id: String,
        body: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.reply_pr_review_thread(number, &thread_id, &body)
                .await
                .map(PyComment::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (number, thread_id, *, resolved = true))]
    fn resolve_pr_review_thread<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        thread_id: String,
        resolved: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.resolve_pr_review_thread(number, &thread_id, resolved)
                .await
                .map_err(err_to_py)
        })
    }

    fn get_pull_request<'py>(&self, py: Python<'py>, number: u64) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_pull_request(number)
                .await
                .map(PyPullRequest::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, state = "open", head_branch = None, limit = None))]
    fn list_pull_requests<'py>(
        &self,
        py: Python<'py>,
        state: &str,
        head_branch: Option<String>,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let state: PullRequestStateFilter = state.parse().map_err(err_to_py)?;
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo
                .list_pull_requests(&ListPullRequestsOpts {
                    state,
                    head_branch,
                    limit,
                })
                .await
                .map_err(err_to_py)?;
            Ok(items
                .into_iter()
                .map(PyPullRequest::from)
                .collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (title, body, head_branch, base_branch, *, draft = false))]
    fn create_pull_request<'py>(
        &self,
        py: Python<'py>,
        title: String,
        body: String,
        head_branch: String,
        base_branch: String,
        draft: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let req = CreatePullRequest {
            title,
            body,
            head_branch,
            base_branch,
            draft,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.create_pull_request(&req)
                .await
                .map(PyPullRequest::from)
                .map_err(err_to_py)
        })
    }

    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (title, body, base_branch, diff, *, head_branch = None, draft = false))]
    fn create_pull_request_from_diff<'py>(
        &self,
        py: Python<'py>,
        title: String,
        body: String,
        base_branch: String,
        diff: String,
        head_branch: Option<String>,
        draft: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let req = CreatePullRequestFromDiff {
            title,
            body,
            base_branch,
            diff,
            head_branch,
            draft,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.create_pull_request_from_diff(&req)
                .await
                .map(PyPullRequest::from)
                .map_err(err_to_py)
        })
    }

    fn add_pr_comment<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        body: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.add_pr_comment(number, &body)
                .await
                .map(PyComment::from)
                .map_err(err_to_py)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn add_pr_review_comment<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        body: String,
        commit_id: String,
        path: String,
        line: u64,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let req = CreatePullRequestReviewComment {
            number,
            body,
            commit_id,
            path,
            line,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.add_pr_review_comment(&req)
                .await
                .map(PyComment::from)
                .map_err(err_to_py)
        })
    }

    fn get_release<'py>(&self, py: Python<'py>, tag: String) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_release(&tag)
                .await
                .map(PyRelease::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, include_drafts = false, include_prereleases = false))]
    fn get_latest_release<'py>(
        &self,
        py: Python<'py>,
        include_drafts: bool,
        include_prereleases: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_latest_release(&GetLatestReleaseOpts {
                include_drafts,
                include_prereleases,
            })
            .await
            .map(PyRelease::from)
            .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, include_drafts = false, include_prereleases = false, limit = None))]
    fn list_releases<'py>(
        &self,
        py: Python<'py>,
        include_drafts: bool,
        include_prereleases: bool,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo
                .list_releases(&ListReleasesOpts {
                    include_drafts,
                    include_prereleases,
                    limit,
                })
                .await
                .map_err(err_to_py)?;
            Ok(items.into_iter().map(PyRelease::from).collect::<Vec<_>>())
        })
    }

    fn list_workflows<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_workflows().await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyWorkflow::from).collect::<Vec<_>>())
        })
    }

    fn get_workflow<'py>(
        &self,
        py: Python<'py>,
        workflow_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_workflow(&workflow_id)
                .await
                .map(PyWorkflow::from)
                .map_err(err_to_py)
        })
    }

    fn get_workflow_run<'py>(
        &self,
        py: Python<'py>,
        run_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_workflow_run(&run_id)
                .await
                .map(PyWorkflowRun::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, workflow_id = None, branch = None, status = None, limit = None))]
    fn list_workflow_runs<'py>(
        &self,
        py: Python<'py>,
        workflow_id: Option<String>,
        branch: Option<String>,
        status: Option<String>,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let opts = ListWorkflowRunsOpts {
            workflow_id,
            branch,
            status,
            limit,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_workflow_runs(&opts).await.map_err(err_to_py)?;
            Ok(items
                .into_iter()
                .map(PyWorkflowRun::from)
                .collect::<Vec<_>>())
        })
    }

    fn list_workflow_jobs<'py>(
        &self,
        py: Python<'py>,
        run_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_workflow_jobs(&run_id).await.map_err(err_to_py)?;
            Ok(items
                .into_iter()
                .map(PyWorkflowJob::from)
                .collect::<Vec<_>>())
        })
    }

    fn get_job_logs<'py>(&self, py: Python<'py>, job_id: String) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_job_logs(&job_id).await.map_err(err_to_py)
        })
    }

    #[pyo3(signature = (workflow_id, git_ref = "main", *, inputs = None))]
    fn dispatch_workflow<'py>(
        &self,
        py: Python<'py>,
        workflow_id: String,
        git_ref: &str,
        inputs: Option<HashMap<String, String>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let req = DispatchWorkflow {
            workflow_id,
            git_ref: git_ref.to_string(),
            inputs: inputs
                .map(|m| m.into_iter().collect::<BTreeMap<_, _>>())
                .unwrap_or_default(),
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.dispatch_workflow(&req).await.map_err(err_to_py)
        })
    }

    #[pyo3(signature = (run_id, *, failed_only = false))]
    fn rerun_workflow_run<'py>(
        &self,
        py: Python<'py>,
        run_id: String,
        failed_only: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.rerun_workflow_run(&run_id, failed_only)
                .await
                .map_err(err_to_py)
        })
    }

    fn cancel_workflow_run<'py>(
        &self,
        py: Python<'py>,
        run_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.cancel_workflow_run(&run_id).await.map_err(err_to_py)
        })
    }

    fn list_workflow_artifacts<'py>(
        &self,
        py: Python<'py>,
        run_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo
                .list_workflow_artifacts(&run_id)
                .await
                .map_err(err_to_py)?;
            Ok(items
                .into_iter()
                .map(PyWorkflowArtifact::from)
                .collect::<Vec<_>>())
        })
    }

    fn download_workflow_artifact<'py>(
        &self,
        py: Python<'py>,
        artifact_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let bytes = repo
                .download_workflow_artifact(&artifact_id)
                .await
                .map_err(err_to_py)?;
            Ok(Python::attach(|py| {
                pyo3::types::PyBytes::new(py, &bytes).unbind()
            }))
        })
    }

    fn download_workflow_artifact_to<'py>(
        &self,
        py: Python<'py>,
        artifact_id: String,
        destination: PathBuf,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.download_workflow_artifact_to(&artifact_id, destination)
                .await
                .map_err(err_to_py)
        })
    }

    fn list_labels<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_labels().await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyLabel::from).collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (name, color, *, description = None))]
    fn create_label<'py>(
        &self,
        py: Python<'py>,
        name: String,
        color: String,
        description: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let req = CreateLabel {
            name,
            color,
            description,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.create_label(&req)
                .await
                .map(PyLabel::from)
                .map_err(err_to_py)
        })
    }

    fn delete_label<'py>(&self, py: Python<'py>, name: String) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.delete_label(&name).await.map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, state = "open"))]
    fn list_milestones<'py>(&self, py: Python<'py>, state: &str) -> PyResult<Bound<'py, PyAny>> {
        let state: IssueStateFilter = state.parse().map_err(err_to_py)?;
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_milestones(state).await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyMilestone::from).collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (title, *, description = None, due_on = None))]
    fn create_milestone<'py>(
        &self,
        py: Python<'py>,
        title: String,
        description: Option<String>,
        due_on: Option<&str>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let due_on = match due_on {
            Some(s) => Some(
                chrono::DateTime::parse_from_rfc3339(s)
                    .map(|dt| dt.with_timezone(&chrono::Utc))
                    .map_err(|e| {
                        err_to_py(githarbor::Error::Validation(format!(
                            "invalid RFC 3339 due_on timestamp '{s}': {e}"
                        )))
                    })?,
            ),
            None => None,
        };
        let repo = self.inner.clone();
        let req = CreateMilestone {
            title,
            description,
            due_on,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.create_milestone(&req)
                .await
                .map(PyMilestone::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (number, *, title = None, body = None, state = None, base_branch = None))]
    fn update_pull_request<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        title: Option<String>,
        body: Option<String>,
        state: Option<&str>,
        base_branch: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let state = match state {
            Some("open") => Some(IssueState::Open),
            Some("closed") => Some(IssueState::Closed),
            Some(other) => {
                return Err(err_to_py(githarbor::Error::Validation(format!(
                    "invalid PR state: '{other}'"
                ))));
            }
            None => None,
        };
        let repo = self.inner.clone();
        let req = UpdatePullRequest {
            title,
            body,
            state,
            base_branch,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.update_pull_request(number, &req)
                .await
                .map(PyPullRequest::from)
                .map_err(err_to_py)
        })
    }

    fn list_pr_files<'py>(&self, py: Python<'py>, number: u64) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_pr_files(number).await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyDiffFile::from).collect::<Vec<_>>())
        })
    }

    fn get_pr_diff<'py>(&self, py: Python<'py>, number: u64) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.get_pr_diff(number).await.map_err(err_to_py)
        })
    }

    fn list_pr_comments<'py>(&self, py: Python<'py>, number: u64) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.list_pr_comments(number).await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyComment::from).collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (number, event, body = ""))]
    fn submit_pr_review<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        event: &str,
        body: &str,
    ) -> PyResult<Bound<'py, PyAny>> {
        let event: ReviewEvent = event.parse().map_err(err_to_py)?;
        let repo = self.inner.clone();
        let req = SubmitReview {
            event,
            body: body.to_string(),
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.submit_pr_review(number, &req)
                .await
                .map(PyComment::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (number, *, method = "merge", commit_title = None, commit_message = None, delete_branch = false))]
    fn merge_pull_request<'py>(
        &self,
        py: Python<'py>,
        number: u64,
        method: &str,
        commit_title: Option<String>,
        commit_message: Option<String>,
        delete_branch: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let method: MergeMethod = method.parse().map_err(err_to_py)?;
        let repo = self.inner.clone();
        let req = MergePullRequest {
            method,
            commit_title,
            commit_message,
            delete_branch,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.merge_pull_request(number, &req)
                .await
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (tag_name, *, name = None, body = "", target_commitish = None, draft = false, prerelease = false))]
    #[allow(clippy::too_many_arguments)]
    fn create_release<'py>(
        &self,
        py: Python<'py>,
        tag_name: String,
        name: Option<String>,
        body: &str,
        target_commitish: Option<String>,
        draft: bool,
        prerelease: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let req = CreateRelease {
            tag_name,
            name,
            body: body.to_string(),
            target_commitish,
            draft,
            prerelease,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.create_release(&req)
                .await
                .map(PyRelease::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (tag_name, name, data, *, label = None, content_type = None))]
    fn upload_release_asset<'py>(
        &self,
        py: Python<'py>,
        tag_name: String,
        name: String,
        data: Vec<u8>,
        label: Option<String>,
        content_type: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let req = UploadReleaseAsset {
            tag_name,
            name,
            label,
            content_type,
            bytes: data,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.upload_release_asset(&req)
                .await
                .map(PyAsset::from)
                .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (tag_name, file_path, *, name = None, label = None, content_type = None))]
    fn upload_release_asset_file<'py>(
        &self,
        py: Python<'py>,
        tag_name: String,
        file_path: PathBuf,
        name: Option<String>,
        label: Option<String>,
        content_type: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            repo.upload_release_asset_file(
                &tag_name,
                file_path,
                name.as_deref(),
                label.as_deref(),
                content_type.as_deref(),
            )
            .await
            .map(PyAsset::from)
            .map_err(err_to_py)
        })
    }

    #[pyo3(signature = (query, *, state = None, labels = None, limit = None))]
    fn search_issues<'py>(
        &self,
        py: Python<'py>,
        query: String,
        state: Option<&str>,
        labels: Option<Vec<String>>,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let state = match state {
            Some(s) => Some(s.parse::<IssueStateFilter>().map_err(err_to_py)?),
            None => None,
        };
        let repo = self.inner.clone();
        let opts = SearchIssuesOpts {
            state,
            labels: labels.unwrap_or_default(),
            limit,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.search_issues(&query, &opts).await.map_err(err_to_py)?;
            Ok(items.into_iter().map(PyIssue::from).collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (query, *, git_ref = None, path = None, extension = None, limit = None))]
    fn search_code<'py>(
        &self,
        py: Python<'py>,
        query: String,
        git_ref: Option<String>,
        path: Option<String>,
        extension: Option<String>,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let repo = self.inner.clone();
        let opts = SearchCodeOpts {
            git_ref,
            path,
            extension,
            limit,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = repo.search_code(&query, &opts).await.map_err(err_to_py)?;
            Ok(items
                .into_iter()
                .map(PyCodeSearchResult::from)
                .collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (method, path, *, body_json = None))]
    fn request_json<'py>(
        &self,
        py: Python<'py>,
        method: String,
        path: String,
        body_json: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let parsed_body = match body_json {
            Some(s) => Some(serde_json::from_str::<serde_json::Value>(&s).map_err(|e| {
                err_to_py(githarbor::Error::Validation(format!(
                    "invalid body_json: {e}"
                )))
            })?),
            None => None,
        };
        let repo = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let val = repo
                .request_json(&method, &path, parsed_body.as_ref())
                .await
                .map_err(err_to_py)?;
            Python::attach(|py| Ok(json_to_py(py, &val)?.unbind()))
        })
    }
}

#[pyclass(name = "Owner")]
#[derive(Clone)]
pub struct PyOwner {
    inner: Owner,
}

#[pymethods]
impl PyOwner {
    #[getter]
    fn forge(&self) -> String {
        self.inner.forge().to_string()
    }

    #[getter]
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn get_user<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let owner = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            owner.get_user().await.map(PyUser::from).map_err(err_to_py)
        })
    }

    #[pyo3(signature = (*, limit = None))]
    fn list_repositories<'py>(
        &self,
        py: Python<'py>,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let owner = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let items = owner
                .list_repositories(&ListOwnerReposOpts { limit })
                .await
                .map_err(err_to_py)?;
            Ok(items.into_iter().map(PyRepoInfo::from).collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (name, *, description = "", private = false))]
    fn create_repository<'py>(
        &self,
        py: Python<'py>,
        name: String,
        description: &str,
        private: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let owner = self.inner.clone();
        let req = CreateRepoRequest {
            name,
            description: description.to_string(),
            private,
        };
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            owner
                .create_repository(&req)
                .await
                .map(PyRepoInfo::from)
                .map_err(err_to_py)
        })
    }

    fn delete_repository<'py>(&self, py: Python<'py>, name: String) -> PyResult<Bound<'py, PyAny>> {
        let owner = self.inner.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            owner.delete_repository(&name).await.map_err(err_to_py)
        })
    }
}

#[pyfunction]
#[pyo3(signature = (target, *, token = None, forge = None, base_url = None, cli_credentials = true))]
fn open(
    target: &str,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
) -> PyResult<PyRepository> {
    let opts = build_opts(token, forge, base_url, cli_credentials)?;
    let repo = githarbor::open(target, opts).map_err(err_to_py)?;
    Ok(PyRepository { inner: repo })
}

#[pyfunction]
#[pyo3(signature = (path = ".", *, remote = None, token = None, forge = None, base_url = None, cli_credentials = true))]
fn open_local(
    path: &str,
    remote: Option<&str>,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
) -> PyResult<PyRepository> {
    let opts = build_opts(token, forge, base_url, cli_credentials)?;
    let repo = githarbor::open_local(path, remote, opts).map_err(err_to_py)?;
    Ok(PyRepository { inner: repo })
}

#[pyfunction]
#[pyo3(signature = (url, *, token = None, forge = None, base_url = None, cli_credentials = true))]
fn open_owner(
    url: &str,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
) -> PyResult<PyOwner> {
    let opts = build_opts(token, forge, base_url, cli_credentials)?;
    let owner = githarbor::open_owner(url, opts).map_err(err_to_py)?;
    Ok(PyOwner { inner: owner })
}

#[pyfunction]
#[pyo3(signature = (target, *, token = None, forge = None, base_url = None, cli_credentials = true))]
fn open_auto<'py>(
    py: Python<'py>,
    target: String,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let opts = build_opts(token, forge, base_url, cli_credentials)?;
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let repo = githarbor::open_auto(&target, opts)
            .await
            .map_err(err_to_py)?;
        Ok(PyRepository { inner: repo })
    })
}

#[pyclass(name = "Workspace")]
#[derive(Clone)]
pub struct PyWorkspace {
    inner: Workspace,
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

#[pyfunction]
#[pyo3(signature = (path = ".", *, remote = None, token = None, forge = None, base_url = None, cli_credentials = true))]
fn open_workspace(
    path: &str,
    remote: Option<&str>,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
) -> PyResult<PyWorkspace> {
    let opts = build_opts(token, forge, base_url, cli_credentials)?;
    let ws = githarbor::open_workspace(path, remote, opts).map_err(err_to_py)?;
    Ok(PyWorkspace { inner: ws })
}

#[pyfunction]
#[pyo3(signature = (path = ".", *, remote = None, token = None, forge = None, base_url = None, cli_credentials = true))]
#[allow(clippy::too_many_arguments)]
fn open_workspace_auto<'py>(
    py: Python<'py>,
    path: &str,
    remote: Option<String>,
    token: Option<String>,
    forge: Option<String>,
    base_url: Option<String>,
    cli_credentials: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let opts = build_opts(token, forge, base_url, cli_credentials)?;
    let path = path.to_string();
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let ws = githarbor::open_workspace_auto(&path, remote.as_deref(), opts)
            .await
            .map_err(err_to_py)?;
        Ok(PyWorkspace { inner: ws })
    })
}

#[pyfunction]
#[pyo3(signature = (path = ".", *, remote = None))]
fn resolve_local_remote(path: &str, remote: Option<&str>) -> PyResult<String> {
    githarbor::resolve_local_remote(path, remote).map_err(err_to_py)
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
