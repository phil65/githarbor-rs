//! Azure Pipelines as workflows: definitions, builds (runs), timeline jobs, logs and artifacts.

use serde_json::{Value, json};

use super::AzureDevOpsRepository;
use super::client::{not_supported, paginate_token};
use super::types::*;
use crate::error::{Error, Result};
use crate::http::encode_segment;
use crate::model::{
    DispatchWorkflow, DispatchedRun, ListWorkflowRunsOpts, Workflow, WorkflowArtifact, WorkflowJob,
    WorkflowRun,
};

/// Split a `{run}:{rest}` id as returned for jobs and artifacts.
fn split_run_id<'a>(id: &'a str, what: &str) -> Result<(u64, &'a str)> {
    id.split_once(':')
        .and_then(|(run, rest)| Some((run.trim().parse().ok()?, rest)))
        .filter(|(_, rest)| !rest.is_empty())
        .ok_or_else(|| {
            Error::Validation(format!(
                "invalid Azure DevOps {what} id '{id}' (expected 'run:{what}')"
            ))
        })
}

fn parse_run_id(id: &str) -> Result<u64> {
    id.trim()
        .parse()
        .map_err(|_| Error::Validation(format!("invalid Azure DevOps run id '{id}'")))
}

/// `statusFilter` or `resultFilter` for a status in GitHub's or Azure DevOps' spelling.
fn status_filter(status: &str) -> Result<(&'static str, &'static str)> {
    Ok(match status.trim().to_ascii_lowercase().as_str() {
        "completed" => ("statusFilter", "completed"),
        "in_progress" | "inprogress" | "running" => ("statusFilter", "inProgress"),
        "queued" | "notstarted" | "pending" | "waiting" => ("statusFilter", "notStarted"),
        "cancelling" => ("statusFilter", "cancelling"),
        "postponed" => ("statusFilter", "postponed"),
        "success" | "succeeded" => ("resultFilter", "succeeded"),
        "failure" | "failed" => ("resultFilter", "failed"),
        "cancelled" | "canceled" => ("resultFilter", "canceled"),
        "partially_succeeded" | "partiallysucceeded" => ("resultFilter", "partiallySucceeded"),
        _ => {
            return Err(Error::Validation(format!(
                "unknown pipeline run status '{status}'"
            )));
        }
    })
}

/// Download host of pipeline artifacts on Azure DevOps Services. It needs the token for private
/// projects, and no organization can own such a name (organizations are `{name}.visualstudio.com`).
fn is_artifact_host(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|h| h.ends_with(".artifacts.visualstudio.com"))
}

