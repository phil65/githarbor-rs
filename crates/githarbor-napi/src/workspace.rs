use githarbor::*;
use napi_derive::napi;

use crate::models::*;
use crate::repository::JsRepository;
use crate::to_napi_err;

#[napi(object)]
pub struct JsWorkspaceChange {
    pub path: String,
    pub kind: String,
    pub staged: bool,
}

impl From<WorkspaceChange> for JsWorkspaceChange {
    fn from(c: WorkspaceChange) -> Self {
        let kind = match c.kind {
            WorkspaceChangeKind::Added => "added",
            WorkspaceChangeKind::Modified => "modified",
            WorkspaceChangeKind::Deleted => "deleted",
            WorkspaceChangeKind::Renamed => "renamed",
            WorkspaceChangeKind::Untracked => "untracked",
        };
        Self {
            path: c.path,
            kind: kind.to_string(),
            staged: c.staged,
        }
    }
}

#[napi(object)]
pub struct JsWorkspaceStatus {
    pub root: String,
    pub branch: Option<String>,
    pub head_sha: Option<String>,
    pub dirty: bool,
    pub changes: Vec<JsWorkspaceChange>,
    pub remote_name: String,
    pub remote_url: String,
    pub forge: String,
    pub owner: String,
    pub name: String,
}

impl From<WorkspaceStatus> for JsWorkspaceStatus {
    fn from(s: WorkspaceStatus) -> Self {
        Self {
            root: s.root,
            branch: s.branch,
            head_sha: s.head_sha,
            dirty: s.dirty,
            changes: s.changes.into_iter().map(Into::into).collect(),
            remote_name: s.remote_name,
            remote_url: s.remote_url,
            forge: s.forge.to_string(),
            owner: s.owner,
            name: s.name,
        }
    }
}

#[napi(object)]
pub struct JsCreatePrFromCurrentBranchInput {
    pub title: String,
    pub body: Option<String>,
    pub base_branch: Option<String>,
    pub draft: Option<bool>,
}

#[napi(object)]
pub struct JsCreatePrFromLocalDiffInput {
    pub title: String,
    pub body: Option<String>,
    pub base_branch: Option<String>,
    pub head_branch: Option<String>,
    pub draft: Option<bool>,
    pub include_untracked: Option<bool>,
}

#[napi(js_name = "Workspace")]
pub struct JsWorkspace {
    inner: Workspace,
}

#[napi]
impl JsWorkspace {
    #[napi(getter)]
    pub fn root(&self) -> String {
        self.inner.root().display().to_string()
    }

    #[napi(getter)]
    pub fn remote_name(&self) -> String {
        self.inner.remote_name().to_string()
    }

    #[napi(getter)]
    pub fn remote_url(&self) -> String {
        self.inner.remote_url().to_string()
    }

    #[napi(getter)]
    pub fn remote(&self) -> JsRepository {
        JsRepository::new(self.inner.remote().clone())
    }

    #[napi]
    pub fn current_branch(&self) -> napi::Result<Option<String>> {
        self.inner.current_branch().map_err(to_napi_err)
    }

    #[napi]
    pub fn head_sha(&self) -> napi::Result<Option<String>> {
        self.inner.head_sha().map_err(to_napi_err)
    }

    #[napi]
    pub fn local_branches(&self) -> napi::Result<Vec<String>> {
        self.inner.local_branches().map_err(to_napi_err)
    }

    #[napi]
    pub fn local_tags(&self) -> napi::Result<Vec<String>> {
        self.inner.local_tags().map_err(to_napi_err)
    }

    #[napi]
    pub fn is_dirty(&self) -> napi::Result<bool> {
        self.inner.is_dirty().map_err(to_napi_err)
    }

    #[napi]
    pub fn status(&self) -> napi::Result<JsWorkspaceStatus> {
        self.inner.status().map(Into::into).map_err(to_napi_err)
    }

