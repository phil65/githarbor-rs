mod client;
mod issues;
mod patch;
mod pipelines;
mod pulls;
#[cfg(test)]
mod tests;
mod types;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};
use tokio::sync::{Mutex, OnceCell};

use crate::concurrent::map_concurrent;
use crate::error::{Error, Result};
use crate::head::confirm_if_expected;
use crate::http::{HttpClient, encode_segment};
use crate::model::{
    Asset, Branch, Capabilities, ClientOptions, CodeSearchResult, Comment, Commit, CommitStatus,
    CompareResult, CreateIssue, CreateLabel, CreateMilestone, CreatePullRequest,
    CreatePullRequestReviewComment, CreateRelease, CreateRepoRequest, DiffFile, DispatchWorkflow,
    DispatchedRun, FileContent, FileEntry, FileKind, ForgeKind, GetLatestReleaseOpts, Issue,
    IssueState, IssueStateFilter, Label, LanguageStats, LanguageUnit, ListCommitsOpts,
    ListContributorsOpts, ListIssuesOpts, ListOwnerReposOpts, ListPullRequestsOpts,
    ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod, MergePullRequest, Milestone, PullRequest,
    PullRequestState, PullRequestStateFilter, RateLimit, Reaction, Release, RepoInfo, ReviewEvent,
    ReviewThread, SearchCodeOpts, SearchCommitsOpts, SearchIssuesOpts, StatusCheck, SubmitReview,
    Tag, UpdateIssue, UpdatePullRequest, UploadReleaseAsset, User, Workflow, WorkflowArtifact,
    WorkflowJob, WorkflowRun, normalize_reaction_content,
};
use crate::repository::Repository;
use crate::traits::{ForgeOwner, ForgeRepository};
use crate::url::{OwnerRef, RepoRef};
use client::{
    API_VERSION, PAGE, api_path, encode_path, make_http, not_supported, paginate_skip,
    paginate_token, split_owner,
};
use patch::FileDiff;
use pulls::parse_comment_key;
use types::*;

const CLOUD: &str = "https://dev.azure.com";

/// Azure DevOps Services runs the search service on its own origin.
const CLOUD_SEARCH: &str = "https://almsearch.dev.azure.com";

const ZERO_OID: &str = "0000000000000000000000000000000000000000";

/// Bounded backoff while a pull request is being completed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PollConfig {
    pub(crate) initial: Duration,
    pub(crate) max: Duration,
    pub(crate) timeout: Duration,
}

impl Default for PollConfig {
    fn default() -> Self {
        Self {
            initial: Duration::from_millis(250),
            max: Duration::from_secs(2),
            timeout: Duration::from_secs(60),
        }
    }
}

struct RepoIds {
    repository: String,
    project: String,
}

/// A git ref resolved to something the API accepts as a version descriptor.
struct Revision {
    /// `branch`, `tag` or `commit`.
    kind: &'static str,
    /// Short branch / tag name or commit id.
    name: String,
    commit: String,
}

type DiffCache = Mutex<Option<((String, String), Arc<Vec<FileDiff>>)>>;

/// Azure DevOps (`https://dev.azure.com`) repository provider.
///
/// Targets REST API 7.1 with a personal access token (Basic auth) or a Microsoft Entra access
/// token (Bearer). The owner is `{organization}/{project}`. Work items, tags, iterations and
/// pipelines belong to the project, so issues, labels and milestones are shared by all its
/// repositories; pipeline runs are filtered by repository.
pub struct AzureDevOpsRepository {
    http: HttpClient,
    repo_ref: RepoRef,
    /// Path in front of the project: the organization, or `[{virtual directory}/]{collection}`.
    org: String,
    project: String,
    poll: PollConfig,
    ids: OnceCell<RepoIds>,
    last_diff: DiffCache,
}

impl AzureDevOpsRepository {
    pub fn new(repo_ref: RepoRef, opts: &ClientOptions) -> Result<Self> {
        let http = make_http(
            &repo_ref.api_base_url,
            &repo_ref.host,
            repo_ref.is_default_host,
            opts,
        )?;
        Self::from_http(http, repo_ref)
    }

