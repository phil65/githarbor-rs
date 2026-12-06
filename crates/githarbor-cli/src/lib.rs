pub mod mcp;

use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use githarbor::{
    ClientOptions, CreateLabel, CreateMilestone, CreatePrFromLocalDiff, DispatchWorkflow,
    DownloadOpts, ForgeKind, GetLatestReleaseOpts, IssueStateFilter, ListCommitsOpts,
    ListIssuesOpts, ListPullRequestsOpts, ListReleasesOpts, ListWorkflowRunsOpts, MergeMethod,
    MergePullRequest, PullRequestStateFilter, Repository, SearchCodeOpts, SearchIssuesOpts,
    open_auto, open_workspace_auto,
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

    /// Disable automatic token discovery from gh / glab / tea CLI config files.
    #[arg(long, global = true)]
    pub no_cli_credentials: bool,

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
    /// Search issues within a repository.
    SearchIssues {
        query: String,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long)]
        state: Option<IssueStateFilter>,
        #[arg(long = "label")]
        labels: Vec<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Search code within a repository.
    SearchCode {
        query: String,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
        #[arg(long)]
        path: Option<String>,
        #[arg(long = "ext")]
        extension: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Upload a local file as an asset on an existing release.
    UploadAsset {
        tag: String,
        file: PathBuf,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        content_type: Option<String>,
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
    /// List CI/CD workflow or pipeline runs.
    WorkflowRuns {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long)]
        workflow: Option<String>,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// List jobs for a CI/CD workflow or pipeline run.
    WorkflowJobs {
        run_id: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Print raw plain-text logs for a CI/CD job.
    JobLogs {
        job_id: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Trigger a manual CI/CD workflow dispatch / pipeline run.
    DispatchWorkflow {
        workflow_id: String,
        #[arg(long = "ref", default_value = "main")]
        git_ref: String,
        #[arg(long, default_value = ".")]
        repo: String,
        /// Key=value workflow inputs (repeatable).
        #[arg(long = "input")]
        inputs: Vec<String>,
    },
    /// Rerun a CI/CD workflow or pipeline run.
    RerunWorkflow {
        run_id: String,
        #[arg(long, default_value = ".")]
        repo: String,
        #[arg(long)]
        failed_only: bool,
    },
    /// Cancel an active CI/CD workflow or pipeline run.
    CancelWorkflow {
        run_id: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List repository labels.
    Labels {
        #[arg(default_value = ".")]
        repo: String,
    },
    /// Create a repository label.
    CreateLabel {
        name: String,
        color: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Delete a repository label by name.
    DeleteLabel {
        name: String,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List repository milestones.
    Milestones {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long, default_value = "open")]
        state: IssueStateFilter,
    },
    /// Create a repository milestone.
    CreateMilestone {
        title: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// List emoji reactions on an issue or pull / merge request.
    Reactions {
        /// Issue or pull/merge request number.
        number: u64,
        /// Target a pull / merge request instead of an issue (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Add an emoji reaction (e.g. +1, -1, heart, hooray, rocket, eyes) to an issue or PR.
    React {
        /// Issue or pull/merge request number.
        number: u64,
        /// Reaction content (`+1`, `-1`, `laugh`, `confused`, `heart`, `hooray`, `rocket`, `eyes`, ...).
        content: String,
        /// Target a pull / merge request instead of an issue (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Remove an emoji reaction (by emoji name or reaction ID) from an issue or PR.
    Unreact {
        /// Issue or pull/merge request number.
        number: u64,
        /// Reaction content (e.g. `+1`) or numeric reaction ID.
        reaction: String,
        /// Target a pull / merge request instead of an issue (required on GitLab).
        #[arg(long)]
        pr: bool,
        #[arg(long, default_value = ".")]
        repo: String,
    },
    /// Run the stdio MCP server.
    Mcp {
        /// Optional default repository URL or local checkout path.
        #[arg(long)]
        repo: Option<String>,
    },
}

fn build_opts(cli: &Cli) -> ClientOptions {
    let mut opts = ClientOptions::default().with_cli_credentials(!cli.no_cli_credentials);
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
        Command::SearchIssues {
            query,
            repo,
            state,
            labels,
            limit,
        } => {
            let issues = open_repo(repo, &cli)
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
            let hits = open_repo(repo, &cli)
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
            let asset = open_repo(repo, &cli)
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
            let prs = open_repo(repo, &cli)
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
        Command::WorkflowRuns {
            repo,
            workflow,
            branch,
            status,
            limit,
        } => {
            let r = open_repo(repo, &cli).await?;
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
        Command::WorkflowJobs { run_id, repo } => {
            let r = open_repo(repo, &cli).await?;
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
        Command::JobLogs { job_id, repo } => {
            let r = open_repo(repo, &cli).await?;
            let logs = r.get_job_logs(job_id).await?;
            if as_json {
                print_json(&serde_json::json!({ "job_id": job_id, "logs": logs }))?;
            } else {
                print!("{logs}");
            }
        }
        Command::DispatchWorkflow {
            workflow_id,
            git_ref,
            repo,
            inputs,
        } => {
            let r = open_repo(repo, &cli).await?;
            let mut map = BTreeMap::new();
            for kv in inputs {
                let Some((k, v)) = kv.split_once('=') else {
                    return Err(format!("invalid --input '{kv}', expected KEY=VALUE").into());
                };
                map.insert(k.to_string(), v.to_string());
            }
            r.dispatch_workflow(&DispatchWorkflow {
                workflow_id: workflow_id.clone(),
                git_ref: git_ref.clone(),
                inputs: map,
            })
            .await?;
            if as_json {
                print_json(&serde_json::json!({
                    "dispatched": true,
                    "workflow_id": workflow_id,
                    "ref": git_ref
                }))?;
            } else {
                println!("dispatched workflow '{workflow_id}' on '{git_ref}'");
            }
        }
        Command::RerunWorkflow {
            run_id,
            repo,
            failed_only,
        } => {
            let r = open_repo(repo, &cli).await?;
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
        Command::CancelWorkflow { run_id, repo } => {
            let r = open_repo(repo, &cli).await?;
            r.cancel_workflow_run(run_id).await?;
            if as_json {
                print_json(&serde_json::json!({ "canceled": true, "run_id": run_id }))?;
            } else {
                println!("canceled run {run_id}");
            }
        }
        Command::Labels { repo } => {
            let r = open_repo(repo, &cli).await?;
            let labels = r.list_labels().await?;
            if as_json {
                print_json(&labels)?;
            } else {
                for l in labels {
                    println!("{}  #{:<6}  {}", l.name, l.color, l.description);
                }
            }
        }
        Command::CreateLabel {
            name,
            color,
            description,
            repo,
        } => {
            let r = open_repo(repo, &cli).await?;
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
        Command::DeleteLabel { name, repo } => {
            let r = open_repo(repo, &cli).await?;
            r.delete_label(name).await?;
            if as_json {
                print_json(&serde_json::json!({ "deleted": true, "name": name }))?;
            } else {
                println!("deleted label '{name}'");
            }
        }
        Command::Milestones { repo, state } => {
            let r = open_repo(repo, &cli).await?;
            let milestones = r.list_milestones(*state).await?;
            if as_json {
                print_json(&milestones)?;
            } else {
                for m in milestones {
                    println!("#{}  [{}]  {}", m.number, m.state, m.title);
                }
            }
        }
        Command::CreateMilestone {
            title,
            description,
            repo,
        } => {
            let r = open_repo(repo, &cli).await?;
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
        Command::Reactions { number, pr, repo } => {
            let r = open_repo(repo, &cli).await?;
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
        Command::React {
            number,
            content,
            pr,
            repo,
        } => {
            let r = open_repo(repo, &cli).await?;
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
        Command::Unreact {
            number,
            reaction,
            pr,
            repo,
        } => {
            let r = open_repo(repo, &cli).await?;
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
        Command::Mcp { repo } => {
            mcp::serve_stdio(
                repo.clone(),
                cli.token.clone(),
                cli.forge,
                cli.base_url.clone(),
                !cli.no_cli_credentials,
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

    #[tokio::test]
    async fn cli_search_and_upload_asset_work_against_mock() {
        let server = MockServer::start().await;
        let upload_url = format!(
            "{}/uploads/repos/phil65/githarbor/releases/5/assets{{?name,label}}",
            server.uri()
        );

        Mock::given(method("GET"))
            .and(path("/search/issues"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "items": [{
                    "number": 7,
                    "title": "CLI issue hit",
                    "body": "",
                    "state": "open"
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/search/code"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "items": [{
                    "name": "lib.rs",
                    "path": "src/lib.rs",
                    "sha": "abc",
                    "text_matches": [{"fragment": "pub fn open"}]
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/releases/tags/v0.2.0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": 5,
                "upload_url": upload_url,
                "tag_name": "v0.2.0",
                "draft": false,
                "prerelease": false
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/uploads/repos/phil65/githarbor/releases/5/assets"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "name": "artifact.txt",
                "browser_download_url": "https://github.com/phil65/githarbor/releases/download/v0.2.0/artifact.txt",
                "size": 4,
                "download_count": 0
            })))
            .mount(&server)
            .await;

        let cli_issues = Cli::try_parse_from([
            "githarbor",
            "--no-cli-credentials",
            "--base-url",
            &server.uri(),
            "search-issues",
            "CLI",
            "--repo",
            "https://github.com/phil65/githarbor",
        ])
        .unwrap();
        run(cli_issues).await.unwrap();

        let cli_code = Cli::try_parse_from([
            "githarbor",
            "--base-url",
            &server.uri(),
            "search-code",
            "open",
            "--repo",
            "https://github.com/phil65/githarbor",
        ])
        .unwrap();
        run(cli_code).await.unwrap();

        let tmp = tempfile::tempdir().unwrap();
        let asset_file = tmp.path().join("artifact.txt");
        std::fs::write(&asset_file, b"test").unwrap();

        let cli_upload = Cli::try_parse_from([
            "githarbor",
            "--base-url",
            &server.uri(),
            "upload-asset",
            "v0.2.0",
            asset_file.to_str().unwrap(),
            "--repo",
            "https://github.com/phil65/githarbor",
        ])
        .unwrap();
        run(cli_upload).await.unwrap();
    }

    #[tokio::test]
    async fn cli_workflows_labels_and_milestones_work_against_mock() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/runs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "workflow_runs": [{
                    "id": 501,
                    "workflow_id": 10,
                    "name": "CI",
                    "status": "completed",
                    "conclusion": "failure",
                    "head_branch": "main"
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/runs/501/jobs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jobs": [{
                    "id": 9001,
                    "run_id": 501,
                    "name": "test",
                    "status": "completed",
                    "conclusion": "failure",
                    "steps": []
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/actions/jobs/9001/logs"))
            .respond_with(ResponseTemplate::new(200).set_body_string("test failed\n"))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/labels"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"name": "bug", "color": "d73a4a", "description": "Broken"}
            ])))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/milestones"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"number": 1, "title": "v0.3.0", "description": "", "state": "open"}
            ])))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/phil65/githarbor/issues/12/reactions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"id": 77, "content": "+1", "user": {"login": "phil65"}}
            ])))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/phil65/githarbor/issues/12/reactions"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "id": 88,
                "content": "rocket",
                "user": {"login": "phil65"}
            })))
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/repos/phil65/githarbor/issues/12/reactions/88"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let uri = server.uri();
        for args in [
            vec!["workflow-runs", "https://github.com/phil65/githarbor"],
            vec![
                "workflow-jobs",
                "501",
                "--repo",
                "https://github.com/phil65/githarbor",
            ],
            vec![
                "job-logs",
                "9001",
                "--repo",
                "https://github.com/phil65/githarbor",
            ],
            vec!["labels", "https://github.com/phil65/githarbor"],
            vec!["milestones", "https://github.com/phil65/githarbor"],
            vec![
                "reactions",
                "12",
                "--repo",
                "https://github.com/phil65/githarbor",
            ],
            vec![
                "react",
                "12",
                "rocket",
                "--pr",
                "--repo",
                "https://github.com/phil65/githarbor",
            ],
            vec![
                "unreact",
                "12",
                "88",
                "--pr",
                "--repo",
                "https://github.com/phil65/githarbor",
            ],
        ] {
            let mut full = vec![
                "githarbor",
                "--no-cli-credentials",
                "--json",
                "--base-url",
                &uri,
            ];
            full.extend(args);
            let cli = Cli::try_parse_from(full).unwrap();
            run(cli).await.unwrap();
        }
    }
}
