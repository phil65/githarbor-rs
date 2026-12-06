use std::sync::Arc;

use crate::error::Result;
use crate::model::{CreateRepoRequest, ForgeKind, ListOwnerReposOpts, RepoInfo, User};
use crate::traits::ForgeOwner;

/// Unified handle to a repository owner (user, organization, or group).
#[derive(Clone)]
pub struct Owner {
    inner: Arc<dyn ForgeOwner>,
}

impl std::fmt::Debug for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Owner")
            .field("forge", &self.forge())
            .field("name", &self.name())
            .finish()
    }
}

impl Owner {
    pub fn new(inner: Arc<dyn ForgeOwner>) -> Self {
        Self { inner }
    }

    pub fn forge(&self) -> ForgeKind {
        self.inner.forge()
    }

    pub fn name(&self) -> &str {
        self.inner.name()
    }

    pub async fn get_user(&self) -> Result<User> {
        self.inner.get_user().await
    }

    pub async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        self.inner.list_repositories(opts).await
    }

    pub async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo> {
        self.inner.create_repository(req).await
    }

    pub async fn delete_repository(&self, name: &str) -> Result<()> {
        self.inner.delete_repository(name).await
    }
}