    /// Build the provider on an existing client (e.g. the one of its [`AzureDevOpsOwner`]).
    pub(crate) fn from_http(http: HttpClient, repo_ref: RepoRef) -> Result<Self> {
        let (org, Some(project)) = split_owner(&repo_ref.owner) else {
            return Err(Error::InvalidUrl(format!(
                "an Azure DevOps repository owner is 'organization/project', got '{}'",
                repo_ref.owner
            )));
        };
        Ok(Self {
            http,
            repo_ref,
            org,
            project,
            poll: PollConfig::default(),
            ids: OnceCell::new(),
            last_diff: Mutex::new(None),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_poll_config(mut self, poll: PollConfig) -> Self {
        self.poll = poll;
        self
    }

    /// Path of a project-level resource; `suffix` follows `_apis/`.
    fn api(&self, suffix: &str) -> String {
        self.api_version(suffix, API_VERSION)
    }

    fn api_version(&self, suffix: &str, version: &str) -> String {
        let scope = format!(
            "/{}/{}",
            encode_path(&self.org),
            encode_segment(&self.project)
        );
        api_path(&scope, suffix, version)
    }

    fn org_api(&self, suffix: &str, version: &str) -> String {
        api_path(&format!("/{}", encode_path(&self.org)), suffix, version)
    }

    /// Path below this Git repository; `suffix` starts with a slash or is empty.
    fn git(&self, suffix: &str) -> String {
        let name = encode_segment(&self.repo_ref.name);
        self.api(&format!("git/repositories/{name}{suffix}"))
    }

    fn project_url(&self) -> String {
        format!(
            "{}/{}/{}",
            self.repo_ref.web_base_url,
            encode_path(&self.org),
            encode_segment(&self.project)
        )
    }

    fn repo_url(&self) -> String {
        format!(
            "{}/_git/{}",
            self.project_url(),
            encode_segment(&self.repo_ref.name)
        )
    }

    fn full_name(&self) -> String {
        format!("{}/{}", self.repo_ref.owner, self.repo_ref.name)
    }

    async fn raw_repo(&self) -> Result<AzRepo> {
        self.http.get_json(&self.git(""), &[]).await
    }

    /// Ids of the repository and its project, which some filters need instead of the names.
    async fn ids(&self) -> Result<&RepoIds> {
        self.ids
            .get_or_try_init(|| async {
                let raw = self.raw_repo().await?;
                Ok(RepoIds {
                    repository: raw.id,
                    project: raw.project.unwrap_or_default().id,
                })
            })
            .await
    }

    /// Look up one ref by its full name without `refs/` (the API filters by prefix).
    async fn find_ref(&self, name: &str) -> Result<Option<AzRef>> {
        let query = [
            ("filter", name.to_string()),
            ("peelTags", "true".to_string()),
        ];
        let full = format!("refs/{name}");
        let found = paginate_token(
            &self.http,
            &self.git("/refs"),
            &query,
            Some(1),
            |r: &AzRef| r.name == full,
        )
        .await?;
        Ok(found.into_iter().next())
    }

    async fn branch_tip(&self, branch: &str) -> Result<AzRef> {
        let name = short_ref(branch);
        self.find_ref(&format!("heads/{name}"))
            .await?
            .ok_or_else(|| Error::NotFound(format!("branch '{name}' not found")))
    }

    /// Resolve a commit id, a `refs/...` name, or a short name (branch first, then tag).
    async fn resolve(&self, git_ref: &str) -> Result<Revision> {
        if git_ref.len() == 40 && git_ref.bytes().all(|b| b.is_ascii_hexdigit()) {
            let sha = git_ref.to_ascii_lowercase();
            return Ok(Revision {
                kind: "commit",
                name: sha.clone(),
                commit: sha,
            });
        }
        let candidates = if git_ref == "HEAD" {
            let default = self.raw_repo().await?.default_branch.unwrap_or_default();
            vec![default.trim_start_matches("refs/").to_string()]
        } else if let Some(full) = git_ref.strip_prefix("refs/") {
            vec![full.to_string()]
        } else {
            vec![format!("heads/{git_ref}"), format!("tags/{git_ref}")]
        };
        for candidate in candidates.iter().filter(|c| !c.is_empty()) {
            if let Some(found) = self.find_ref(candidate).await? {
                let commit = found.commit().to_string();
                let (kind, name) = if let Some(name) = candidate.strip_prefix("heads/") {
                    ("branch", name.to_string())
                } else if let Some(name) = candidate.strip_prefix("tags/") {
                    ("tag", name.to_string())
                } else {
                    ("commit", commit.clone())
                };
                return Ok(Revision { kind, name, commit });
            }
        }
        Err(Error::NotFound(format!(
            "'{git_ref}' is not a branch, tag or full commit id"
        )))
    }

    /// `versionDescriptor` parameters; none address the default branch.
    async fn version_query(&self, git_ref: Option<&str>) -> Result<Vec<(&'static str, String)>> {
        let Some(git_ref) = git_ref else {
            return Ok(Vec::new());
        };
        let revision = self.resolve(git_ref).await?;
        Ok(vec![
            ("versionDescriptor.versionType", revision.kind.to_string()),
            ("versionDescriptor.version", revision.name),
        ])
    }

    /// Metadata of one path, `None` if it does not exist.
    async fn item(&self, path: &str, version: &[(&'static str, String)]) -> Result<Option<AzItem>> {
        let mut query = vec![
            ("path", format!("/{}", trim_slash(path))),
            ("$format", "json".to_string()),
        ];
        query.extend_from_slice(version);
        match self.http.get_json(&self.git("/items"), &query).await {
            Ok(item) => Ok(Some(item)),
            Err(Error::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn commit_model(&self, raw: AzCommit) -> Commit {
        let created_at = raw
            .committer
            .as_ref()
            .and_then(|c| c.date)
            .or_else(|| raw.author.as_ref().and_then(|a| a.date));
        Commit {
            url: Some(format!("{}/commit/{}", self.repo_url(), raw.commit_id)),
            sha: raw.commit_id,
            message: raw.comment.unwrap_or_default(),
            author: raw.author.and_then(AzGitUser::into_user),
            committer: raw.committer.and_then(AzGitUser::into_user),
            created_at,
            parents: raw.parents,
            verified: false,
            stats: None,
            files_changed: raw
                .changes
                .iter()
                .filter_map(AzChange::file)
                .map(|f| f.path)
                .collect(),
        }
    }

    /// Commits matching `query`. Lists cut long messages (and leave the parents out), so the
    /// commits concerned are read one by one.
    async fn commits(&self, query: &[(&str, String)], limit: Option<usize>) -> Result<Vec<Commit>> {
        let raw: Vec<AzCommit> = paginate_skip(
            &self.http,
            &self.git("/commits"),
            query,
            ("searchCriteria.$skip", "searchCriteria.$top"),
            limit,
            |_| true,
        )
        .await?;
        let full = map_concurrent(raw, |commit| {
            let http = self.http.clone();
            let path = self.git(&format!("/commits/{}", commit.commit_id));
            async move {
                if commit.comment_truncated {
                    http.get_json::<AzCommit>(&path, &[]).await
                } else {
                    Ok(commit)
                }
            }
        })
        .await?;
        Ok(full.into_iter().map(|c| self.commit_model(c)).collect())
    }

    /// Push one commit with one file change on top of the current branch tip.
    async fn push_change(&self, branch: &str, message: &str, change: Value) -> Result<()> {
        let tip = self.branch_tip(branch).await?;
        let body = json!({
            "refUpdates": [{ "name": tip.name, "oldObjectId": tip.object_id }],
            "commits": [{ "comment": message, "changes": [change] }],
        });
        let _: Value = self.http.post_json(&self.git("/pushes"), &body).await?;
        Ok(())
    }

    /// Blob id of `path` on `branch`, checked against the version the caller edited.
    async fn current_blob(
        &self,
        path: &str,
        branch: &str,
        expected: Option<&str>,
    ) -> Result<Option<String>> {
        let version = [
            ("versionDescriptor.versionType", "branch".to_string()),
            ("versionDescriptor.version", short_ref(branch).to_string()),
        ];
        let current = self
            .item(path, &version)
            .await?
            .map(|i| i.object_id.unwrap_or_default());
        if let Some(expected) = expected
            && current
                .as_deref()
                .is_none_or(|c| !c.eq_ignore_ascii_case(expected))
        {
            return Err(Error::Validation(format!(
                "'{path}' changed on '{branch}': expected blob {expected}, found {}",
                current.as_deref().unwrap_or("none")
            )));
        }
        Ok(current)
    }

    /// Client for the search service: another origin on Azure DevOps Services, the same one on an
    /// Azure DevOps Server. The token is only sent to that one fixed host.
    fn search_http(&self) -> HttpClient {
        if self.http.base_url() == CLOUD {
            self.http.for_base_url(CLOUD_SEARCH)
        } else {
            self.http.clone()
        }
    }

    fn reaction_like(content: &str) -> Result<()> {
        if normalize_reaction_content(content) == "+1" {
            Ok(())
        } else {
            Err(not_supported(
                "pull request comment reactions other than a like ('+1')",
            ))
        }
    }

    fn likes_path(&self, number: u64, comment_id: &str) -> Result<String> {
        let (thread, comment) = parse_comment_key(comment_id)?;
        Ok(self.pull_path(
            number,
            &format!("/threads/{thread}/comments/{comment}/likes"),
        ))
    }

    /// Policies of the repository, or none if they are not readable (anonymous callers).
    async fn branch_policies(&self) -> Result<Vec<AzPolicyConfiguration>> {
        let id = self.ids().await?.repository.clone();
        match paginate_token(
            &self.http,
            &self.api("git/policy/configurations"),
            &[("repositoryId", id)],
            None,
            |_| true,
        )
        .await
        {
            Err(Error::Auth(_)) => Ok(Vec::new()),
            other => other,
        }
    }
}

fn repo_info(raw: AzRepo, org: &str, web_base_url: &str) -> RepoInfo {
    let project = raw.project.unwrap_or_default();
    let default_branch = raw
        .default_branch
        .as_deref()
        .map(|b| short_ref(b).to_string())
        .unwrap_or_default();
    RepoInfo {
        owner: format!("{org}/{}", project.name),
        full_name: format!("{org}/{}/{}", project.name, raw.name),
        // A repository has no description of its own, only its project has one.
        description: None,
        edit_base_uri: format!("?version=GB{default_branch}&_a=edit&path=/"),
        default_branch,
        private: project.visibility.as_deref() != Some("public"),
        archived: raw.is_disabled,
        fork: raw.is_fork,
        stars: 0,
        forks: 0,
        open_issues_count: 0,
        language: None,
        topics: Vec::new(),
        license: None,
        html_url: format!(
            "{web_base_url}/{}/{}/_git/{}",
            encode_path(org),
            encode_segment(&project.name),
            encode_segment(&raw.name)
        ),
        clone_url: raw.remote_url,
        created_at: None,
        updated_at: None,
        pushed_at: None,
        name: raw.name,
    }
}

fn project_user(org: &str, web_base_url: &str, project: &AzProject) -> User {
    User {
        name: Some(project.name.clone()),
        bio: project.description.clone().filter(|d| !d.is_empty()),
        url: Some(format!(
            "{web_base_url}/{}/{}",
            encode_path(org),
            encode_segment(&project.name)
        )),
        ..plain_user(format!("{org}/{}", project.name))
    }
}

#[async_trait]
impl ForgeRepository for AzureDevOpsRepository {
    fn forge(&self) -> ForgeKind {
        ForgeKind::AzureDevOps
    }

    fn owner(&self) -> &str {
        &self.repo_ref.owner
    }

    fn name(&self) -> &str {
        &self.repo_ref.name
    }

    fn web_base_url(&self) -> &str {
        &self.repo_ref.web_base_url
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            workflows: true,
            commit_search: false,
            code_search: true,
            review_comments: true,
            releases: false,
            languages: true,
            diff_to_pr: cfg!(feature = "diff"),
        }
    }

    async fn get_info(&self) -> Result<RepoInfo> {
        let raw = self.raw_repo().await?;
        Ok(repo_info(raw, &self.org, &self.repo_ref.web_base_url))
    }

    async fn get_owner_user(&self) -> Result<User> {
        let project = self.raw_repo().await?.project.unwrap_or_default();
        Ok(project_user(
            &self.org,
            &self.repo_ref.web_base_url,
            &project,
        ))
    }

    async fn get_languages(&self) -> Result<LanguageStats> {
        let path = self.api_version("projectanalysis/languagemetrics", "7.1-preview.1");
        let (metrics, ids): (AzLanguageMetrics, _) =
            tokio::try_join!(self.http.get_json(&path, &[]), self.ids())?;
        let languages = metrics
            .repository_language_analytics
            .into_iter()
            .find(|r| r.id.eq_ignore_ascii_case(&ids.repository))
            .map(|r| r.language_breakdown)
            .unwrap_or_default();
        Ok(LanguageStats {
            unit: LanguageUnit::Bytes,
            languages: languages
                .into_iter()
                .filter(|l| l.language_percentage.is_some())
                .map(|l| (l.name, l.bytes))
                .collect(),
        })
    }

    async fn get_contributors(&self, _opts: &ListContributorsOpts) -> Result<Vec<User>> {
        Err(not_supported("contributors"))
    }

    async fn get_rate_limit(&self) -> Result<Option<RateLimit>> {
        // Only sent once a caller is being throttled; there is no endpoint for it.
        Ok(self.http.last_rate_limit())
    }

    async fn get_commit_status(&self, git_ref: &str) -> Result<CommitStatus> {
        let revision = self.resolve(git_ref).await?;
        let sha = revision.commit;
        let statuses: Vec<AzStatus> = paginate_skip(
            &self.http,
            &self.git(&format!("/commits/{sha}/statuses")),
            &[("latestOnly", "true".to_string())],
            ("skip", "top"),
            None,
            |_| true,
        )
        .await?;
        let project_url = self.project_url();
        let mut checks: Vec<StatusCheck> = statuses
            .into_iter()
            .filter_map(|s| s.into_check(&project_url))
            .collect();

        // The validation builds of an open pull request are reported on the pull request only.
        let branch = (revision.kind == "branch").then_some(revision.name.as_str());
        let (pulls, unclear) = self.open_pulls_at(&sha, branch).await?;
        checks.extend(unclear);
        for pull in &pulls {
            checks.extend(self.pull_checks(pull, &sha).await?);
        }
        Ok(CommitStatus {
            state: aggregate_status(&checks),
            sha,
            checks,
        })
    }

    async fn get_branch(&self, name: &str) -> Result<Branch> {
        let name = short_ref(name);
        let query = [("name", name.to_string())];
        let stats_path = self.git("/stats/branches");
        let (tip, repo, policies, stats) = tokio::try_join!(
            self.branch_tip(name),
            self.raw_repo(),
            self.branch_policies(),
            self.http.get_json::<AzBranchStats>(&stats_path, &query),
        )?;
        let default = repo.default_branch.as_deref() == Some(tip.name.as_str());
        let commit = stats.commit;
        Ok(Branch {
            name: name.to_string(),
            protected: tip.is_locked
                || policies
                    .iter()
                    .any(|p| p.protects(&repo.id, &tip.name, default)),
            default,
            last_commit_date: commit.committer.as_ref().and_then(|c| c.date),
            last_commit_message: commit.comment,
            last_commit_author: commit.author.and_then(AzGitUser::into_user),
            sha: tip.object_id,
        })
    }

    async fn list_branches(&self) -> Result<Vec<Branch>> {
        let refs_path = self.git("/refs");
        let query = [("filter", "heads/".to_string())];
        let (refs, repo, policies): (Vec<AzRef>, _, _) = tokio::try_join!(
            paginate_token(&self.http, &refs_path, &query, None, |_| true),
            self.raw_repo(),
            self.branch_policies(),
        )?;
        Ok(refs
            .into_iter()
            .map(|r| {
                let default = repo.default_branch.as_deref() == Some(r.name.as_str());
                Branch {
                    name: short_ref(&r.name).to_string(),
                    protected: r.is_locked
                        || policies
                            .iter()
                            .any(|p| p.protects(&repo.id, &r.name, default)),
                    default,
                    sha: r.object_id,
                    last_commit_date: None,
                    last_commit_message: None,
                    last_commit_author: None,
                }
            })
            .collect())
    }

    async fn create_branch(&self, name: &str, base_commit: &str) -> Result<Branch> {
        let name = short_ref(name);
        let sha = self.resolve(base_commit).await?.commit;
        let body = json!([{
            "name": format!("refs/heads/{name}"),
            "oldObjectId": ZERO_OID,
            "newObjectId": sha,
        }]);
        let result: AzList<AzRefUpdate> = self.http.post_json(&self.git("/refs"), &body).await?;
        // A rejected update is still an HTTP 200.
        match result.value.into_iter().next() {
            Some(update) if update.success => self.get_branch(name).await,
            update => {
                let reason = update
                    .and_then(|u| u.custom_message.or(u.update_status))
                    .unwrap_or_else(|| "no result".into());
                Err(Error::Validation(format!(
                    "creating branch '{name}' failed: {reason}"
                )))
            }
        }
    }

    async fn compare_branches(&self, base: &str, head: &str) -> Result<CompareResult> {
        let (from, to) = tokio::try_join!(self.resolve(base), self.resolve(head))?;
        // Commits reachable from the compare version, but not from the item version.
        let query = [
            (
                "searchCriteria.itemVersion.versionType",
                "commit".to_string(),
            ),
            ("searchCriteria.itemVersion.version", from.commit.clone()),
            (
                "searchCriteria.compareVersion.versionType",
                "commit".to_string(),
            ),
            ("searchCriteria.compareVersion.version", to.commit.clone()),
        ];
        let ((changed, ahead_by, behind_by), commits) = tokio::try_join!(
            self.changed_files(&from.commit, &to.commit),
            self.commits(&query, None),
        )?;
        let diffs = self.diff_files(&from.commit, &to.commit, changed).await?;
        let files: Vec<DiffFile> = diffs.iter().map(FileDiff::to_model).collect();
        Ok(CompareResult {
            base: base.to_string(),
            head: head.to_string(),
            ahead_by,
            behind_by,
            commits,
            total_additions: files.iter().map(|f| f.additions).sum(),
            total_deletions: files.iter().map(|f| f.deletions).sum(),
            files,
        })
    }

    async fn get_tag(&self, name: &str) -> Result<Tag> {
        let name = short_ref(name);
        let raw = self
            .find_ref(&format!("tags/{name}"))
            .await?
            .ok_or_else(|| Error::NotFound(format!("tag '{name}' not found")))?;
        let annotated = raw.peeled_object_id.is_some();
        let object_id = raw.object_id.clone();
        let mut tag = self.tag_model(raw);
        if annotated {
            let path = self.git(&format!("/annotatedtags/{object_id}"));
            let details: AzAnnotatedTag = self.http.get_json(&path, &[]).await?;
            tag.message = details.message.map(|m| m.trim_end().to_string());
            tag.created_at = details.tagged_by.as_ref().and_then(|t| t.date);
            tag.author = details.tagged_by.and_then(AzGitUser::into_user);
        }
        Ok(tag)
    }

    async fn list_tags(&self) -> Result<Vec<Tag>> {
        let query = [
            ("filter", "tags/".to_string()),
            ("peelTags", "true".to_string()),
        ];
        let refs: Vec<AzRef> =
            paginate_token(&self.http, &self.git("/refs"), &query, None, |_| true).await?;
        Ok(refs.into_iter().map(|r| self.tag_model(r)).collect())
    }

    async fn get_commit(&self, sha: &str) -> Result<Commit> {
        let sha = self.resolve(sha).await?.commit;
        // Without `changeCount` no changes are returned at all.
        let query = [("changeCount", "1000000".to_string())];
        let raw: AzCommit = self
            .http
            .get_json(&self.git(&format!("/commits/{sha}")), &query)
            .await?;
        Ok(self.commit_model(raw))
    }

    async fn list_commits(&self, opts: &ListCommitsOpts) -> Result<Vec<Commit>> {
        let mut query = Vec::new();
        if let Some(ref git_ref) = opts.branch {
            let revision = self.resolve(git_ref).await?;
            query.push((
                "searchCriteria.itemVersion.versionType",
                revision.kind.to_string(),
            ));
            query.push(("searchCriteria.itemVersion.version", revision.name));
        }
        if let Some(since) = opts.since {
            query.push(("searchCriteria.fromDate", since.to_rfc3339()));
        }
        if let Some(until) = opts.until {
            query.push(("searchCriteria.toDate", until.to_rfc3339()));
        }
        if let Some(ref author) = opts.author {
            query.push(("searchCriteria.author", author.clone()));
        }
        if let Some(ref path) = opts.path {
            query.push(("searchCriteria.itemPath", format!("/{}", trim_slash(path))));
        }
        self.commits(&query, opts.limit).await
    }

    async fn search_commits(&self, _query: &str, _opts: &SearchCommitsOpts) -> Result<Vec<Commit>> {
        Err(not_supported("commit search"))
    }

    async fn get_file(&self, path: &str, git_ref: Option<&str>) -> Result<FileContent> {
        let version = self.version_query(git_ref).await?;
        let path = trim_slash(path);
        let item = self
            .item(path, &version)
            .await?
            .ok_or_else(|| Error::NotFound(format!("file '{path}' not found")))?;
        let sha = match item.object_id {
            Some(sha) if item.git_object_type.as_deref() == Some("blob") => sha,
            _ => return Err(Error::Validation(format!("'{path}' is not a file"))),
        };
        let bytes = self
            .http
            .get_bytes(
                &self.git(&format!("/blobs/{sha}")),
                &[("$format", "octetStream".to_string())],
            )
            .await?;
        Ok(FileContent {
            path: path.to_string(),
            sha: Some(sha),
            size: bytes.len() as u64,
            bytes,
        })
    }

    async fn list_tree(
        &self,
        path: &str,
        git_ref: Option<&str>,
        recursive: bool,
    ) -> Result<Vec<FileEntry>> {
        let folder = path.trim_matches('/');
        let mut query = vec![
            ("scopePath", format!("/{folder}")),
            (
                "recursionLevel",
                if recursive { "full" } else { "oneLevel" }.to_string(),
            ),
        ];
        query.extend(self.version_query(git_ref).await?);
        let items: AzList<AzItem> = self.http.get_json(&self.git("/items"), &query).await?;
        Ok(items
            .value
            .into_iter()
            .filter_map(|item| {
                let path = trim_slash(item.path.as_deref()?).to_string();
                // The folder itself is the first entry.
                if path.is_empty() || (path == folder && item.is_folder) {
                    return None;
                }
                let kind = match item.git_object_type.as_deref() {
                    Some("commit") => FileKind::Submodule,
                    Some("tree") => FileKind::Dir,
                    _ if item.is_folder => FileKind::Dir,
                    _ if item.is_sym_link => FileKind::Symlink,
                    _ => FileKind::File,
                };
                Some(FileEntry {
                    name: path.rsplit('/').next().unwrap_or(&path).to_string(),
                    path,
                    kind,
                    sha: item.object_id,
                    size: None,
                    download_url: None,
                })
            })
            .collect())
    }

    /// The service may refuse to page further through a very large result; what was read until then
    /// (the most relevant hits) is returned.
    async fn search_code(
        &self,
        query: &str,
        opts: &SearchCodeOpts,
    ) -> Result<Vec<CodeSearchResult>> {
        if opts.limit == Some(0) {
            return Ok(Vec::new());
        }
        let mut filters = json!({
            "Project": [self.project],
            "Repository": [self.repo_ref.name],
        });
        if let Some(ref path) = opts.path {
            filters["Path"] = json!([format!("/{}", path.trim_matches('/'))]);
        }
        if let Some(ref git_ref) = opts.git_ref {
            filters["Branch"] = json!([short_ref(git_ref)]);
        }
        let text = match opts.extension.as_deref().map(|e| e.trim_start_matches('.')) {
            Some(ext) if !ext.is_empty() => format!("{query} ext:{ext}"),
            _ => query.to_string(),
        };
        let http = self.search_http();
        let path = self.api("search/codesearchresults");
        let mut results = Vec::new();
        let mut skip = 0;
        loop {
            let body = json!({
                "searchText": text,
                "$skip": skip,
                "$top": PAGE,
                "filters": filters,
                "includeFacets": false,
                "includeSnippet": true,
            });
            let page: AzCodeSearch = match http.post_json(&path, &body).await {
                Err(Error::Validation(message)) if skip > 0 => {
                    tracing::warn!(skip, %message, "code search stopped before the last page");
                    return Ok(results);
                }
                other => other?,
            };
            let count = page.results.len();
            if count == 0 && skip == 0 && !matches!(page.info_code, None | Some(0)) {
                return Err(Error::Validation(format!(
                    "Azure DevOps could not run the code search (info code {}: the repository is \
                     not indexed yet, or the query is not supported)",
                    page.info_code.unwrap_or_default()
                )));
            }
            for raw in page.results {
                results.push(self.code_result(raw));
                if opts.limit.is_some_and(|max| results.len() >= max) {
                    return Ok(results);
                }
            }
            skip += count;
            if count < PAGE || page.count.is_some_and(|total| skip >= total) {
                return Ok(results);
            }
        }
    }

    async fn get_issue(&self, number: u64) -> Result<Issue> {
        self.issue(number).await
    }

    async fn list_issues(&self, opts: &ListIssuesOpts) -> Result<Vec<Issue>> {
        self.query_issues(opts.state, &opts.labels, None, opts.limit)
            .await
    }

    async fn search_issues(&self, query: &str, opts: &SearchIssuesOpts) -> Result<Vec<Issue>> {
        let state = opts.state.unwrap_or(IssueStateFilter::All);
        self.query_issues(state, &opts.labels, Some(query), opts.limit)
            .await
    }

    async fn create_issue(&self, req: &CreateIssue) -> Result<Issue> {
        self.create_work_item(req).await
    }

    async fn update_issue(&self, number: u64, req: &UpdateIssue) -> Result<Issue> {
        self.update_work_item(number, req).await
    }

    async fn list_issue_comments(&self, number: u64) -> Result<Vec<Comment>> {
        self.work_item_comments(number).await
    }

    async fn add_issue_comment(&self, number: u64, body: &str) -> Result<Comment> {
        self.add_work_item_comment(number, body).await
    }

    async fn update_issue_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        self.edit_work_item_comment(number, comment_id, body).await
    }

    async fn delete_issue_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        self.remove_work_item_comment(number, comment_id).await
    }

    async fn list_issue_reactions(&self, _number: u64) -> Result<Vec<Reaction>> {
        Err(not_supported("issue reactions (only comments have them)"))
    }

    async fn add_issue_reaction(&self, _number: u64, _content: &str) -> Result<Reaction> {
        Err(not_supported("issue reactions (only comments have them)"))
    }

    async fn remove_issue_reaction(&self, _number: u64, _reaction: &str) -> Result<()> {
        Err(not_supported("issue reactions (only comments have them)"))
    }

    async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        self.pull(number).await
    }

    async fn list_pull_requests(&self, opts: &ListPullRequestsOpts) -> Result<Vec<PullRequest>> {
        // `Closed` covers two states (completed and abandoned), so it is filtered here.
        let status = match opts.state {
            PullRequestStateFilter::Open => "active",
            PullRequestStateFilter::Closed | PullRequestStateFilter::All => "all",
        };
        let mut query = vec![("searchCriteria.status", status.to_string())];
        if let Some(ref branch) = opts.head_branch {
            query.push((
                "searchCriteria.sourceRefName",
                format!("refs/heads/{}", short_ref(branch)),
            ));
        }
        let only_closed = opts.state == PullRequestStateFilter::Closed;
        let raw = self
            .list_raw_pulls(&query, opts.limit, |p| {
                !only_closed || p.state() != PullRequestState::Open
            })
            .await?;
        let raw = self.full_descriptions(raw).await?;
        Ok(raw.into_iter().map(|p| self.pull_model(p)).collect())
    }

    async fn create_pull_request(&self, req: &CreatePullRequest) -> Result<PullRequest> {
        let body = json!({
            "sourceRefName": format!("refs/heads/{}", short_ref(&req.head_branch)),
            "targetRefName": format!("refs/heads/{}", short_ref(&req.base_branch)),
            "title": req.title,
            "description": req.body,
            "isDraft": req.draft,
        });
        let raw: AzPullRequest = self
            .http
            .post_json(&self.git("/pullrequests"), &body)
            .await?;
        self.pull(raw.pull_request_id).await
    }

    async fn update_pull_request(
        &self,
        number: u64,
        req: &UpdatePullRequest,
    ) -> Result<PullRequest> {
        let mut body = json!({});
        if let Some(ref title) = req.title {
            body["title"] = json!(title);
        }
        if let Some(ref description) = req.body {
            body["description"] = json!(description);
        }
        if let Some(state) = req.state {
            body["status"] = json!(match state {
                IssueState::Open => "active",
                IssueState::Closed => "abandoned",
            });
        }
        if let Some(ref base) = req.base_branch {
            body["targetRefName"] = json!(format!("refs/heads/{}", short_ref(base)));
        }
        if body.as_object().is_some_and(|o| !o.is_empty()) {
            let _: Value = self
                .http
                .patch_json(&self.pull_path(number, ""), &body)
                .await?;
        }
        self.pull(number).await
    }

    async fn list_pr_files(&self, number: u64) -> Result<Vec<DiffFile>> {
        let diffs = self.pull_diff(number).await?;
        Ok(diffs.iter().map(FileDiff::to_model).collect())
    }

    async fn get_pr_diff(&self, number: u64) -> Result<String> {
        let diffs = self.pull_diff(number).await?;
        Ok(diffs.iter().map(FileDiff::section).collect())
    }

    /// Comments on the pull request as a whole; comments on files are review threads.
    async fn list_pr_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let threads = self.threads(number).await?;
        Ok(threads
            .into_iter()
            .filter(|t| t.file_path().is_none())
            .flat_map(|t| {
                let id = t.id;
                t.comments
                    .into_iter()
                    .map(move |c| self.comment_model(number, id, c))
            })
            .collect())
    }

    async fn add_pr_comment(&self, number: u64, body: &str) -> Result<Comment> {
        self.create_thread(number, body, None).await
    }

    async fn update_pr_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let (thread, comment) = parse_comment_key(comment_id)?;
        let path = self.pull_path(number, &format!("/threads/{thread}/comments/{comment}"));
        let raw: AzComment = self
            .http
            .patch_json(&path, &json!({ "content": body }))
            .await?;
        Ok(self.comment_model(number, thread, raw))
    }

    async fn delete_pr_comment(&self, number: u64, comment_id: &str) -> Result<()> {
        let (thread, comment) = parse_comment_key(comment_id)?;
        let path = self.pull_path(number, &format!("/threads/{thread}/comments/{comment}"));
        self.http.delete(&path).await
    }

    async fn list_comment_reactions(
        &self,
        number: u64,
        comment_id: &str,
        is_pr: bool,
    ) -> Result<Vec<Reaction>> {
        if !is_pr {
            return self.work_item_comment_reactions(number, comment_id).await;
        }
        let path = self.likes_path(number, comment_id)?;
        let users: AzList<AzIdentity> = self.http.get_json(&path, &[]).await?;
        Ok(users
            .value
            .into_iter()
            .map(|u| Reaction {
                id: None,
                content: "+1".to_string(),
                user: Some(u.into_user()),
                created_at: None,
            })
            .collect())
    }

    async fn add_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        content: &str,
        is_pr: bool,
    ) -> Result<Reaction> {
        let content = normalize_reaction_content(content);
        if is_pr {
            Self::reaction_like(&content)?;
            let path = self.likes_path(number, comment_id)?;
            self.http.post_empty(&path, Some(&json!({}))).await?;
        } else {
            let path = self.reaction_path(number, comment_id, &content)?;
            self.http.put_empty(&path, &json!({})).await?;
        }
        Ok(Reaction {
            id: None,
            content,
            user: None,
            created_at: None,
        })
    }

    async fn remove_comment_reaction(
        &self,
        number: u64,
        comment_id: &str,
        reaction: &str,
        is_pr: bool,
    ) -> Result<()> {
        let path = if is_pr {
            Self::reaction_like(reaction)?;
            self.likes_path(number, comment_id)?
        } else {
            self.reaction_path(number, comment_id, &normalize_reaction_content(reaction))?
        };
        self.http.delete(&path).await
    }

    async fn list_pr_reactions(&self, _number: u64) -> Result<Vec<Reaction>> {
        Err(not_supported(
            "pull request reactions (only comments have likes)",
        ))
    }

    async fn add_pr_reaction(&self, _number: u64, _content: &str) -> Result<Reaction> {
        Err(not_supported(
            "pull request reactions (only comments have likes)",
        ))
    }

    async fn remove_pr_reaction(&self, _number: u64, _reaction: &str) -> Result<()> {
        Err(not_supported(
            "pull request reactions (only comments have likes)",
        ))
    }

    /// All discussion threads: on Azure DevOps a general comment is a resolvable thread as well,
    /// so those are included without a path.
    async fn list_pr_review_threads(&self, number: u64) -> Result<Vec<ReviewThread>> {
        let threads = self.threads(number).await?;
        Ok(threads
            .into_iter()
            .map(|t| self.thread_model(number, t))
            .collect())
    }

    async fn reply_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let thread = parse_thread_id(thread_id)?;
        let path = self.pull_path(number, &format!("/threads/{thread}/comments"));
        // The first comment of every thread has id 1.
        let payload = json!({ "content": body, "parentCommentId": 1, "commentType": "text" });
        let raw: AzComment = self.http.post_json(&path, &payload).await?;
        Ok(self.comment_model(number, thread, raw))
    }

