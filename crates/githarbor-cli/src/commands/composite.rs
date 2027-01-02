use githarbor::{CiTriageOpts, PrContextOpts, WorkspaceBriefOpts, open_workspace_auto};

use crate::{Cli, Command, CompositeCommand, build_opts, open_repo, print_json};

pub(crate) async fn run_composite_commands(cli: &Cli) -> Result<bool, Box<dyn std::error::Error>> {
    let as_json = cli.json;
    let Command::Composite(cmd) = &cli.command else {
        return Ok(false);
    };
    match cmd {
        CompositeCommand::PrContext {
            number,
            no_diff,
            max_diff_bytes,
            all_threads,
            repo,
        } => {
            let mut opts = PrContextOpts {
                include_diff: !*no_diff,
                unresolved_threads_only: !*all_threads,
                ..Default::default()
            };
            if let Some(max) = max_diff_bytes {
                opts.max_diff_bytes = *max;
            }
            let ctx = open_repo(repo, cli)
                .await?
                .pr_context(*number, &opts)
                .await?;
            if as_json {
                print_json(&ctx)?;
            } else {
                println!(
                    "PR #{}: {} ({:?}, {} -> {})",
                    ctx.pr.number,
                    ctx.pr.title,
                    ctx.pr.state,
                    ctx.pr.source_branch,
                    ctx.pr.target_branch
                );
                if let Some(ref st) = ctx.status {
                    println!("CI: {:?} ({} checks)", st.state, st.checks.len());
                }
                println!(
                    "Files: {}  Review threads: {}",
                    ctx.files.len(),
                    ctx.review_threads.len()
                );
                for th in &ctx.review_threads {
                    let loc = th
                        .path
                        .as_deref()
                        .map(|p| match th.line {
                            Some(l) => format!("{p}:{l}"),
                            None => p.to_string(),
                        })
                        .unwrap_or_else(|| "-".to_string());
                    let body = th
                        .comments
                        .first()
                        .map(|c| c.body.lines().next().unwrap_or(""))
                        .unwrap_or("");
                    println!("  [{}] {loc}: {body}", th.id);
                }
                if let Some(ref diff) = ctx.diff {
                    println!(
                        "--- diff ({} bytes{}) ---",
                        ctx.diff_total_bytes,
                        if ctx.diff_truncated {
                            ", truncated"
                        } else {
                            ""
                        }
                    );
                    print!("{diff}");
                    if !diff.ends_with('\n') {
                        println!();
                    }
                }
                for w in &ctx.warnings {
                    eprintln!("warning: {w}");
                }
            }
        }
        CompositeCommand::CiTriage {
            run_id,
            branch,
            log_mode,
            max_jobs,
            max_log_bytes,
            max_log_lines,
            keep_ansi,
            repo,
        } => {
            let mut opts = CiTriageOpts {
                run_id: run_id.clone(),
                branch: branch.clone(),
                log_mode: (*log_mode).into(),
                max_log_bytes_per_job: *max_log_bytes,
                max_log_lines_per_job: *max_log_lines,
                strip_ansi: !*keep_ansi,
                ..Default::default()
            };
            if let Some(n) = max_jobs {
                opts.max_failed_jobs = *n;
            }
            let triage = open_repo(repo, cli).await?.ci_triage(&opts).await?;
            if as_json {
                print_json(&triage)?;
            } else if let Some(ref run) = triage.run {
                println!(
                    "Run #{} '{}' [{} / {}] — {}/{} jobs failed",
                    run.id,
                    run.name,
                    run.status,
                    run.conclusion.as_deref().unwrap_or("-"),
                    triage.failed_job_count,
                    triage.total_jobs
                );
                for fj in &triage.failed_jobs {
                    println!(
                        "\n=== Job '{}' (id={}) — failed steps: [{}] ===",
                        fj.job.name,
                        fj.job.id,
                        fj.failed_steps.join(", ")
                    );
                    if fj.runner_failed {
                        println!("runner_failed: true");
                    }
                    if !fj.failed_tests.is_empty() {
                        print!(
                            "failed_tests ({}): {}",
                            fj.failed_tests.len(),
                            fj.failed_tests.join(", ")
                        );
                        if fj.skipped_failed_tests > 0 {
                            print!(" (+{} more)", fj.skipped_failed_tests);
                        }
                        println!();
                    }
                    for ann in &fj.annotations {
                        let lvl = ann.level.as_deref().unwrap_or("info");
                        let loc = match (ann.path.as_deref(), ann.start_line) {
                            (Some(p), Some(l)) => format!("{p}:{l}"),
                            (Some(p), None) => p.to_string(),
                            _ => String::new(),
                        };
                        let title = ann.title.as_deref().unwrap_or("");
                        if loc.is_empty() && title.is_empty() {
                            println!("  [{lvl}] {}", ann.message);
                        } else if title.is_empty() {
                            println!("  [{lvl}] {loc}: {}", ann.message);
                        } else if loc.is_empty() {
                            println!("  [{lvl}] {title}: {}", ann.message);
                        } else {
                            println!("  [{lvl}] {loc} ({title}): {}", ann.message);
                        }
                    }
                    if let Some(ref excerpt) = fj.log_excerpt {
                        if fj.log_truncated {
                            println!("... (showing excerpt of {} bytes) ...", fj.log_total_bytes);
                        }
                        crate::output::log(excerpt);
                        if !excerpt.ends_with('\n') {
                            println!();
                        }
                    }
                }
                if triage.skipped_failed_jobs > 0 {
                    println!(
                        "\n({} additional failed jobs omitted; raise --max-jobs to inspect)",
                        triage.skipped_failed_jobs
                    );
                }
                for w in &triage.warnings {
                    eprintln!("warning: {w}");
                }
            } else {
                println!("no workflow runs found");
            }
        }
        CompositeCommand::Brief {
            path,
            remote,
            no_ci_triage,
        } => {
            let ws = open_workspace_auto(path, remote.as_deref(), build_opts(cli)).await?;
            let brief = ws
                .brief(&WorkspaceBriefOpts {
                    include_ci_triage: !*no_ci_triage,
                    ..Default::default()
                })
                .await?;
            if as_json {
                print_json(&brief)?;
            } else {
                println!(
                    "{}/{} ({})  branch={}  dirty={} ({} changes)",
                    brief.status.owner,
                    brief.status.name,
                    brief.status.forge,
                    brief.status.branch.as_deref().unwrap_or("(detached)"),
                    brief.status.dirty,
                    brief.status.changes.len()
                );
                if let Some(ref pr) = brief.pr {
                    println!("PR #{}: {} ({:?})", pr.number, pr.title, pr.state);
                } else {
                    println!("PR: none open for current branch");
                }
                if let Some(ref cs) = brief.commit_status {
                    println!("CI: {:?} ({} checks)", cs.state, cs.checks.len());
                }
                println!(
                    "Unresolved review threads: {}",
                    brief.unresolved_review_threads.len()
                );
                if let Some(ref triage) = brief.ci_triage {
                    println!(
                        "CI Triage: {}/{} jobs failed",
                        triage.failed_job_count, triage.total_jobs
                    );
                    for fj in &triage.failed_jobs {
                        println!(
                            "  - {} (steps: [{}])",
                            fj.job.name,
                            fj.failed_steps.join(", ")
                        );
                    }
                }
                for w in &brief.warnings {
                    eprintln!("warning: {w}");
                }
            }
        }
    }
    Ok(true)
}
