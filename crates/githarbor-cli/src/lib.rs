pub mod mcp;

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use githarbor::{
    ClientOptions, CreatePrFromLocalDiff, DownloadOpts, ForgeKind, GetLatestReleaseOpts,
    IssueStateFilter, ListCommitsOpts, ListIssuesOpts, ListPullRequestsOpts, ListReleasesOpts,
    MergeMethod, MergePullRequest, PullRequestStateFilter, Repository, open_auto,
    open_workspace_auto,
};

#[derive(Debug, Parser)]
#[command(
    name = "githarbor",
    version,
    about = "Unified CLI and MCP server for GitHub, GitLab, and Gitea/Forgejo repositories"
)]
pub struct Cli {
    /// API access token (overrides environment variable).
    #[arg(long, global = true)]
    pub token: Option<String>,

    /// Explicit forge override for self-hosted hosts (github, gitlab, gitea).
    #[arg(long, global = true)]
    pub forge: Option<ForgeKind>,

    /// Custom API base URL (for self-hosted instances or testing).
    #[arg(long, global = true)]
    pub base_url: Option<String>,

    /// Emit JSON output.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Show repository metadata.
    Info {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// List branches.
    Branches {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// List tags.
    Tags {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// List commits.
    Commits {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        author: Option<String>,
        #[arg(long)]
        path: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Compare two branches or commits.
    Compare {
        base: String,
        head: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List issues.
    Issues {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long, default_value = "open")]
        state: IssueStateFilter,
        #[arg(long = "label")]
        labels: Vec<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// List pull / merge requests.
    Prs {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long, default_value = "open")]
        state: PullRequestStateFilter,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// List releases (or show the latest release).
    Releases {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long)]
        latest: bool,
        #[arg(long)]
        drafts: bool,
        #[arg(long)]
        prereleases: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show repository language statistics.
    Languages {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// Fetch and print a file from the repository.
    File {
        path: String,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
    },
    /// List files in a repository tree.
    Tree {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long, default_value = "")]
        path: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
        #[arg(long)]
        recursive: bool,
    },
    /// Download a file or directory to disk.
    Download {
        path: String,
        dest: PathBuf,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
        #[arg(long)]
        recursive: bool,
    },
    /// Show current API rate limit.
    RateLimit {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// Show combined CI / commit status for a git ref or SHA.
    Status {
        git_ref: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Print the raw unified diff of a pull / merge request.
    PrDiff {
        number: u64,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List changed files in a pull / merge request.
    PrFiles {
        number: u64,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List comments on an issue or pull request.
    Comments {
        number: u64,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Merge a pull / merge request.
    MergePr {
        number: u64,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long, default_value = "merge")]
        method: MergeMethod,
        #[arg(long)]
        delete_branch: bool,
    },
    /// Raw authenticated REST escape hatch against the forge API base URL.
    Api {
        path: String,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long, default_value = "GET")]
        method: String,
        #[arg(long)]
        body: Option<String>,
    },
    /// Show local Git workspace status paired with its remote forge.
    WsStatus {
        #[arg(default_value = ".")]
        path: String,
        #[arg(long)]
        remote: Option<String>,
    },
    /// Print a pure-Rust unified diff of local workspace changes (or against a base ref).
    WsDiff {
        #[arg(default_value = ".")]
        path: String,
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        untracked: bool,
        #[arg(long)]
        remote: Option<String>,
    },
    /// Find the open remote pull / merge request for the current local branch.
    CurrentPr {
        #[arg(default_value = ".")]
        path: String,
        #[arg(long)]
        remote: Option<String>,
    },
    /// Turn uncommitted local workspace edits directly into a remote pull / merge request.
    PrFromLocal {
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(default_value = ".")]
        path: String,
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        head: Option<String>,
        #[arg(long)]
        draft: bool,
        #[arg(long)]
        untracked: bool,
        #[arg(long)]
        remote: Option<String>,
    },
    /// Run the stdio MCP server.
    Mcp {
        /// Optional default repository URL or local checkout path.
        #[arg(long)]
        repo: Option<String>,
    },
}

fn build_opts(cli: &Cli) -> ClientOptions {
    let mut opts = ClientOptions::default();
    if let Some(ref t) = cli.token {
        opts = opts.with_token(t.clone());
    }
    if let Some(f) = cli.forge {
        opts = opts.with_forge(f);
    }
    if let Some(ref b) = cli.base_url {
        opts = opts.with_base_url(b.clone());
    }
    opts
}

async fn open_repo(target: &str, cli: &Cli) -> githarbor::Result<Repository> {
    open_auto(target, build_opts(cli)).await
}

fn print_json<T: serde::Serialize>(val: &T) -> Result<(), Box<dyn std::error::Error>> {
    println!("{}", serde_json::to_string_pretty(val)?);
    Ok(())
}

pub async fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    let as_json = cli.json;
    match &cli.command {
        Command::Info { repo } => {
            let info = open_repo(repo, &cli).await?.get_info().await?;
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
            let branches = open_repo(repo, &cli).await?.list_branches().await?;
            if as_json {
                print_json(&branches)?;
            } else {
                for b in branches {
                    let marker = if b.default { "*" } else { " " };
                    println!("{marker} {:<30} {}", b.name, &b.sha[..b.sha.len().min(10)]);
                }
            }
        }
        Command::Tags { repo } => {
            let tags = open_repo(repo, &cli).await?.list_tags().await?;
            if as_json {
                print_json(&tags)?;
            } else {
                for t in tags {
                    println!("{:<24} {}", t.name, &t.sha[..t.sha.len().min(10)]);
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
            let commits = open_repo(repo, &cli)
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
                    let short = &c.sha[..c.sha.len().min(8)];
                    let first_line = c.message.lines().next().unwrap_or("");
                    println!("{short} {first_line}");
                }
            }
        }
        Command::Compare { base, head, repo } => {
            let cmp = open_repo(repo, &cli)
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
            let issues = open_repo(repo, &cli)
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
        Command::Prs { repo, state, limit } => {
            let prs = open_repo(repo, &cli)
                .await?
                .list_pull_requests(&ListPullRequestsOpts {
                    state: *state,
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
            let r = open_repo(repo, &cli).await?;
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
            let stats = open_repo(repo, &cli).await?.get_languages().await?;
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
            let content = open_repo(repo, &cli)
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
            let entries = open_repo(repo, &cli)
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
            let written = open_repo(repo, &cli)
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
            let rl = open_repo(repo, &cli).await?.get_rate_limit().await?;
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
            let status = open_repo(repo, &cli)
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
            let diff = open_repo(repo, &cli).await?.get_pr_diff(*number).await?;
            if as_json {
                print_json(&diff)?;
            } else {
                print!("{diff}");
            }
        }
        Command::PrFiles { number, repo } => {
            let files = open_repo(repo, &cli).await?.list_pr_files(*number).await?;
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
        Command::Comments { number, repo } => {
            let comments = open_repo(repo, &cli)
                .await?
                .list_issue_comments(*number)
                .await?;
            if as_json {
                print_json(&comments)?;
            } else {
                for c in comments {
                    println!("@{} ({}): {}", c.author.username, c.created_at, c.body);
                }
            }
        }
        Command::MergePr {
            number,
            repo,
            method,
            delete_branch,
        } => {
            open_repo(repo, &cli)
                .await?
                .merge_pull_request(
                    *number,
                    &MergePullRequest {
                        method: *method,
                        delete_branch: *delete_branch,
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
        Command::Api {
            path,
            repo,
            method,
            body,
        } => {
            let parsed_body = match body {
                Some(raw) => Some(serde_json::from_str::<serde_json::Value>(raw)?),
                None => None,
            };
            let resp = open_repo(repo, &cli)
                .await?
                .request_json(method, path, parsed_body.as_ref())
                .await?;
            print_json(&resp)?;
        }
        Command::WsStatus { path, remote } => {
            let ws = open_workspace_auto(path, remote.as_deref(), build_opts(&cli)).await?;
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
        Command::WsDiff {
            path,
            base,
            untracked,
            remote,
        } => {
            let ws = open_workspace_auto(path, remote.as_deref(), build_opts(&cli)).await?;
            let diff = ws.local_diff(base.as_deref(), *untracked)?;
            if as_json {
                print_json(&diff)?;
            } else {
                print!("{diff}");
            }
        }
        Command::CurrentPr { path, remote } => {
            let ws = open_workspace_auto(path, remote.as_deref(), build_opts(&cli)).await?;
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
        Command::PrFromLocal {
            title,
            body,
            path,
            base,
            head,
            draft,
            untracked,
            remote,
        } => {
            let ws = open_workspace_auto(path, remote.as_deref(), build_opts(&cli)).await?;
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
        Command::Mcp { repo } => {
            mcp::serve_stdio(
                repo.clone(),
                cli.token.clone(),
                cli.forge,
                cli.base_url.clone(),
            )
            .await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn cli_info_parses_and_executes_against_mock() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "githarbor",
                "full_name": "phil65/githarbor",
                "owner": {"login": "phil65"},
                "default_branch": "main",
                "stars_count": 10,
                "html_url": "https://github.com/phil65/githarbor"
            })))
            .mount(&server)
            .await;

        let cli = Cli::try_parse_from([
            "githarbor",
            "--json",
            "--base-url",
            &server.uri(),
            "info",
            "https://github.com/phil65/githarbor",
        ])
        .unwrap();
        run(cli).await.unwrap();
    }
}