    async fn resolve_pr_review_thread(
        &self,
        number: u64,
        thread_id: &str,
        resolved: bool,
    ) -> Result<()> {
        let thread = parse_thread_id(thread_id)?;
        let path = self.pull_path(number, &format!("/threads/{thread}"));
        let status = if resolved { "fixed" } else { "active" };
        let _: Value = self
            .http
            .patch_json(&path, &json!({ "status": status }))
            .await?;
        Ok(())
    }

    async fn add_pr_review_comment(&self, req: &CreatePullRequestReviewComment) -> Result<Comment> {
        self.create_review_comment(req).await
    }

    /// A review is a vote (approve: 10, request changes: -5 "wait for author") plus, when there is
    /// a text, a comment thread. Neither has a check of the head commit: it is read right before
    /// the write, and a push in between is not noticed. Neither is a push to a fork that Azure DevOps
    /// has not recorded yet.
    ///
    /// Each line comment is a thread of its own. They come first and the vote last, with the head
    /// read again in between.
    async fn submit_pr_review(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        let has_body = !req.body.trim().is_empty();
        let vote = match req.event {
            ReviewEvent::Approve => Some((10, "Approved")),
            ReviewEvent::RequestChanges => Some((-5, "Waiting for author")),
            ReviewEvent::Comment if has_body || !req.comments.is_empty() => None,
            ReviewEvent::Comment => {
                return Err(Error::Validation("a comment review needs a body".into()));
            }
        };
        let confirm = || {
            confirm_if_expected(
                req.expected_head_sha.as_deref(),
                number,
                self.get_pr_head_sha(number),
            )
        };
        let Some((vote, label)) = vote else {
            let head = confirm().await?;
            if req.comments.is_empty() {
                return self.add_pr_comment(number, &req.body).await;
            }
            let (first, _) = self.post_review(number, req, head.as_deref()).await?;
            return Ok(first);
        };
        // Everything that can be refused without writing anything comes first.
        let viewer = self.viewer().await?;
        let head = confirm().await?;
        let path = self.pull_path(
            number,
            &format!("/reviewers/{}", encode_segment(&viewer.id)),
        );
        let ballot = json!({ "id": viewer.id, "vote": vote });
        let cast = async || -> Result<Value> { self.http.put_json(&path, &ballot).await };
        if !req.comments.is_empty() {
            let (first, written) = self.post_review(number, req, head.as_deref()).await?;
            if let Err(e) = confirm().await {
                return Err(written.fail(e));
            }
            return match cast().await {
                Ok(_) => Ok(first),
                Err(e) => Err(written.verdict_failed(e)),
            };
        }
        cast().await?;
        if has_body {
            return self.add_pr_comment(number, &req.body).await;
        }
        Ok(Comment {
            id: format!("vote-{number}"),
            body: label.to_string(),
            author: plain_user(viewer.provider_display_name.unwrap_or_default()),
            created_at: chrono::Utc::now(),
            updated_at: None,
            reply_to: None,
            url: None,
        })
    }

