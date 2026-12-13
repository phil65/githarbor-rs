use githarbor::{
    CreateIssue, CreatePullRequest, CreateRelease, IssueState, ReviewLineComment, SubmitReview,
    UpdateIssue, UpdatePullRequest,
};

use crate::{Cli, Command, open_repo, print_json};

pub(crate) async fn run_comment_and_mutation_commands(
    cli: &Cli,
) -> Result<bool, Box<dyn std::error::Error>> {
    let as_json = cli.json;
    match &cli.command {
        Command::Comments { number, pr, repo } => {
            let r = open_repo(repo, cli).await?;
            let comments = if *pr {
                r.list_pr_comments(*number).await?
            } else {
                r.list_issue_comments(*number).await?
            };
            if as_json {
                print_json(&comments)?;
            } else {
                for c in comments {
                    println!(
                        "[{}] @{} ({}): {}",
                        c.id, c.author.username, c.created_at, c.body
                    );
                }
            }
        }
        Command::Comment {
            number,
            body,
            pr,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let c = if *pr {
                r.add_pr_comment(*number, body).await?
            } else {
                r.add_issue_comment(*number, body).await?
            };
            if as_json {
                print_json(&c)?;
            } else {
                println!("added comment [{}] on #{number}", c.id);
            }
        }
        Command::EditComment {
            number,
            comment_id,
            body,
            pr,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let c = if *pr {
                r.update_pr_comment(*number, comment_id, body).await?
            } else {
                r.update_issue_comment(*number, comment_id, body).await?
            };
            if as_json {
                print_json(&c)?;
            } else {
                println!("updated comment [{}] on #{number}", c.id);
            }
        }
        Command::DeleteComment {
            number,
            comment_id,
            pr,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            if *pr {
                r.delete_pr_comment(*number, comment_id).await?;
            } else {
                r.delete_issue_comment(*number, comment_id).await?;
            }
            if as_json {
                print_json(&serde_json::json!({
                    "deleted": true,
                    "number": number,
                    "comment_id": comment_id
                }))?;
            } else {
                println!("deleted comment [{comment_id}] on #{number}");
            }
        }
        Command::CommentReactions {
            number,
            comment_id,
            pr,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let reactions = r.list_comment_reactions(*number, comment_id, *pr).await?;
            if as_json {
                print_json(&reactions)?;
            } else {
                for rx in reactions {
                    let who = rx.user.as_ref().map_or("-", |u| u.username.as_str());
                    let id = rx.id.as_deref().unwrap_or("-");
                    println!("{:<10}  by {:<20}  (id={id})", rx.content, who);
                }
            }
        }
        Command::ReactComment {
            number,
            comment_id,
            content,
            pr,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let rx = r
                .add_comment_reaction(*number, comment_id, content, *pr)
                .await?;
            if as_json {
                print_json(&rx)?;
            } else {
                println!(
                    "added reaction '{}' to comment [{comment_id}] (id={})",
                    rx.content,
                    rx.id.as_deref().unwrap_or("-")
                );
            }
        }
        Command::UnreactComment {
            number,
            comment_id,
            reaction,
            pr,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            r.remove_comment_reaction(*number, comment_id, reaction, *pr)
                .await?;
            if as_json {
                print_json(&serde_json::json!({
                    "removed": true,
                    "number": number,
                    "comment_id": comment_id,
                    "reaction": reaction
                }))?;
            } else {
                println!("removed reaction '{reaction}' from comment [{comment_id}]");
            }
        }
        Command::PrThreads {
            number,
            unresolved_only,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let mut threads = r.list_pr_review_threads(*number).await?;
            if *unresolved_only {
                threads.retain(|t| !t.is_resolved);
            }
            if as_json {
                print_json(&threads)?;
            } else {
                for t in threads {
                    let status = if t.is_resolved {
                        "resolved"
                    } else {
                        "unresolved"
                    };
                    let loc = match (&t.path, t.line) {
                        (Some(p), Some(l)) => format!("{p}:{l}"),
                        (Some(p), None) => p.clone(),
                        _ => "-".to_string(),
                    };
                    println!(
                        "{}  [{status}]  {loc}  ({} comments)",
                        t.id,
                        t.comments.len()
                    );
                    for c in &t.comments {
                        println!("  @{}: {}", c.author.username, c.body);
                    }
                }
            }
        }
        Command::ReplyThread {
            number,
            thread_id,
            body,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let c = r.reply_pr_review_thread(*number, thread_id, body).await?;
            if as_json {
                print_json(&c)?;
            } else {
                println!(
                    "replied to thread {thread_id} on PR #{number} (comment {})",
                    c.id
                );
            }
        }
        Command::ResolveThread {
            number,
            thread_id,
            unresolve,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let resolved = !*unresolve;
            r.resolve_pr_review_thread(*number, thread_id, resolved)
                .await?;
            if as_json {
                print_json(&serde_json::json!({
                    "thread_id": thread_id,
                    "resolved": resolved
                }))?;
            } else {
                let verb = if resolved { "resolved" } else { "reopened" };
                println!("{verb} thread {thread_id} on PR #{number}");
            }
        }
        Command::CreateIssue {
            title,
            body,
            labels,
            assignees,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let issue = r
                .create_issue(&CreateIssue {
                    title: title.clone(),
                    body: body.clone(),
                    labels: labels.clone(),
                    assignees: assignees.clone(),
                })
                .await?;
            if as_json {
                print_json(&issue)?;
            } else {
                println!(
                    "created issue #{}: {} ({})",
                    issue.number,
                    issue.title,
                    issue.url.as_deref().unwrap_or("")
                );
            }
        }
        Command::UpdateIssue {
            number,
            title,
            body,
            state,
            labels,
            assignees,
            repo,
        } => {
            let parsed_state = match state.as_deref() {
                Some("open") => Some(IssueState::Open),
                Some("closed") => Some(IssueState::Closed),
                Some(other) => {
                    return Err(
                        format!("invalid issue state '{other}', expected open|closed").into(),
                    );
                }
                None => None,
            };
            let r = open_repo(repo, cli).await?;
            let issue = r
                .update_issue(
                    *number,
                    &UpdateIssue {
                        title: title.clone(),
                        body: body.clone(),
                        state: parsed_state,
                        labels: labels.clone(),
                        assignees: assignees.clone(),
                    },
                )
                .await?;
            if as_json {
                print_json(&issue)?;
            } else {
                println!("updated issue #{}: {}", issue.number, issue.title);
            }
        }
        Command::CreatePr {
            title,
            head,
            base,
            body,
            draft,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let pr = r
                .create_pull_request(&CreatePullRequest {
                    title: title.clone(),
                    body: body.clone(),
                    head_branch: head.clone(),
                    base_branch: base.clone(),
                    draft: *draft,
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
        Command::UpdatePr {
            number,
            title,
            body,
            state,
            base,
            repo,
        } => {
            let parsed_state = match state.as_deref() {
                Some("open") => Some(IssueState::Open),
                Some("closed") => Some(IssueState::Closed),
                Some(other) => {
                    return Err(format!("invalid PR state '{other}', expected open|closed").into());
                }
                None => None,
            };
            let r = open_repo(repo, cli).await?;
            let pr = r
                .update_pull_request(
                    *number,
                    &UpdatePullRequest {
                        title: title.clone(),
                        body: body.clone(),
                        state: parsed_state,
                        base_branch: base.clone(),
                    },
                )
                .await?;
            if as_json {
                print_json(&pr)?;
            } else {
                println!("updated PR #{}: {}", pr.number, pr.title);
            }
        }
        Command::ReviewPr {
            number,
            event,
            body,
            repo,
            expected_head_sha,
            comments,
        } => {
            let comments = match comments.as_deref() {
                Some(source) => read_comments(source)?,
                None => Vec::new(),
            };
            let r = open_repo(repo, cli).await?;
            let c = r
                .submit_pr_review(
                    *number,
                    &SubmitReview {
                        event: *event,
                        body: body.clone(),
                        expected_head_sha: expected_head_sha.clone(),
                        comments,
                    },
                )
                .await?;
            if as_json {
                print_json(&c)?;
            } else {
                println!("submitted {:?} review on PR #{number}", event);
            }
        }
        Command::CreateRelease {
            tag,
            name,
            body,
            target,
            draft,
            prerelease,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let rel = r
                .create_release(&CreateRelease {
                    tag_name: tag.clone(),
                    name: name.clone(),
                    body: body.clone(),
                    target_commitish: target.clone(),
                    draft: *draft,
                    prerelease: *prerelease,
                })
                .await?;
            if as_json {
                print_json(&rel)?;
            } else {
                println!(
                    "created release {} ({})",
                    rel.tag_name,
                    rel.url.as_deref().unwrap_or("")
                );
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Line comments from a JSON file, or from stdin for `-`.
fn read_comments(source: &str) -> Result<Vec<ReviewLineComment>, Box<dyn std::error::Error>> {
    let text = if source == "-" {
        std::io::read_to_string(std::io::stdin())?
    } else {
        std::fs::read_to_string(source).map_err(|e| format!("cannot read '{source}': {e}"))?
    };
    serde_json::from_str(&text).map_err(|e| format!("invalid line comments: {e}").into())
}
