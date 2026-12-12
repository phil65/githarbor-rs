use githarbor::{
    DownloadOpts, GetLatestReleaseOpts, ListCommitsOpts, ListIssuesOpts, ListPullRequestsOpts,
    ListReleasesOpts, SearchCodeOpts, SearchIssuesOpts,
};

use crate::{Cli, Command, open_repo, print_json};

pub(crate) async fn run_repo_commands(cli: &Cli) -> Result<bool, Box<dyn std::error::Error>> {
    let as_json = cli.json;
    match &cli.command {
        Command::Info { repo } => {
            let info = open_repo(repo, cli).await?.get_info().await?;
            if as_json {
                print_json(&info)?;
            } else {
                println!("{} ({})", info.full_name, info.html_url);
                if let Some(desc) = &info.description {
                    println!("  {desc}");
                }
                println!(
                    "  default={} stars={} forks={} open_issues={}",
                    info.default_branch, info.stars, info.forks, info.open_issues_count
                );
            }
        }
        Command::Branches { repo } => {
            let branches = open_repo(repo, cli).await?.list_branches().await?;
            if as_json {
                print_json(&branches)?;
            } else {
                for b in branches {
                    let marker = if b.default { "*" } else { " " };
                    let short = &b.sha[..b.sha.floor_char_boundary(b.sha.len().min(10))];
                    println!("{marker} {:<30} {short}", b.name);
                }
            }
        }
        Command::Tags { repo } => {
            let tags = open_repo(repo, cli).await?.list_tags().await?;
            if as_json {
                print_json(&tags)?;
            } else {
                for t in tags {
                    let short = &t.sha[..t.sha.floor_char_boundary(t.sha.len().min(10))];
                    println!("{:<24} {short}", t.name);
                }
            }
        }
        Command::Commits {
            repo,
            branch,
            author,
            path,
            limit,
        } => {
            let commits = open_repo(repo, cli)
                .await?
                .list_commits(&ListCommitsOpts {
                    branch: branch.clone(),
                    author: author.clone(),
                    path: path.clone(),
                    limit: Some(*limit),
                    ..Default::default()
                })
                .await?;
            if as_json {
                print_json(&commits)?;
            } else {
                for c in commits {
                    let short = &c.sha[..c.sha.floor_char_boundary(c.sha.len().min(8))];
                    let first_line = c.message.lines().next().unwrap_or("");
                    println!("{short} {first_line}");
                }
            }
        }
        Command::Compare { base, head, repo } => {
            let cmp = open_repo(repo, cli)
                .await?
                .compare_branches(base, head)
                .await?;
            if as_json {
                print_json(&cmp)?;
            } else {
                println!(
                    "{}..{}: {} commits, {} files (+{} / -{})",
                    cmp.base,
                    cmp.head,
                    cmp.commits.len(),
                    cmp.files.len(),
                    cmp.total_additions,
                    cmp.total_deletions
                );
            }
        }
        Command::Issues {
            repo,
            state,
            labels,
            limit,
        } => {
            let issues = open_repo(repo, cli)
                .await?
                .list_issues(&ListIssuesOpts {
                    state: *state,
                    labels: labels.clone(),
                    limit: Some(*limit),
                })
                .await?;
            if as_json {
                print_json(&issues)?;
            } else {
                for i in issues {
                    println!(
                        "#{:<5} [{}] {}",
                        i.number,
                        format!("{:?}", i.state).to_lowercase(),
                        i.title
                    );
                }
            }
        }
        Command::SearchIssues {
            query,
            repo,
            state,
            labels,
            limit,
        } => {
            let issues = open_repo(repo, cli)
                .await?
                .search_issues(
                    query,
                    &SearchIssuesOpts {
                        state: *state,
                        labels: labels.clone(),
                        limit: Some(*limit),
                    },
                )
                .await?;
            if as_json {
                print_json(&issues)?;
            } else {
                for i in issues {
                    println!(
                        "#{:<5} [{}] {}",
                        i.number,
                        format!("{:?}", i.state).to_lowercase(),
                        i.title
                    );
                }
            }
        }
        Command::SearchCode {
            query,
            repo,
            git_ref,
            path,
            extension,
            limit,
        } => {
            let hits = open_repo(repo, cli)
                .await?
                .search_code(
                    query,
                    &SearchCodeOpts {
                        git_ref: git_ref.clone(),
                        path: path.clone(),
                        extension: extension.clone(),
                        limit: Some(*limit),
                    },
                )
                .await?;
            if as_json {
                print_json(&hits)?;
            } else {
                for h in hits {
                    let loc = match h.line {
                        Some(l) => format!("{}:{l}", h.path),
                        None => h.path.clone(),
                    };
                    let preview = h
                        .snippet
                        .as_deref()
                        .and_then(|s| s.lines().find(|l| !l.trim().is_empty()))
                        .map(str::trim)
                        .unwrap_or("");
                    if preview.is_empty() {
                        println!("{loc}");
                    } else {
                        println!("{loc}  {preview}");
                    }
                }
            }
        }
        Command::UploadAsset {
            tag,
            file,
            repo,
            name,
            label,
            content_type,
        } => {
            let asset = open_repo(repo, cli)
                .await?
                .upload_release_asset_file(
                    tag,
                    file,
                    name.as_deref(),
                    label.as_deref(),
                    content_type.as_deref(),
                )
                .await?;
            if as_json {
                print_json(&asset)?;
            } else {
                println!(
                    "uploaded {} ({} bytes) -> {}",
                    asset.name, asset.size, asset.url
                );
            }
        }
        Command::Prs { repo, state, limit } => {
            let prs = open_repo(repo, cli)
                .await?
                .list_pull_requests(&ListPullRequestsOpts {
                    state: *state,
                    head_branch: None,
                    limit: Some(*limit),
                })
                .await?;
            if as_json {
                print_json(&prs)?;
            } else {
                for pr in prs {
                    println!(
                        "#{:<5} [{}] {} ({} -> {})",
                        pr.number,
                        format!("{:?}", pr.state).to_lowercase(),
                        pr.title,
                        pr.source_branch,
                        pr.target_branch
                    );
                }
            }
        }
        Command::Releases {
            repo,
            latest,
            drafts,
            prereleases,
            limit,
        } => {
            let r = open_repo(repo, cli).await?;
            if *latest {
                let rel = r
                    .get_latest_release(&GetLatestReleaseOpts {
                        include_drafts: *drafts,
                        include_prereleases: *prereleases,
                    })
                    .await?;
                if as_json {
                    print_json(&rel)?;
                } else {
                    println!("{} — {}", rel.tag_name, rel.name);
                }
            } else {
                let rels = r
                    .list_releases(&ListReleasesOpts {
                        include_drafts: *drafts,
                        include_prereleases: *prereleases,
                        limit: Some(*limit),
                    })
                    .await?;
                if as_json {
                    print_json(&rels)?;
                } else {
                    for rel in rels {
                        println!("{:<18} {}", rel.tag_name, rel.name);
                    }
                }
            }
        }
        Command::Languages { repo } => {
            let stats = open_repo(repo, cli).await?.get_languages().await?;
            if as_json {
                print_json(&stats)?;
            } else {
                for (lang, val) in stats.languages {
                    println!("{lang:<20} {val} ({:?})", stats.unit);
                }
            }
        }
        Command::File {
            path,
            repo,
            git_ref,
        } => {
            let content = open_repo(repo, cli)
                .await?
                .get_file(path, git_ref.as_deref())
                .await?;
            if as_json {
                print_json(&content)?;
            } else {
                print!("{}", content.text()?);
            }
        }
        Command::Tree {
            repo,
            path,
            git_ref,
            recursive,
        } => {
            let entries = open_repo(repo, cli)
                .await?
                .list_tree(path, git_ref.as_deref(), *recursive)
                .await?;
            if as_json {
                print_json(&entries)?;
            } else {
                for e in entries {
                    println!("{:?}\t{}", e.kind, e.path);
                }
            }
        }
        Command::Download {
            path,
            dest,
            repo,
            git_ref,
            recursive,
        } => {
            let written = open_repo(repo, cli)
                .await?
                .download(
                    path,
                    dest,
                    &DownloadOpts {
                        git_ref: git_ref.clone(),
                        recursive: *recursive,
                    },
                )
                .await?;
            if as_json {
                print_json(&written)?;
            } else {
                println!("downloaded {} file(s)", written.len());
            }
        }
        Command::RateLimit { repo } => {
            let rl = open_repo(repo, cli).await?.get_rate_limit().await?;
            if as_json {
                print_json(&rl)?;
            } else if let Some(rl) = rl {
                println!(
                    "remaining={}/{} reset={:?}",
                    rl.remaining, rl.limit, rl.reset_at
                );
            } else {
                println!("no rate limit reported");
            }
        }
        Command::Status { git_ref, repo } => {
            let status = open_repo(repo, cli)
                .await?
                .get_commit_status(git_ref)
                .await?;
            if as_json {
                print_json(&status)?;
            } else {
                println!(
                    "{} [{:?}] ({} checks)",
                    status.sha,
                    status.state,
                    status.checks.len()
                );
                for c in status.checks {
                    println!(
                        "  [{:?}] {} {}",
                        c.state,
                        c.context,
                        c.description.as_deref().unwrap_or("")
                    );
                }
            }
        }
        Command::PrDiff { number, repo } => {
            let diff = open_repo(repo, cli).await?.get_pr_diff(*number).await?;
            if as_json {
                print_json(&diff)?;
            } else {
                print!("{diff}");
            }
        }
        Command::PrFiles { number, repo } => {
            let files = open_repo(repo, cli).await?.list_pr_files(*number).await?;
            if as_json {
                print_json(&files)?;
            } else {
                for f in files {
                    println!(
                        "{} {} (+{} / -{})",
                        f.status, f.path, f.additions, f.deletions
                    );
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}
