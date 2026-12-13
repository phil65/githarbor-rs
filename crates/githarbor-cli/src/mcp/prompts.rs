use githarbor::{CiTriageOpts, PrContextOpts, WorkspaceBriefOpts};
use rmcp::ErrorData as McpError;
use rmcp::model::{
    GetPromptRequestParams, GetPromptResult, ListPromptsResult, Prompt, PromptArgument,
    PromptMessage, Role,
};

use super::{GitHarborMcp, map_err, to_json_text};

pub(crate) fn list_all_prompts() -> ListPromptsResult {
    ListPromptsResult::with_all_items(vec![
        Prompt::new(
            "review-pr",
            Some(
                "Review a pull / merge request using its full PR context (metadata, CI, review threads, and diff)",
            ),
            Some(vec![
                PromptArgument::new("number")
                    .with_description("Pull / merge request number")
                    .with_required(true),
                PromptArgument::new("repo")
                    .with_description("Optional repository URL or local checkout path")
                    .with_required(false),
            ]),
        ),
        Prompt::new(
            "fix-ci",
            Some(
                "Diagnose and fix a failing CI workflow / pipeline run using trimmed failing job logs",
            ),
            Some(vec![
                PromptArgument::new("run_id")
                    .with_description("Optional workflow/pipeline run ID (defaults to latest run)")
                    .with_required(false),
                PromptArgument::new("branch")
                    .with_description("Optional branch filter when run_id is omitted")
                    .with_required(false),
                PromptArgument::new("repo")
                    .with_description("Optional repository URL or local checkout path")
                    .with_required(false),
            ]),
        ),
        Prompt::new(
            "address-pr-feedback",
            Some("Address all unresolved review threads on a pull / merge request"),
            Some(vec![
                PromptArgument::new("number")
                    .with_description("Pull / merge request number")
                    .with_required(true),
                PromptArgument::new("repo")
                    .with_description("Optional repository URL or local checkout path")
                    .with_required(false),
            ]),
        ),
        Prompt::new(
            "workspace-brief",
            Some(
                "Orient on the current local checkout, open PR, CI status, and unresolved review threads",
            ),
            Some(vec![
                PromptArgument::new("path")
                    .with_description("Optional local checkout path (defaults to '.')")
                    .with_required(false),
            ]),
        ),
    ])
}

fn arg_str<'a>(params: &'a GetPromptRequestParams, key: &str) -> Option<&'a str> {
    params
        .arguments
        .as_ref()
        .and_then(|m| m.get(key))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
}

pub(crate) async fn render_prompt(
    mcp: &GitHarborMcp,
    params: GetPromptRequestParams,
) -> Result<GetPromptResult, McpError> {
    match params.name.as_str() {
        "review-pr" => {
            let num_str = arg_str(&params, "number").ok_or_else(|| {
                McpError::invalid_params("missing required argument 'number'", None)
            })?;
            let number: u64 = num_str.parse().map_err(|_| {
                McpError::invalid_params(format!("invalid PR number '{num_str}'"), None)
            })?;
            let repo = mcp.resolve_repo(arg_str(&params, "repo")).await?;
            let ctx = repo
                .pr_context(number, &PrContextOpts::default())
                .await
                .map_err(map_err)?;
            mcp.seen_heads.saw(&repo, number, ctx.diff_head_sha.clone());
            let json = to_json_text(&ctx)?;
            Ok(GetPromptResult::new(vec![PromptMessage::new_text(
                Role::User,
                format!(
                    "Review PR #{number} for correctness, edge cases, security, and test coverage. \
                     Be concise and cite exact files/lines. Here is the structured PR context:\n\n```json\n{json}\n```"
                ),
            )])
            .with_description(format!("PR #{number} review context")))
        }
        "fix-ci" => {
            let repo = mcp.resolve_repo(arg_str(&params, "repo")).await?;
            let triage = repo
                .ci_triage(&CiTriageOpts {
                    run_id: arg_str(&params, "run_id").map(str::to_string),
                    branch: arg_str(&params, "branch").map(str::to_string),
                    ..Default::default()
                })
                .await
                .map_err(map_err)?;
            let json = to_json_text(&triage)?;
            Ok(GetPromptResult::new(vec![PromptMessage::new_text(
                Role::User,
                format!(
                    "Diagnose the root cause of the failing CI job(s) below and propose or implement \
                     the minimal fix:\n\n```json\n{json}\n```"
                ),
            )])
            .with_description("CI failure triage context"))
        }
        "address-pr-feedback" => {
            let num_str = arg_str(&params, "number").ok_or_else(|| {
                McpError::invalid_params("missing required argument 'number'", None)
            })?;
            let number: u64 = num_str.parse().map_err(|_| {
                McpError::invalid_params(format!("invalid PR number '{num_str}'"), None)
            })?;
            let repo = mcp.resolve_repo(arg_str(&params, "repo")).await?;
            let ctx = repo
                .pr_context(number, &PrContextOpts::default())
                .await
                .map_err(map_err)?;
            mcp.seen_heads.saw(&repo, number, ctx.diff_head_sha.clone());
            let json = to_json_text(&ctx)?;
            Ok(GetPromptResult::new(vec![PromptMessage::new_text(
                Role::User,
                format!(
                    "Walk through each unresolved review thread on PR #{number}, apply the needed \
                     code changes, reply concisely via `reply_pr_review_thread`, and resolve \
                     addressed threads via `resolve_pr_review_thread`:\n\n```json\n{json}\n```"
                ),
            )])
            .with_description(format!("Unresolved review threads on PR #{number}")))
        }
        "workspace-brief" => {
            let ws = mcp
                .resolve_workspace(arg_str(&params, "path"), None)
                .await?;
            let brief = ws
                .brief(&WorkspaceBriefOpts::default())
                .await
                .map_err(map_err)?;
            if let Some(ref pr) = brief.pr {
                mcp.seen_heads.saw_pull(ws.remote(), pr);
            }
            let json = to_json_text(&brief)?;
            Ok(GetPromptResult::new(vec![PromptMessage::new_text(
                Role::User,
                format!(
                    "Summarize the current workspace state, highlight anything blocking the PR or CI, \
                     and suggest the next concrete step:\n\n```json\n{json}\n```"
                ),
            )])
            .with_description("Current workspace orientation"))
        }
        other => Err(McpError::invalid_params(
            format!("unknown prompt: '{other}'"),
            None,
        )),
    }
}