    async fn get_pr_head_sha(&self, number: u64) -> Result<Option<String>> {
        let raw = self.raw_pull(number).await?;
        self.source_tip(&raw).await
    }

    async fn get_pr_diff_head_sha(&self, number: u64) -> Result<Option<String>> {
        let raw = self.raw_pull(number).await?;
        self.current_head(&raw).await
    }

    async fn merge_pull_request(&self, number: u64, req: &MergePullRequest) -> Result<()> {
        let message: Vec<&str> = [&req.commit_title, &req.commit_message]
            .into_iter()
            .filter_map(|m| m.as_deref())
            .filter(|m| !m.trim().is_empty())
            .collect();
        let strategy = match req.method {
            MergeMethod::Merge => "noFastForward",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase if !message.is_empty() => {
                return Err(not_supported("commit message of a rebase merge"));
            }
            MergeMethod::Rebase => "rebase",
        };
        let raw = self.raw_pull(number).await?;
        if raw.state() != PullRequestState::Open {
            return Err(Error::Validation(format!(
                "pull request #{number} is already {}",
                raw.status
            )));
        }
        // Right after a push, `lastMergeSourceCommit` is still the previous head.
        let pinned = confirm_if_expected(
            req.expected_head_sha.as_deref(),
            number,
            self.source_tip(&raw),
        )
        .await?;
        let Some(head) = pinned.as_deref().or(raw.head_sha()) else {
            return Err(Error::Validation(format!(
                "Azure DevOps has not prepared the merge of pull request #{number} yet"
            )));
        };
        // The branch of a fork is not ours to delete.
        let delete = req.delete_branch && raw.fork_source.is_none();
        let mut options = json!({ "mergeStrategy": strategy, "deleteSourceBranch": delete });
        if !message.is_empty() {
            options["mergeCommitMessage"] = json!(message.join("\n\n"));
        }
        let body = json!({
            "status": "completed",
            // Refuses to merge commits pushed in the meantime.
            "lastMergeSourceCommit": { "commitId": head },
            "completionOptions": options,
        });
        let updated: Result<AzPullRequest> = self
            .http
            .patch_json(&self.pull_path(number, ""), &body)
            .await;
        let updated = self
            .explain_completion(updated, pinned.as_deref(), number)
            .await?;
        self.wait_completed(updated, pinned.as_deref()).await
    }

