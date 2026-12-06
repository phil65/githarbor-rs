use githarbor::{
    ClientOptions, CreateIssue, CreatePullRequest, ForgeKind, GetLatestReleaseOpts,
    IssueStateFilter, ListCommitsOpts, ListContributorsOpts, ListIssuesOpts, ListPullRequestsOpts,
    ListReleasesOpts, PullRequestStateFilter, Repository, open,
};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData as McpError, ServiceExt, tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// MCP server exposing GitHarbor repository operations over stdio.
#[derive(Clone)]
pub struct GitHarborMcp {
    default_repo: Option<String>,
    base_opts: ClientOptions,
}

impl GitHarborMcp {
    pub fn new(default_repo: Option<String>, base_opts: ClientOptions) -> Self {
        Self {
            default_repo,
            base_opts,
        }
    }

    fn resolve_repo(&self, repo_arg: Option<&str>) -> Result<Repository, McpError> {
        let target = repo_arg.or(self.default_repo.as_deref()).unwrap_or(".");
        open(target, self.base_opts.clone())
            .map_err(|e| McpError::invalid_params(e.to_string(), None))
    }
}

fn to_json_text<T: Serialize>(value: &T) -> Result<String, McpError> {
    serde_json::to_string_pretty(value)
        .map_err(|e| McpError::internal_error(format!("serialization error: {e}"), None))
}

