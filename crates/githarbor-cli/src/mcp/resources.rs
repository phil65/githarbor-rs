use githarbor::{CiTriageOpts, PrContextOpts, WorkspaceBriefOpts};
use rmcp::ErrorData as McpError;
use rmcp::model::{
    ListResourceTemplatesResult, ListResourcesResult, ReadResourceResult, Resource,
    ResourceContents, ResourceTemplate,
};

use super::{GitHarborMcp, map_err, to_json_text};

pub(crate) fn list_static_resources() -> ListResourcesResult {
    ListResourcesResult::with_all_items(vec![
        Resource::new("githarbor://workspace/brief", "workspace-brief")
            .with_title("Workspace Brief")
            .with_description(
                "Local git status, open PR for current branch, CI status, unresolved review threads, and failing CI triage",
            )
            .with_mime_type("application/json"),
        Resource::new("githarbor://repo/info", "repo-info")
            .with_title("Repository Info")
            .with_description("Metadata for the default / current repository")
            .with_mime_type("application/json"),
        Resource::new("githarbor://ci/latest", "ci-latest-triage")
            .with_title("Latest CI Triage")
            .with_description(
                "Latest workflow/pipeline run triage with failing jobs, failed steps, and trimmed log tails",
            )
            .with_mime_type("application/json"),
    ])
}

pub(crate) fn list_templates() -> ListResourceTemplatesResult {
    ListResourceTemplatesResult::with_all_items(vec![
        ResourceTemplate::new("githarbor://pr/{number}", "pr-context")
            .with_title("Pull Request Context")
            .with_description(
                "Complete PR context: metadata, CI/Check Runs, changed files, unresolved review threads, and trimmed diff",
            )
            .with_mime_type("application/json"),
        ResourceTemplate::new("githarbor://issue/{number}", "issue-detail")
            .with_title("Issue Detail")
            .with_description("Issue metadata and comments")
            .with_mime_type("application/json"),
        ResourceTemplate::new("githarbor://ci/{run_id}", "ci-run-triage")
            .with_title("CI Run Triage")
            .with_description(
                "Failure triage for a specific workflow/pipeline run (failed jobs, steps, and trimmed log tails)",
            )
            .with_mime_type("application/json"),
        ResourceTemplate::new("githarbor://file/{git_ref}/{path}", "repo-file")
            .with_title("Repository File")
            .with_description("Raw file contents at a specific git ref (branch, tag, or SHA)")
            .with_mime_type("text/plain"),
    ])
}

fn map_resource_err(e: githarbor::Error) -> McpError {
    match e {
        githarbor::Error::NotFound(msg) => McpError::resource_not_found(msg, None),
        other => map_err(other),
    }
}

fn json_resource(uri: &str, text: String) -> ReadResourceResult {
    ReadResourceResult::new(vec![ResourceContents::TextResourceContents {
        uri: uri.to_string(),
        mime_type: Some("application/json".to_string()),
        text,
        meta: None,
    }])
}

pub(crate) async fn read_uri(
    mcp: &GitHarborMcp,
    uri: &str,
) -> Result<ReadResourceResult, McpError> {
    let Some(rest) = uri.strip_prefix("githarbor://") else {
        return Err(McpError::resource_not_found(
            format!("unsupported resource URI scheme (expected githarbor://): '{uri}'"),
            None,
        ));
    };

    if rest == "workspace/brief" {
        let ws = mcp.resolve_workspace(None, None).await?;
        let brief = ws
            .brief(&WorkspaceBriefOpts::default())
            .await
            .map_err(map_resource_err)?;
        if let Some(ref pr) = brief.pr {
            mcp.seen_heads.saw_pull(ws.remote(), pr);
        }
        return Ok(json_resource(uri, to_json_text(&brief)?));
    }

    if rest == "repo/info" {
        let repo = mcp.resolve_repo(None).await?;
        let info = repo.get_info().await.map_err(map_resource_err)?;
        return Ok(json_resource(uri, to_json_text(&info)?));
    }

    if rest == "ci/latest" {
        let repo = mcp.resolve_repo(None).await?;
        let triage = repo
            .ci_triage(&CiTriageOpts::default())
            .await
            .map_err(map_resource_err)?;
        return Ok(json_resource(uri, to_json_text(&triage)?));
    }

    if let Some(num_str) = rest.strip_prefix("pr/") {
        let number: u64 = num_str
            .parse()
            .map_err(|_| McpError::invalid_params(format!("invalid PR number in '{uri}'"), None))?;
        let repo = mcp.resolve_repo(None).await?;
        let ctx = repo
            .pr_context(number, &PrContextOpts::default())
            .await
            .map_err(map_resource_err)?;
        mcp.seen_heads.saw(&repo, number, ctx.diff_head_sha.clone());
        return Ok(json_resource(uri, to_json_text(&ctx)?));
    }

    if let Some(num_str) = rest.strip_prefix("issue/") {
        let number: u64 = num_str.parse().map_err(|_| {
            McpError::invalid_params(format!("invalid issue number in '{uri}'"), None)
        })?;
        let repo = mcp.resolve_repo(None).await?;
        let (issue, comments) =
            tokio::try_join!(repo.get_issue(number), repo.list_issue_comments(number),)
                .map_err(map_resource_err)?;
        let payload = serde_json::json!({ "issue": issue, "comments": comments });
        return Ok(json_resource(uri, to_json_text(&payload)?));
    }

    if let Some(run_id) = rest.strip_prefix("ci/")
        && !run_id.is_empty()
    {
        let repo = mcp.resolve_repo(None).await?;
        let triage = repo
            .ci_triage(&CiTriageOpts {
                run_id: Some(run_id.to_string()),
                ..Default::default()
            })
            .await
            .map_err(map_resource_err)?;
        return Ok(json_resource(uri, to_json_text(&triage)?));
    }

    if let Some(file_rest) = rest.strip_prefix("file/") {
        let Some((raw_ref, raw_path)) = file_rest.split_once('/') else {
            return Err(McpError::invalid_params(
                format!("expected githarbor://file/{{git_ref}}/{{path}}, got '{uri}'"),
                None,
            ));
        };
        let git_ref = percent_encoding::percent_decode_str(raw_ref)
            .decode_utf8()
            .map_err(|_| {
                McpError::invalid_params(format!("invalid UTF-8 git_ref in '{uri}'"), None)
            })?;
        let path = percent_encoding::percent_decode_str(raw_path)
            .decode_utf8()
            .map_err(|_| {
                McpError::invalid_params(format!("invalid UTF-8 path in '{uri}'"), None)
            })?;
        if path.trim().is_empty() {
            return Err(McpError::invalid_params(
                format!("empty file path in '{uri}'"),
                None,
            ));
        }
        let repo = mcp.resolve_repo(None).await?;
        let file = repo
            .get_file(
                path.as_ref(),
                (!git_ref.is_empty()).then_some(git_ref.as_ref()),
            )
            .await
            .map_err(map_resource_err)?;
        let contents = match file.text() {
            Ok(text) => ResourceContents::text(text.to_string(), uri),
            Err(_) => {
                use base64::Engine as _;
                let encoded = base64::engine::general_purpose::STANDARD.encode(&file.bytes);
                ResourceContents::blob(encoded, uri)
            }
        };
        return Ok(ReadResourceResult::new(vec![contents]));
    }

    Err(McpError::resource_not_found(
        format!("unknown githarbor resource URI: '{uri}'"),
        None,
    ))
}