    async fn get_release(&self, _tag: &str) -> Result<Release> {
        Err(not_supported("releases"))
    }

    async fn get_latest_release(&self, _opts: &GetLatestReleaseOpts) -> Result<Release> {
        Err(not_supported("releases"))
    }

    async fn list_releases(&self, _opts: &ListReleasesOpts) -> Result<Vec<Release>> {
        Err(not_supported("releases"))
    }

    async fn create_release(&self, _req: &CreateRelease) -> Result<Release> {
        Err(not_supported("releases"))
    }

    async fn upload_release_asset(&self, _req: &UploadReleaseAsset) -> Result<Asset> {
        Err(not_supported("release assets"))
    }

    async fn list_workflows(&self) -> Result<Vec<Workflow>> {
        self.pipelines().await
    }

    async fn get_workflow(&self, workflow_id: &str) -> Result<Workflow> {
        self.pipeline(workflow_id).await
    }

    async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun> {
        self.run(run_id).await
    }

    async fn list_workflow_runs(&self, opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        self.runs(opts).await
    }

    async fn list_workflow_jobs(&self, run_id: &str) -> Result<Vec<WorkflowJob>> {
        self.jobs(run_id).await
    }

    async fn get_job_logs(&self, job_id: &str) -> Result<String> {
        self.job_log(job_id).await
    }