fn map_err(e: githarbor::Error) -> McpError {
    McpError::internal_error(e.to_string(), None)
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RepoParam {
    /// Repository URL (HTTPS/SSH) or local checkout path (defaults to bound repo or ".").
    pub repo: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListCommitsParam {
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub author: Option<String>,
    pub path: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CompareParam {
    pub repo: Option<String>,
    pub base: String,
    pub head: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListIssuesParam {
    pub repo: Option<String>,
    /// Filter by state: "open", "closed", or "all".
    pub state: Option<String>,
    pub labels: Option<Vec<String>>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NumberParam {
    pub repo: Option<String>,
    pub number: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateIssueParam {
    pub repo: Option<String>,
    pub title: String,
    pub body: String,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListPrsParam {
    pub repo: Option<String>,
    /// Filter by state: "open", "closed", or "all".
    pub state: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreatePrParam {
    pub repo: Option<String>,
    pub title: String,
    pub body: String,
    pub head_branch: String,
    pub base_branch: String,
    pub draft: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CommentParam {
    pub repo: Option<String>,
    pub number: u64,
    pub body: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListReleasesParam {
    pub repo: Option<String>,
    pub include_drafts: Option<bool>,
    pub include_prereleases: Option<bool>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetFileParam {
    pub repo: Option<String>,
    pub path: String,
    pub git_ref: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListTreeParam {
    pub repo: Option<String>,
    pub path: Option<String>,
    pub git_ref: Option<String>,
    pub recursive: Option<bool>,
}

#[tool_router(server_handler)]
impl GitHarborMcp {
    /// Get repository metadata (stars, default branch, description, topics, license, etc.).
    #[tool]
    pub async fn get_repo_info(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let info = repo.get_info().await.map_err(map_err)?;
        to_json_text(&info)
    }

    /// List all branches in a repository.
    #[tool]
    pub async fn list_branches(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let branches = repo.list_branches().await.map_err(map_err)?;
        to_json_text(&branches)
    }

    /// List all tags in a repository.
    #[tool]
    pub async fn list_tags(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let tags = repo.list_tags().await.map_err(map_err)?;
        to_json_text(&tags)
    }

    /// List commits in a repository with optional branch, author, path, and limit filters.
    #[tool]
    pub async fn list_commits(
        &self,
        Parameters(p): Parameters<ListCommitsParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let commits = repo
            .list_commits(&ListCommitsOpts {
                branch: p.branch,
                author: p.author,
                path: p.path,
                limit: p.limit.or(Some(30)),
                ..Default::default()
            })
            .await
            .map_err(map_err)?;
        to_json_text(&commits)
    }

    /// Compare two branches or commits and return commits + changed files.
    #[tool]
    pub async fn compare_branches(
        &self,
        Parameters(p): Parameters<CompareParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let cmp = repo
            .compare_branches(&p.base, &p.head)
            .await
            .map_err(map_err)?;
        to_json_text(&cmp)
    }

    /// List repository issues.
    #[tool]
    pub async fn list_issues(
        &self,
        Parameters(p): Parameters<ListIssuesParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let state = match p.state.as_deref() {
            Some(s) => s
                .parse::<IssueStateFilter>()
                .map_err(|e| McpError::invalid_params(e.to_string(), None))?,
            None => IssueStateFilter::Open,
        };
        let issues = repo
            .list_issues(&ListIssuesOpts {
                state,
                labels: p.labels.unwrap_or_default(),
                limit: p.limit.or(Some(50)),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&issues)
    }

    /// Get a single issue by number.
    #[tool]
    pub async fn get_issue(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let issue = repo.get_issue(p.number).await.map_err(map_err)?;
        to_json_text(&issue)
    }

    /// Create a new issue.
    #[tool]
    pub async fn create_issue(
        &self,
        Parameters(p): Parameters<CreateIssueParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let issue = repo
            .create_issue(&CreateIssue {
                title: p.title,
                body: p.body,
                labels: p.labels.unwrap_or_default(),
                assignees: p.assignees.unwrap_or_default(),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&issue)
    }

    /// List pull / merge requests.
    #[tool]
    pub async fn list_pull_requests(
        &self,
        Parameters(p): Parameters<ListPrsParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let state = match p.state.as_deref() {
            Some(s) => s
                .parse::<PullRequestStateFilter>()
                .map_err(|e| McpError::invalid_params(e.to_string(), None))?,
            None => PullRequestStateFilter::Open,
        };
        let prs = repo
            .list_pull_requests(&ListPullRequestsOpts {
                state,
                limit: p.limit.or(Some(50)),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&prs)
    }

    /// Get a single pull / merge request by number.
    #[tool]
    pub async fn get_pull_request(
        &self,
        Parameters(p): Parameters<NumberParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let pr = repo.get_pull_request(p.number).await.map_err(map_err)?;
        to_json_text(&pr)
    }

    /// Create a new pull / merge request.
    #[tool]
    pub async fn create_pull_request(
        &self,
        Parameters(p): Parameters<CreatePrParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let pr = repo
            .create_pull_request(&CreatePullRequest {
                title: p.title,
                body: p.body,
                head_branch: p.head_branch,
                base_branch: p.base_branch,
                draft: p.draft.unwrap_or(false),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&pr)
    }

    /// Add a comment to a pull / merge request.
    #[tool]
    pub async fn add_pr_comment(
        &self,
        Parameters(p): Parameters<CommentParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let comment = repo
            .add_pr_comment(p.number, &p.body)
            .await
            .map_err(map_err)?;
        to_json_text(&comment)
    }

    /// List repository releases.
    #[tool]
    pub async fn list_releases(
        &self,
        Parameters(p): Parameters<ListReleasesParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let releases = repo
            .list_releases(&ListReleasesOpts {
                include_drafts: p.include_drafts.unwrap_or(false),
                include_prereleases: p.include_prereleases.unwrap_or(false),
                limit: p.limit.or(Some(20)),
            })
            .await
            .map_err(map_err)?;
        to_json_text(&releases)
    }

    /// Get the latest release of a repository.
    #[tool]
    pub async fn get_latest_release(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let release = repo
            .get_latest_release(&GetLatestReleaseOpts::default())
            .await
            .map_err(map_err)?;
        to_json_text(&release)
    }

    /// Fetch the UTF-8 contents of a file from a repository.
    #[tool]
    pub async fn get_file(
        &self,
        Parameters(p): Parameters<GetFileParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let file = repo
            .get_file(&p.path, p.git_ref.as_deref())
            .await
            .map_err(map_err)?;
        let text = file
            .text()
            .map_err(|e| McpError::internal_error(format!("binary / non-UTF-8 file: {e}"), None))?;
        Ok(text.to_string())
    }

    /// List files and directories in a repository tree.
    #[tool]
    pub async fn list_tree(
        &self,
        Parameters(p): Parameters<ListTreeParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let entries = repo
            .list_tree(
                p.path.as_deref().unwrap_or(""),
                p.git_ref.as_deref(),
                p.recursive.unwrap_or(false),
            )
            .await
            .map_err(map_err)?;
        to_json_text(&entries)
    }

    /// Get repository language statistics.
    #[tool]
    pub async fn get_languages(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let langs = repo.get_languages().await.map_err(map_err)?;
        to_json_text(&langs)
    }

    /// Get repository contributors sorted by commit count.
    #[tool]
    pub async fn get_contributors(
        &self,
        Parameters(p): Parameters<RepoParam>,
    ) -> Result<String, McpError> {
        let repo = self.resolve_repo(p.repo.as_deref())?;
        let users = repo
            .get_contributors(&ListContributorsOpts {
                limit: Some(30),
                ..Default::default()
            })
            .await
            .map_err(map_err)?;
        to_json_text(&users)
    }
}

/// Start the stdio MCP server and run until EOF.
pub async fn serve_stdio(
    default_repo: Option<String>,
    token: Option<String>,
    forge: Option<ForgeKind>,
    base_url: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut opts = ClientOptions::default();
    if let Some(t) = token {
        opts = opts.with_token(t);
    }
    if let Some(f) = forge {
        opts = opts.with_forge(f);
    }
    if let Some(b) = base_url {
        opts = opts.with_base_url(b);
    }

    let handler = GitHarborMcp::new(default_repo, opts);
    let service = handler.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}
