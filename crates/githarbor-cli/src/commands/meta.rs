use githarbor::{CreateLabel, CreateMilestone};

use crate::{Cli, Command, MetaCommand, build_opts, mcp, open_repo, print_json};

pub(crate) async fn run_meta_and_server_commands(
    cli: &Cli,
) -> Result<(), Box<dyn std::error::Error>> {
    let as_json = cli.json;
    let Command::Meta(cmd) = &cli.command else {
        return Ok(());
    };
    match cmd {
        MetaCommand::Labels { repo } => {
            let r = open_repo(repo, cli).await?;
            let labels = r.list_labels().await?;
            if as_json {
                print_json(&labels)?;
            } else {
                for l in labels {
                    println!("{}  #{:<6}  {}", l.name, l.color, l.description);
                }
            }
        }
        MetaCommand::CreateLabel {
            name,
            color,
            description,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let lbl = r
                .create_label(&CreateLabel {
                    name: name.clone(),
                    color: color.clone(),
                    description: description.clone(),
                })
                .await?;
            if as_json {
                print_json(&lbl)?;
            } else {
                println!("created label '{}' (#{})", lbl.name, lbl.color);
            }
        }
        MetaCommand::DeleteLabel { name, repo } => {
            let r = open_repo(repo, cli).await?;
            r.delete_label(name).await?;
            if as_json {
                print_json(&serde_json::json!({ "deleted": true, "name": name }))?;
            } else {
                println!("deleted label '{name}'");
            }
        }
        MetaCommand::Milestones { repo, state } => {
            let r = open_repo(repo, cli).await?;
            let milestones = r.list_milestones(*state).await?;
            if as_json {
                print_json(&milestones)?;
            } else {
                for m in milestones {
                    println!("#{}  [{}]  {}", m.number, m.state, m.title);
                }
            }
        }
        MetaCommand::CreateMilestone {
            title,
            description,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let m = r
                .create_milestone(&CreateMilestone {
                    title: title.clone(),
                    description: description.clone(),
                    due_on: None,
                })
                .await?;
            if as_json {
                print_json(&m)?;
            } else {
                println!("created milestone #{}: {}", m.number, m.title);
            }
        }
        MetaCommand::Reactions { number, pr, repo } => {
            let r = open_repo(repo, cli).await?;
            let reactions = if *pr {
                r.list_pr_reactions(*number).await?
            } else {
                r.list_issue_reactions(*number).await?
            };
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
        MetaCommand::React {
            number,
            content,
            pr,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            let rx = if *pr {
                r.add_pr_reaction(*number, content).await?
            } else {
                r.add_issue_reaction(*number, content).await?
            };
            if as_json {
                print_json(&rx)?;
            } else {
                println!(
                    "added reaction '{}' to #{} (id={})",
                    rx.content,
                    number,
                    rx.id.as_deref().unwrap_or("-")
                );
            }
        }
        MetaCommand::Unreact {
            number,
            reaction,
            pr,
            repo,
        } => {
            let r = open_repo(repo, cli).await?;
            if *pr {
                r.remove_pr_reaction(*number, reaction).await?;
            } else {
                r.remove_issue_reaction(*number, reaction).await?;
            }
            if as_json {
                print_json(&serde_json::json!({
                    "removed": true,
                    "number": number,
                    "pr": pr,
                    "reaction": reaction
                }))?;
            } else {
                println!("removed reaction '{reaction}' from #{number}");
            }
        }
        MetaCommand::Mcp {
            repo,
            read_only,
            toolset,
        } => {
            mcp::serve_stdio_with_config(
                repo.clone(),
                build_opts(cli),
                mcp::McpConfig {
                    read_only: *read_only,
                    toolset: *toolset,
                },
            )
            .await?;
        }
    }
    Ok(())
}