    async fn dispatch_workflow(&self, req: &DispatchWorkflow) -> Result<DispatchedRun> {
        self.run_pipeline(req).await
    }

    async fn rerun_workflow_run(&self, run_id: &str, failed_only: bool) -> Result<()> {
        self.retry_run(run_id, failed_only).await
    }

    async fn cancel_workflow_run(&self, run_id: &str) -> Result<()> {
        self.cancel_run(run_id).await
    }

    async fn list_workflow_artifacts(&self, run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        self.artifacts(run_id).await
    }

    async fn download_workflow_artifact(&self, artifact_id: &str) -> Result<Vec<u8>> {
        self.artifact_bytes(artifact_id).await
    }

    async fn list_labels(&self) -> Result<Vec<Label>> {
        Ok(self.tags().await?.into_iter().map(tag_label).collect())
    }

    async fn create_label(&self, _req: &CreateLabel) -> Result<Label> {
        Err(not_supported(
            "label creation (a tag exists once a work item uses it)",
        ))
    }

    async fn delete_label(&self, name: &str) -> Result<()> {
        let path = self.api(&format!("wit/tags/{}", encode_segment(name)));
        self.http.delete(&path).await
    }

    async fn list_milestones(&self, state: IssueStateFilter) -> Result<Vec<Milestone>> {
        self.iterations(state).await
    }