    #[napi]
    pub fn local_diff(
        &self,
        base_ref: Option<String>,
        include_untracked: Option<bool>,
    ) -> napi::Result<String> {
        self.inner
            .local_diff(base_ref.as_deref(), include_untracked.unwrap_or(false))
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn current_pr(&self) -> napi::Result<Option<JsPullRequest>> {
        let pr = self.inner.current_pr().await.map_err(to_napi_err)?;
        Ok(pr.map(Into::into))
    }

    #[napi]
    pub async fn current_status(&self) -> napi::Result<JsCommitStatus> {
        self.inner
            .current_status()
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn create_pr_from_current_branch(
        &self,
        input: JsCreatePrFromCurrentBranchInput,
    ) -> napi::Result<JsPullRequest> {
        self.inner
            .create_pr_from_current_branch(&CreatePrFromCurrentBranch {
                title: input.title,
                body: input.body.unwrap_or_default(),
                base_branch: input.base_branch,
                draft: input.draft.unwrap_or(false),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn create_pr_from_local_diff(
        &self,
        input: JsCreatePrFromLocalDiffInput,
    ) -> napi::Result<JsPullRequest> {
        self.inner
            .create_pr_from_local_diff(&CreatePrFromLocalDiff {
                title: input.title,
                body: input.body.unwrap_or_default(),
                base_branch: input.base_branch,
                head_branch: input.head_branch,
                draft: input.draft.unwrap_or(false),
                include_untracked: input.include_untracked.unwrap_or(false),
            })
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn current_pr_context(
        &self,
        options: Option<JsPrContextOptions>,
    ) -> napi::Result<Option<JsPrContext>> {
        let o = options.unwrap_or_default();
        let mut opts = PrContextOpts {
            include_diff: o.include_diff.unwrap_or(true),
            unresolved_threads_only: o.unresolved_threads_only.unwrap_or(true),
            ..Default::default()
        };
        if let Some(max) = o.max_diff_bytes {
            opts.max_diff_bytes = max as usize;
        }
        let ctx = self
            .inner
            .current_pr_context(&opts)
            .await
            .map_err(to_napi_err)?;
        Ok(ctx.map(Into::into))
    }

    #[napi]
    pub async fn ci_triage(&self, options: Option<JsCiTriageOptions>) -> napi::Result<JsCiTriage> {
        let o = options.unwrap_or_default();
        let mut opts = CiTriageOpts {
            run_id: o.run_id,
            branch: o.branch,
            strip_ansi: o.strip_ansi.unwrap_or(true),
            ..Default::default()
        };
        if let Some(n) = o.max_failed_jobs {
            opts.max_failed_jobs = n as usize;
        }
        if let Some(b) = o.max_log_bytes_per_job {
            opts.max_log_bytes_per_job = b as usize;
        }
        if let Some(l) = o.max_log_lines_per_job {
            opts.max_log_lines_per_job = l as usize;
        }
        self.inner
            .ci_triage(&opts)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }

    #[napi]
    pub async fn brief(
        &self,
        options: Option<JsWorkspaceBriefOptions>,
    ) -> napi::Result<JsWorkspaceBrief> {
        let o = options.unwrap_or_default();
        let mut opts = WorkspaceBriefOpts {
            include_ci_triage: o.include_ci_triage.unwrap_or(true),
            ..Default::default()
        };
        if let Some(n) = o.max_failed_jobs {
            opts.max_failed_jobs = n as usize;
        }
        if let Some(b) = o.max_log_bytes_per_job {
            opts.max_log_bytes_per_job = b as usize;
        }
        if let Some(l) = o.max_log_lines_per_job {
            opts.max_log_lines_per_job = l as usize;
        }
        self.inner
            .brief(&opts)
            .await
            .map(Into::into)
            .map_err(to_napi_err)
    }
}

impl JsWorkspace {
    pub(crate) fn new(inner: Workspace) -> Self {
        Self { inner }
    }
}
