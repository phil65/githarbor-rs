use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use githarbor::{
    CreatePrFromLocalDiff, DispatchWorkflow, ListWorkflowRunsOpts, MergePullRequest,
    open_workspace_auto,
};

use crate::{Cli, Command, WorkspaceCiCommand, build_opts, is_failed_run, open_repo, print_json};

pub(crate) async fn run_workspace_and_ci_commands(
    cli: &Cli,
) -> Result<bool, Box<dyn std::error::Error>> {
    let as_json = cli.json;
    let Command::WorkspaceCi(cmd) = &cli.command else {
        return Ok(false);
    };
    match cmd {
        WorkspaceCiCommand::WatchRun {
            run_id,
            interval,
            timeout,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let target_id = match run_id {
                Some(id) => id.clone(),
                None => {
                    let runs = r
                        .list_workflow_runs(&ListWorkflowRunsOpts {
                            limit: Some(1),
                            ..Default::default()
                        })
                        .await?;
                    runs.into_iter()
                        .next()
                        .ok_or("no workflow runs found to watch")?
                        .id
                }
            };
            const MAX_WATCH_SECS: u64 = 86_400 * 7;
            let start = Instant::now();
            let max_wait = Duration::from_secs((*timeout).min(MAX_WATCH_SECS));
            let poll_delay = Duration::from_secs((*interval).clamp(1, MAX_WATCH_SECS));
            let mut last_state = String::new();
            let final_run = loop {
                let run = r.get_workflow_run(&target_id).await?;
                let state_sig = format!(
                    "{} / {}",
                    run.status,
                    run.conclusion.as_deref().unwrap_or("-")
                );
                if state_sig != last_state {
                    if !as_json {
                        eprintln!(
                            "[{}s] run {} ({}): {state_sig}",
                            start.elapsed().as_secs(),
                            run.id,
                            run.name
                        );
                    }
                    last_state = state_sig;
                }
                if run.is_finished() {
                    break run;
                }
                let remaining = max_wait.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    return Err(format!(
                        "timed out after {}s waiting for workflow run {}",
                        timeout, run.id
                    )
                    .into());
                }
                tokio::time::sleep(poll_delay.min(remaining)).await;
            };
            if as_json {
                print_json(&final_run)?;
            } else {
                println!(
                    "{}  [{} / {}]  {}  ({})",
                    final_run.id,
                    final_run.status,
                    final_run.conclusion.as_deref().unwrap_or("-"),
                    final_run.name,
                    final_run.url.as_deref().unwrap_or("-")
                );
            }
            if is_failed_run(&final_run.status, final_run.conclusion.as_deref()) {
                return Err(format!(
                    "workflow run {} finished with status={} conclusion={}",
                    final_run.id,
                    final_run.status,
                    final_run.conclusion.as_deref().unwrap_or("-")
                )
                .into());
            }
        }
        WorkspaceCiCommand::MergePr {
            number,
            repo,
            method,
            delete_branch,
            expected_head_sha,
        } => {
            open_repo(repo, cli)
                .await?
                .merge_pull_request(
                    *number,
                    &MergePullRequest {
                        method: *method,
                        delete_branch: *delete_branch,
                        expected_head_sha: expected_head_sha.clone(),
                        ..Default::default()
                    },
                )
                .await?;
            if as_json {
                print_json(&serde_json::json!({"merged": true, "number": number}))?;
            } else {
                println!("merged #{number}");
            }
        }
        WorkspaceCiCommand::Api {
            path,
            repo,
            method,
            body,
        } => {
            let parsed_body = match body {
                Some(raw) => Some(serde_json::from_str::<serde_json::Value>(raw)?),
                None => None,
            };
            let resp = open_repo(repo, cli)
                .await?
                .request_json(method, path, parsed_body.as_ref())
                .await?;
            print_json(&resp)?;
        }
        WorkspaceCiCommand::WsStatus { path, remote } => {
            let ws = open_workspace_auto(path, remote.as_deref(), build_opts(cli)).await?;
            let st = ws.status()?;
            if as_json {
                print_json(&st)?;
            } else {
                println!(
                    "{}/{} ({}) [branch={} dirty={}]",
                    st.owner,
                    st.name,
                    st.forge,
                    st.branch.as_deref().unwrap_or("(detached)"),
                    st.dirty
                );
                for ch in st.changes {
                    let stage = if ch.staged { "staged" } else { "worktree" };
                    println!("  [{:?} / {stage}] {}", ch.kind, ch.path);
                }
            }
        }
        WorkspaceCiCommand::WsDiff {
            path,
            base,
            untracked,
            remote,
        } => {
            let ws = open_workspace_auto(path, remote.as_deref(), build_opts(cli)).await?;
            let diff = ws.local_diff(base.as_deref(), *untracked)?;
            if as_json {
                print_json(&diff)?;
            } else {
                print!("{diff}");
            }
        }
        WorkspaceCiCommand::CurrentPr { path, remote } => {
            let ws = open_workspace_auto(path, remote.as_deref(), build_opts(cli)).await?;
            let pr = ws.current_pr().await?;
            if as_json {
                print_json(&pr)?;
            } else if let Some(pr) = pr {
                println!(
                    "#{} [{}] {} ({} -> {})",
                    pr.number,
                    format!("{:?}", pr.state).to_lowercase(),
                    pr.title,
                    pr.source_branch,
                    pr.target_branch
                );
            } else {
                println!("no open pull request for current branch");
            }
        }
        WorkspaceCiCommand::PrFromLocal {
            title,
            body,
            path,
            base,
            head,
            draft,
            untracked,
            remote,
        } => {
            let ws = open_workspace_auto(path, remote.as_deref(), build_opts(cli)).await?;
            let pr = ws
                .create_pr_from_local_diff(&CreatePrFromLocalDiff {
                    title: title.clone(),
                    body: body.clone(),
                    base_branch: base.clone(),
                    head_branch: head.clone(),
                    draft: *draft,
                    include_untracked: *untracked,
                })
                .await?;
            if as_json {
                print_json(&pr)?;
            } else {
                println!(
                    "created PR #{}: {} ({})",
                    pr.number,
                    pr.title,
                    pr.url.as_deref().unwrap_or("")
                );
            }
        }
        WorkspaceCiCommand::WorkflowRuns {
            repo,
            workflow,
            branch,
            status,
            limit,
        } => {
            let r = open_repo(repo, cli).await?;
            let runs = r
                .list_workflow_runs(&ListWorkflowRunsOpts {
                    workflow_id: workflow.clone(),
                    branch: branch.clone(),
                    status: status.clone(),
                    limit: Some(*limit),
                })
                .await?;
            if as_json {
                print_json(&runs)?;
            } else {
                for run in runs {
                    println!(
                        "{}  [{} / {}]  {}  ({})",
                        run.id,
                        run.status,
                        run.conclusion.as_deref().unwrap_or("-"),
                        run.name,
                        run.branch.as_deref().unwrap_or("-")
                    );
                }
            }
        }
        WorkspaceCiCommand::WorkflowJobs { run_id, repo } => {
            let r = open_repo(repo, cli).await?;
            let jobs = r.list_workflow_jobs(run_id).await?;
            if as_json {
                print_json(&jobs)?;
            } else {
                for j in jobs {
                    println!(
                        "{}  [{} / {}]  {}",
                        j.id,
                        j.status,
                        j.conclusion.as_deref().unwrap_or("-"),
                        j.name
                    );
                }
            }
        }
        WorkspaceCiCommand::JobLogs { job_id, repo } => {
            let r = open_repo(repo, cli).await?;
            let logs = r.get_job_logs(job_id).await?;
            if as_json {
                print_json(&serde_json::json!({ "job_id": job_id, "logs": logs }))?;
            } else {
                crate::output::log(&logs);
            }
        }
        WorkspaceCiCommand::JobAnnotations { job_id, repo } => {
            let r = open_repo(repo, cli).await?;
            let anns = r.list_job_annotations(job_id).await?;
            if as_json {
                print_json(&anns)?;
            } else {
                for a in anns {
                    let lvl = a.level.as_deref().unwrap_or("info");
                    let loc = match (a.path.as_deref(), a.start_line) {
                        (Some(p), Some(l)) => format!("{p}:{l}"),
                        (Some(p), None) => p.to_string(),
                        _ => "-".to_string(),
                    };
                    println!("[{lvl}] {loc}  {}", a.message);
                }
            }
        }
        WorkspaceCiCommand::DispatchWorkflow {
            workflow_id,
            git_ref,
            repo,
            inputs,
        } => {
            let r = open_repo(repo, cli).await?;
            let mut map = BTreeMap::new();
            for kv in inputs {
                let Some((k, v)) = kv.split_once('=') else {
                    return Err(format!("invalid --input '{kv}', expected KEY=VALUE").into());
                };
                map.insert(k.to_string(), v.to_string());
            }
            let dispatched = r
                .dispatch_workflow(&DispatchWorkflow {
                    workflow_id: workflow_id.clone(),
                    git_ref: git_ref.clone(),
                    inputs: map,
                })
                .await?;
            if as_json {
                let mut payload = serde_json::json!({
                    "dispatched": true,
                    "workflow_id": workflow_id,
                    "ref": git_ref
                });
                if let Some(ref run_id) = dispatched.run_id {
                    payload["run_id"] = serde_json::json!(run_id);
                }
                if let Some(ref url) = dispatched.url {
                    payload["url"] = serde_json::json!(url);
                }
                print_json(&payload)?;
            } else if let Some(ref run_id) = dispatched.run_id {
                match dispatched.url.as_deref() {
                    Some(url) => {
                        println!(
                            "dispatched workflow '{workflow_id}' on '{git_ref}' (run {run_id}) {url}"
                        );
                    }
                    None => {
                        println!(
                            "dispatched workflow '{workflow_id}' on '{git_ref}' (run {run_id})"
                        );
                    }
                }
            } else {
                println!("dispatched workflow '{workflow_id}' on '{git_ref}'");
            }
        }
        WorkspaceCiCommand::RerunWorkflow {
            run_id,
            repo,
            failed_only,
        } => {
            let r = open_repo(repo, cli).await?;
            r.rerun_workflow_run(run_id, *failed_only).await?;
            if as_json {
                print_json(&serde_json::json!({
                    "rerun": true,
                    "run_id": run_id,
                    "failed_only": failed_only
                }))?;
            } else {
                println!("triggered rerun for run {run_id}");
            }
        }
        WorkspaceCiCommand::CancelWorkflow { run_id, repo } => {
            let r = open_repo(repo, cli).await?;
            r.cancel_workflow_run(run_id).await?;
            if as_json {
                print_json(&serde_json::json!({ "canceled": true, "run_id": run_id }))?;
            } else {
                println!("canceled run {run_id}");
            }
        }
        WorkspaceCiCommand::WorkflowArtifacts { run_id, repo } => {
            let r = open_repo(repo, cli).await?;
            let artifacts = r.list_workflow_artifacts(run_id).await?;
            if as_json {
                print_json(&artifacts)?;
            } else {
                for a in artifacts {
                    let size = a
                        .size_in_bytes
                        .map(|b| format!("{b} B"))
                        .unwrap_or_else(|| "-".to_string());
                    let exp = if a.expired { " [expired]" } else { "" };
                    println!("{}  {:<32}  {size}{exp}", a.id, a.name);
                }
            }
        }
        WorkspaceCiCommand::DownloadArtifact {
            artifact_id,
            dest,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let written = r.download_workflow_artifact_to(artifact_id, dest).await?;
            if as_json {
                print_json(&serde_json::json!({
                    "artifact_id": artifact_id,
                    "destination": dest,
                    "bytes": written
                }))?;
            } else {
                println!(
                    "downloaded artifact {artifact_id} ({written} bytes) to {}",
                    dest.display()
                );
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}