    async fn create_milestone(&self, req: &CreateMilestone) -> Result<Milestone> {
        self.create_iteration(req).await
    }

    async fn request_json(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value> {
        self.http.request_json(method, path, body).await
    }

    async fn upsert_file(
        &self,
        path: &str,
        branch: &str,
        content: &[u8],
        message: &str,
        existing_sha: Option<&str>,
    ) -> Result<()> {
        let current = self.current_blob(path, branch, existing_sha).await?;
        let change = json!({
            "changeType": if current.is_some() { "edit" } else { "add" },
            "item": { "path": format!("/{}", trim_slash(path)) },
            "newContent": {
                "content": BASE64.encode(content),
                "contentType": "base64encoded",
            },
        });
        self.push_change(branch, message, change).await
    }

    async fn delete_file(
        &self,
        path: &str,
        branch: &str,
        message: &str,
        existing_sha: Option<&str>,
    ) -> Result<()> {
        if self
            .current_blob(path, branch, existing_sha)
            .await?
            .is_none()
        {
            return Err(Error::NotFound(format!(
                "file '{path}' not found on '{branch}'"
            )));
        }
        let change = json!({
            "changeType": "delete",
            "item": { "path": format!("/{}", trim_slash(path)) },
        });
        self.push_change(branch, message, change).await
    }
}

fn parse_thread_id(id: &str) -> Result<u64> {
    id.trim()
        .parse()
        .map_err(|_| Error::Validation(format!("invalid Azure DevOps thread id '{id}'")))
}

impl AzureDevOpsRepository {
    fn tag_model(&self, raw: AzRef) -> Tag {
        let name = short_ref(&raw.name).to_string();
        Tag {
            url: Some(format!(
                "{}?version=GT{}",
                self.repo_url(),
                encode_segment(&name)
            )),
            name,
            sha: raw.commit().to_string(),
            message: None,
            created_at: None,
            author: None,
            verified: false,
        }
    }