impl AzureDevOpsRepository {
    /// Filter for pipelines whose source is this repository.
    async fn repository_filter(&self) -> Result<[(&'static str, String); 2]> {
        Ok([
            ("repositoryId", self.ids().await?.repository.clone()),
            ("repositoryType", "TfsGit".to_string()),
        ])
    }

    fn pipeline_model(&self, raw: AzDefinition) -> Workflow {
        Workflow {
            id: raw.id.to_string(),
            path: raw
                .process
                .as_ref()
                .and_then(|p| p.yaml_filename.clone())
                .unwrap_or_default(),
            state: raw
                .queue_status
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
            badge_url: raw.badge_url(),
            created_at: raw.created_date,
            updated_at: None,
            name: raw.name,
        }
    }

    async fn raw_pipelines(&self) -> Result<Vec<AzDefinition>> {
        let mut query = self.repository_filter().await?.to_vec();
        // The YAML path is only part of the full definition, and paging needs an order.
        query.push(("includeAllProperties", "true".to_string()));
        query.push(("queryOrder", "definitionNameAscending".to_string()));
        paginate_token(
            &self.http,
            &self.api("build/definitions"),
            &query,
            None,
            |_| true,
        )
        .await
    }

    pub(super) async fn pipelines(&self) -> Result<Vec<Workflow>> {
        let raw = self.raw_pipelines().await?;
        Ok(raw.into_iter().map(|d| self.pipeline_model(d)).collect())
    }

    /// A pipeline by id, or by the name or YAML path of one of this repository's pipelines.
    pub(super) async fn pipeline(&self, id: &str) -> Result<Workflow> {
        if let Ok(id) = id.parse::<u64>() {
            let raw = self
                .http
                .get_json(&self.api(&format!("build/definitions/{id}")), &[])
                .await?;
            return Ok(self.pipeline_model(raw));
        }
        self.pipelines()
            .await?
            .into_iter()
            .find(|w| w.name == id || (!w.path.is_empty() && trim_slash(&w.path) == trim_slash(id)))
            .ok_or_else(|| Error::NotFound(format!("pipeline '{id}' not found")))
    }

    async fn pipeline_id(&self, id: &str) -> Result<u64> {
        match id.parse() {
            Ok(id) => Ok(id),
            Err(_) => {
                let found = self.pipeline(id).await?;
                parse_run_id(&found.id)
            }
        }
    }

    fn run_model(&self, raw: AzBuild) -> WorkflowRun {
        let (status, conclusion) = run_state(raw.status.as_deref(), raw.result.as_deref());
        let trigger = |key: &str| {
            raw.trigger_info
                .get(key)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        // A validation build runs on the merge commit of `refs/pull/{n}/merge`; its trigger names
        // the branch and commit under review.
        let branch = trigger("pr.sourceBranch").or(raw.source_branch);
        let commit_sha = trigger("pr.sourceSha").or(raw.source_version);
        let definition = raw.definition;
        let url = build_url(&self.project_url(), &raw.id.to_string());
        WorkflowRun {
            id: raw.id.to_string(),
            workflow_id: definition
                .as_ref()
                .map(|d| d.id.to_string())
                .unwrap_or_default(),
            name: definition.map(|d| d.name).unwrap_or_default(),
            status,
            conclusion,
            branch: branch.map(|b| short_ref(&b).to_string()),
            commit_sha,
            run_number: raw.build_number_revision,
            logs_url: Some(format!("{url}&view=logs")),
            url: Some(url),
            created_at: raw.queue_time,
            updated_at: raw.last_changed_date.or(raw.finish_time),
            started_at: raw.start_time,
            completed_at: raw.finish_time,
        }
    }

    pub(super) async fn run(&self, run_id: &str) -> Result<WorkflowRun> {
        let id = parse_run_id(run_id)?;
        let raw = self
            .http
            .get_json(&self.api(&format!("build/builds/{id}")), &[])
            .await?;
        Ok(self.run_model(raw))
    }

    /// Runs of this repository, newest first. With a branch, that includes the validation builds
    /// of its open pull requests, which run on `refs/pull/{n}/merge`.
    pub(super) async fn runs(&self, opts: &ListWorkflowRunsOpts) -> Result<Vec<WorkflowRun>> {
        let mut query = self.repository_filter().await?.to_vec();
        query.push(("queryOrder", "queueTimeDescending".to_string()));
        if let Some(ref workflow) = opts.workflow_id {
            query.push(("definitions", self.pipeline_id(workflow).await?.to_string()));
        }
        if let Some(ref status) = opts.status {
            let (name, value) = status_filter(status)?;
            query.push((name, value.to_string()));
        }
        let mut refs = Vec::new();
        if let Some(ref branch) = opts.branch {
            let full = if branch.starts_with("refs/") {
                branch.clone()
            } else {
                format!("refs/heads/{branch}")
            };
            let pulls = self
                .list_raw_pulls(
                    &[
                        ("searchCriteria.status", "active".to_string()),
                        ("searchCriteria.sourceRefName", full.clone()),
                    ],
                    None,
                    // A fork's branch of the same name is another branch.
                    |p| p.fork_source.is_none(),
                )
                .await?;
            refs.extend(
                pulls
                    .iter()
                    .map(|p| Some(format!("refs/pull/{}/merge", p.pull_request_id))),
            );
            refs.push(Some(full));
        } else {
            refs.push(None);
        }

        let path = self.api("build/builds");
        let mut builds: Vec<AzBuild> = Vec::new();
        for git_ref in refs {
            let mut query = query.clone();
            query.extend(git_ref.map(|r| ("branchName", r)));
            builds.extend(
                paginate_token(&self.http, &path, &query, opts.limit, |_: &AzBuild| true).await?,
            );
        }
        builds.sort_by_key(|b| std::cmp::Reverse((b.queue_time, b.id)));
        builds.truncate(opts.limit.unwrap_or(usize::MAX));
        Ok(builds.into_iter().map(|b| self.run_model(b)).collect())
    }

    async fn timeline(&self, run: u64) -> Result<AzTimeline> {
        let path = self.api(&format!("build/builds/{run}/timeline"));
        // A run that has not started has no timeline: the body is empty or `null`.
        let raw = self.http.request_json("GET", &path, None).await?;
        if raw.is_null() {
            return Ok(AzTimeline::default());
        }
        serde_json::from_value(raw).map_err(|e| Error::Decode {
            context: path,
            message: e.to_string(),
        })
    }

    pub(super) async fn jobs(&self, run_id: &str) -> Result<Vec<WorkflowJob>> {
        let id = parse_run_id(run_id)?;
        let timeline = self.timeline(id).await?;
        Ok(timeline.into_jobs(&id.to_string(), &self.project_url()))
    }

    pub(super) async fn job_log(&self, job_id: &str) -> Result<String> {
        let (run, record_id) = split_run_id(job_id, "job")?;
        let timeline = self.timeline(run).await?;
        let record = timeline
            .records
            .iter()
            .find(|r| r.id == record_id)
            .ok_or_else(|| Error::NotFound(format!("job '{record_id}' not found in run {run}")))?;
        let log = record.log.as_ref().ok_or_else(|| {
            Error::NotFound(format!("job '{}' of run {run} has no log", record.name))
        })?;
        // JSON is refused for public projects, plain text works everywhere.
        let path = self.api(&format!("build/builds/{run}/logs/{}", log.id));
        self.http
            .get_text_with_accept(&path, Some("text/plain"))
            .await
    }

    /// Run a pipeline on a branch or tag; the inputs are its YAML `parameters`.
    pub(super) async fn run_pipeline(&self, req: &DispatchWorkflow) -> Result<DispatchedRun> {
        #[derive(serde::Deserialize)]
        struct AzRunResp {
            id: Option<u64>,
            #[serde(rename = "_links")]
            links: Option<AzLinks>,
        }
        let id = self.pipeline_id(&req.workflow_id).await?;
        let revision = self.resolve(&req.git_ref).await?;
        let ref_name = match revision.kind {
            "branch" => format!("refs/heads/{}", revision.name),
            "tag" => format!("refs/tags/{}", revision.name),
            _ => {
                return Err(Error::Validation(
                    "an Azure DevOps pipeline runs on a branch or tag, not on a commit id".into(),
                ));
            }
        };
        let mut body = json!({
            "resources": { "repositories": { "self": { "refName": ref_name } } },
        });
        if !req.inputs.is_empty() {
            body["templateParameters"] = json!(req.inputs);
        }
        let path = self.api(&format!("pipelines/{id}/runs"));
        let (_status, _headers, raw) = self.http.post_json_raw(&path, &body).await?;
        if raw.trim().is_empty() {
            return Ok(DispatchedRun::default());
        }
        let resp: AzRunResp = serde_json::from_str(&raw).map_err(|e| Error::Decode {
            context: path,
            message: e.to_string(),
        })?;
        let run_id = resp.id.map(|run_id| run_id.to_string());
        let url = href(resp.links.and_then(|l| l.web)).or_else(|| {
            run_id
                .as_deref()
                .map(|id| build_url(&self.project_url(), id))
        });
        Ok(DispatchedRun { run_id, url })
    }

    pub(super) async fn retry_run(&self, run_id: &str, failed_only: bool) -> Result<()> {
        if !failed_only {
            return Err(not_supported(
                "re-running a complete run (only its failed jobs; dispatch a new run instead)",
            ));
        }
        let id = parse_run_id(run_id)?;
        let path = self.api(&format!("build/builds/{id}?retry=true"));
        let _: Value = self.http.patch_json(&path, &json!({})).await?;
        Ok(())
    }

    pub(super) async fn cancel_run(&self, run_id: &str) -> Result<()> {
        let id = parse_run_id(run_id)?;
        let path = self.api(&format!("build/builds/{id}"));
        let _: Value = self
            .http
            .patch_json(&path, &json!({ "status": "cancelling" }))
            .await?;
        Ok(())
    }

    pub(super) async fn artifacts(&self, run_id: &str) -> Result<Vec<WorkflowArtifact>> {
        let id = parse_run_id(run_id)?;
        let list: AzList<AzArtifact> = self
            .http
            .get_json(&self.api(&format!("build/builds/{id}/artifacts")), &[])
            .await?;
        Ok(list
            .value
            .into_iter()
            .map(|a| WorkflowArtifact {
                // Artifacts are addressed by run and name; their numeric id leads nowhere.
                id: format!("{id}:{}", a.name),
                size_in_bytes: a.size(),
                expired: false,
                download_url: a.resource.and_then(|r| r.download_url),
                created_at: None,
                expires_at: None,
                name: a.name,
            })
            .collect())
    }

    /// The artifact as a zip archive.
    pub(super) async fn artifact_bytes(&self, artifact_id: &str) -> Result<Vec<u8>> {
        let (run, name) = split_run_id(artifact_id, "artifact")?;
        let path = self.api(&format!(
            "build/builds/{run}/artifacts?artifactName={}",
            encode_segment(name)
        ));
        let artifact: AzArtifact = self.http.get_json(&path, &[]).await?;
        let download = artifact
            .resource
            .and_then(|r| r.download_url)
            .filter(|u| !u.is_empty())
            .ok_or_else(|| not_supported("download of a file share artifact"))?;
        let url = url::Url::parse(&download)
            .map_err(|e| Error::InvalidUrl(format!("invalid artifact URL: {e}")))?;
        if self.http.base_url() == super::CLOUD && is_artifact_host(&url) {
            let origin = url.origin().ascii_serialization();
            return self
                .http
                .for_base_url(origin)
                .get_bytes(&download, &[])
                .await;
        }
        // Elsewhere the token is sent only if this is the API's own origin.
        self.http.get_bytes(&download, &[]).await
    }
}