    fn code_result(&self, raw: AzCodeResult) -> CodeSearchResult {
        let path = trim_slash(&raw.path).to_string();
        let branch = raw.versions.into_iter().find_map(|v| v.branch_name);
        let mut url = format!("{}?path={}", self.repo_url(), encode_segment(&raw.path));
        if let Some(ref b) = branch {
            url.push_str(&format!("&version=GB{}", encode_segment(b)));
        }
        let snippet = raw
            .matches
            .get("content")
            .and_then(Value::as_array)
            .and_then(|hits| hits.iter().find_map(|h| h.get("codeSnippet")))
            .and_then(Value::as_str)
            .map(str::to_string);
        CodeSearchResult {
            name: raw
                .file_name
                .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(&path).to_string()),
            path,
            sha: raw.content_id,
            git_ref: branch,
            // Hits are reported as character offsets.
            line: None,
            snippet,
            url: Some(url),
        }
    }
}

/// Azure DevOps organization (`{organization}`) or project (`{organization}/{project}`).
pub struct AzureDevOpsOwner {
    http: HttpClient,
    owner_ref: OwnerRef,
    org: String,
    project: Option<String>,
}

impl AzureDevOpsOwner {
    pub fn new(owner_ref: OwnerRef, opts: &ClientOptions) -> Result<Self> {
        let http = make_http(
            &owner_ref.api_base_url,
            &owner_ref.host,
            owner_ref.is_default_host,
            opts,
        )?;
        let (org, project) = split_owner(&owner_ref.name);
        Ok(Self {
            http,
            owner_ref,
            org,
            project,
        })
    }

    fn org_path(&self, suffix: &str) -> String {
        let scope = format!("/{}", encode_path(&self.org));
        api_path(&scope, suffix, API_VERSION)
    }

    fn project_path(&self, project: &str, suffix: &str) -> String {
        let scope = format!("/{}/{}", encode_path(&self.org), encode_segment(project));
        api_path(&scope, suffix, API_VERSION)
    }

    /// Project and name of a repository of this owner; an organization needs `project/name`.
    fn locate<'a>(&'a self, name: &'a str) -> Result<(&'a str, &'a str)> {
        match (&self.project, name.split_once('/')) {
            (Some(project), None) => Ok((project, name)),
            (None, Some((project, name))) => Ok((project, name)),
            _ => Err(Error::Validation(format!(
                "name the repository '{name}' as '{}'",
                if self.project.is_some() {
                    "repository"
                } else {
                    "project/repository"
                }
            ))),
        }
    }

    async fn repositories(&self) -> Result<Vec<AzRepo>> {
        let path = match self.project {
            Some(ref project) => self.project_path(project, "git/repositories"),
            None => self.org_path("git/repositories"),
        };
        // One unpaged list.
        let list: AzList<AzRepo> = self.http.get_json(&path, &[]).await?;
        Ok(list.value)
    }

    async fn project(&self, name: &str) -> Result<AzProject> {
        let path = self.org_path(&format!("projects/{}", encode_segment(name)));
        self.http.get_json(&path, &[]).await
    }
}

#[async_trait]
impl ForgeOwner for AzureDevOpsOwner {
    fn forge(&self) -> ForgeKind {
        ForgeKind::AzureDevOps
    }

    fn name(&self) -> &str {
        &self.owner_ref.name
    }

    /// `owner` is `{organization}/{project}`; for an organization alone, `name` has to be
    /// `{project}/{repository}`.
    fn open_repository(&self, owner: &str, name: &str) -> Result<Repository> {
        let repo_ref = match (split_owner(owner), name.split_once('/')) {
            ((org, None), Some((project, name))) => self
                .owner_ref
                .repo_ref_with_owner(&format!("{org}/{project}"), name),
            _ => self.owner_ref.repo_ref_with_owner(owner, name),
        };
        let provider = AzureDevOpsRepository::from_http(self.http.clone(), repo_ref)?;
        Ok(Repository::new(Arc::new(provider)))
    }

    async fn get_user(&self) -> Result<User> {
        let web = &self.owner_ref.web_base_url;
        let Some(ref name) = self.project else {
            // An organization has no profile: listing its projects proves that it exists.
            let query = [("$top", "1".to_string())];
            let _: Value = self
                .http
                .get_json(&self.org_path("projects"), &query)
                .await?;
            return Ok(User {
                url: Some(format!("{web}/{}", encode_path(&self.org))),
                ..plain_user(self.org.clone())
            });
        };
        let project = match self.project(name).await {
            Ok(project) => project,
            // Projects are organization-level and need a sign-in even when the project is public;
            // its repositories are readable and name it.
            Err(Error::Auth(message)) => self
                .repositories()
                .await?
                .into_iter()
                .find_map(|r| r.project)
                .ok_or(Error::Auth(message))?,
            Err(e) => return Err(e),
        };
        Ok(project_user(&self.org, web, &project))
    }

    async fn list_repositories(&self, opts: &ListOwnerReposOpts) -> Result<Vec<RepoInfo>> {
        let repos = self.repositories().await?;
        Ok(repos
            .into_iter()
            .take(opts.limit.unwrap_or(usize::MAX))
            .map(|r| repo_info(r, &self.org, &self.owner_ref.web_base_url))
            .collect())
    }

    async fn create_repository(&self, req: &CreateRepoRequest) -> Result<RepoInfo> {
        if !req.description.trim().is_empty() {
            return Err(not_supported("repository description"));
        }
        let (project, name) = self.locate(&req.name)?;
        let project = self.project(project).await?;
        // Visibility belongs to the project.
        let private = project.visibility.as_deref() != Some("public");
        if private != req.private {
            return Err(Error::Validation(format!(
                "repositories of project '{}' are {}: Azure DevOps sets the visibility per project",
                project.name,
                if private { "private" } else { "public" }
            )));
        }
        let body = json!({ "name": name, "project": { "id": project.id } });
        let path = self.project_path(&project.name, "git/repositories");
        let mut raw: AzRepo = self.http.post_json(&path, &body).await?;
        // The response repeats the project without its visibility.
        raw.project = Some(project);
        Ok(repo_info(raw, &self.org, &self.owner_ref.web_base_url))
    }

    /// Moves the repository to the project's recycle bin.
    async fn delete_repository(&self, name: &str) -> Result<()> {
        let (project, name) = self.locate(name)?;
        let get = self.project_path(
            project,
            &format!("git/repositories/{}", encode_segment(name)),
        );
        let raw: AzRepo = self.http.get_json(&get, &[]).await?;
        // Deleting works by id only.
        let path = self.project_path(project, &format!("git/repositories/{}", raw.id));
        self.http.delete(&path).await
    }
}
