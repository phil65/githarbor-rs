//! Wire types of the TanStack Source REST API.
//!
//! The API is in beta and has no machine-readable schema, so every field that a method can do
//! without decodes to a default when it is missing or `null`. Times are milliseconds since 1970.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::http::encode_segment;
use crate::model::{
    Asset, Comment, Commit, CommitStats, CommitStatusState, FileEntry, FileKind, Issue, IssueState,
    Label, Milestone, PullRequest, PullRequestState, Reaction, Release, RepoInfo, StatusCheck,
    User, Visibility, Workflow, WorkflowArtifact, WorkflowJob, WorkflowRun, WorkflowStep,
};

/// Decode `null` like a missing field.
fn nullable<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Decode epoch milliseconds; anything else that is not an RFC 3339 text is `None`.
fn millis<'de, D>(deserializer: D) -> Result<Option<DateTime<Utc>>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Option::<Value>::deserialize(deserializer)? {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .and_then(DateTime::from_timestamp_millis),
        Some(Value::String(s)) => DateTime::parse_from_rfc3339(&s)
            .ok()
            .map(|dt| dt.with_timezone(&Utc)),
        _ => None,
    })
}

/// Decode who may read an issue or a pull request. A missing or unknown value is `None`, never
/// public.
fn visibility<'de, D>(deserializer: D) -> Result<Option<Visibility>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    Ok(match raw.as_ref().and_then(Value::as_str) {
        Some("public") => Some(Visibility::Public),
        Some("private") => Some(Visibility::Private),
        _ => None,
    })
}

/// Decode the title of an item's milestone, an object or `null`.
fn milestone_title<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    Ok(raw
        .as_ref()
        .and_then(|m| m.get("title"))
        .and_then(Value::as_str)
        .map(str::to_string))
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|v| !v.is_empty())
}

/// Web addresses of one repository.
#[derive(Debug, Clone, Copy)]
pub(super) struct Site<'a> {
    pub(super) web: &'a str,
    pub(super) owner: &'a str,
    pub(super) name: &'a str,
}

impl Site<'_> {
    pub(super) fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// Links name the owner with a leading `@`; API paths never do.
    pub(super) fn repo_url(&self) -> String {
        format!("{}/@{}/{}", self.web, self.owner, self.name)
    }

    pub(super) fn user(&self, login: &str) -> User {
        user(self.web, login)
    }

    fn is_own_repo(&self, full_name: &str) -> bool {
        full_name.eq_ignore_ascii_case(&self.full_name())
    }
}

pub(super) fn user(web: &str, login: &str) -> User {
    let is_bot = login.ends_with("[bot]");
    User {
        username: login.to_string(),
        name: None,
        email: None,
        avatar_url: Some(format!("{web}/avatars/{}", encode_segment(login))),
        bio: None,
        location: None,
        company: None,
        blog: None,
        // Bots have no profile page.
        url: (!is_bot).then(|| format!("{web}/@{login}")),
        is_admin: None,
        followers: None,
        following: None,
        public_repos: None,
        created_at: None,
    }
}

/// The author of a comment whose account is gone (`"author": null`).
fn ghost_user() -> User {
    User {
        avatar_url: None,
        url: None,
        ..user("", "ghost")
    }
}

/// The author of a comment when the forge did not say who the caller is.
pub(super) fn unknown_user() -> User {
    User {
        avatar_url: None,
        url: None,
        ..user("", "")
    }
}

/// A person who is known only by the name and email of a Git commit.
fn git_person(name: Option<String>, email: Option<String>) -> Option<User> {
    let name = non_empty(name);
    let email = non_empty(email);
    if name.is_none() && email.is_none() {
        return None;
    }
    Some(User {
        username: name.clone().or_else(|| email.clone()).unwrap_or_default(),
        name,
        email,
        avatar_url: None,
        url: None,
        ..user("", "")
    })
}

/// `{ items, next }`, the envelope of every paged list except releases.
#[derive(Deserialize)]
pub(super) struct Page<T> {
    #[serde(default = "Vec::new", alias = "releases")]
    pub(super) items: Vec<T>,
    #[serde(default)]
    pub(super) next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcRepo {
    pub(super) owner: String,
    pub(super) name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    pub(super) default_branch: Option<String>,
    #[serde(default)]
    clone_url: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    topics: Vec<String>,
    #[serde(default, deserialize_with = "nullable")]
    archived: bool,
    /// Set on a fork.
    #[serde(default)]
    parent: Option<Value>,
    #[serde(default, deserialize_with = "millis")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    pushed_at: Option<DateTime<Utc>>,
}

impl SrcRepo {
    pub(super) fn into_model(self, web: &str, forks: u64) -> RepoInfo {
        let site = Site {
            web,
            owner: &self.owner,
            name: &self.name,
        };
        let full_name = site.full_name();
        let html_url = self.html_url.unwrap_or_else(|| site.repo_url());
        let default_branch = self.default_branch.unwrap_or_default();
        RepoInfo {
            full_name,
            html_url,
            // A visibility that is not known to be public is never reported as public.
            private: self.visibility.as_deref() != Some("public"),
            description: non_empty(self.description),
            edit_base_uri: format!("edit/{default_branch}/"),
            default_branch,
            archived: self.archived,
            fork: self.parent.is_some(),
            stars: 0,
            forks,
            open_issues_count: 0,
            language: None,
            topics: self.topics,
            license: None,
            clone_url: self.clone_url,
            created_at: self.created_at,
            updated_at: None,
            pushed_at: self.pushed_at,
            owner: self.owner,
            name: self.name,
        }
    }
}

/// A row of `GET /search/repos`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcFoundRepo {
    pub(super) owner: String,
    pub(super) name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) fork_count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcOrg {
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    website: Option<String>,
    #[serde(default)]
    public_email: Option<String>,
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
}

impl SrcOrg {
    pub(super) fn into_model(self, web: &str) -> User {
        let base = user(web, &self.name);
        User {
            name: non_empty(self.display_name),
            email: non_empty(self.public_email),
            avatar_url: non_empty(self.avatar_url).or(base.avatar_url),
            bio: non_empty(self.description),
            location: non_empty(self.location),
            blog: non_empty(self.website),
            url: non_empty(self.html_url).or(base.url),
            ..user(web, &self.name)
        }
    }
}

#[derive(Deserialize)]
pub(super) struct SrcBranchRule {
    #[serde(default)]
    pub(super) pattern: String,
}

/// One step of a branch rule's glob.
#[derive(Clone, Copy, PartialEq)]
enum Glob {
    Char(char),
    /// `?`: one character but `/`.
    One,
    /// `*`: any characters but `/`.
    Star,
    /// `**`: any characters.
    Any,
    /// `**/` at the start of a segment: no segment, or any number of them. The two steps behind
    /// it, [`Glob::Any`] and `/`, are the segments.
    Dirs,
}

/// Whether a branch rule's glob covers `branch`, by the rules of the forge (`src/glob.ts` of its
/// CI package, as the `src` CLI bundles it). All steps that can be reached are followed at once,
/// so the time is linear in pattern times name, however many wildcards a rule has.
pub(super) fn rule_matches(pattern: &str, branch: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    // The forge refuses such a rule.
    if chars.is_empty() || chars.len() > 256 || pattern.contains("***") {
        return false;
    }
    let mut steps = Vec::with_capacity(chars.len() + 2);
    let mut at = 0;
    while at < chars.len() {
        match chars[at] {
            '*' if chars.get(at + 1) == Some(&'*') => {
                if (at == 0 || chars[at - 1] == '/') && chars.get(at + 2) == Some(&'/') {
                    steps.extend([Glob::Dirs, Glob::Any, Glob::Char('/')]);
                    at += 3;
                } else {
                    steps.push(Glob::Any);
                    at += 2;
                }
                continue;
            }
            '*' => steps.push(Glob::Star),
            '?' => steps.push(Glob::One),
            c => steps.push(Glob::Char(c)),
        }
        at += 1;
    }
    // `live[n]`: the name so far can be matched by the first `n` steps.
    let follow_empty = |live: &mut [bool]| {
        for (n, step) in steps.iter().enumerate() {
            if live[n] && matches!(step, Glob::Star | Glob::Any | Glob::Dirs) {
                live[n + 1] = true;
                if *step == Glob::Dirs {
                    live[n + 3] = true;
                }
            }
        }
    };
    let mut live = vec![false; steps.len() + 1];
    live[0] = true;
    follow_empty(&mut live);
    for c in branch.chars() {
        let mut next = vec![false; steps.len() + 1];
        for (n, step) in steps.iter().enumerate().filter(|(n, _)| live[*n]) {
            match step {
                Glob::Char(wanted) => next[n + 1] |= *wanted == c,
                Glob::One => next[n + 1] |= c != '/',
                Glob::Star => next[n] |= c != '/',
                Glob::Any => next[n] = true,
                Glob::Dirs => {}
            }
        }
        follow_empty(&mut next);
        live = next;
    }
    live[steps.len()]
}

/// A ref of the Git server: its full name and the commit it points at.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct GitRef {
    pub(super) name: String,
    pub(super) sha: String,
}

/// Parse a `git-upload-pack` ref advertisement (protocol v0, what a plain GET answers) and keep the
/// refs below `prefix`. An annotated tag comes as its tag object followed by the peeled commit
/// (`<ref>^{}`), which wins. `None` when the bytes are not a complete advertisement.
pub(super) fn parse_ref_advertisement(raw: &[u8], prefix: &str) -> Option<Vec<GitRef>> {
    let mut refs: Vec<GitRef> = Vec::new();
    let mut rest = raw;
    let mut flushes = 0;
    while !rest.is_empty() {
        let len = usize::from_str_radix(std::str::from_utf8(rest.get(..4)?).ok()?, 16).ok()?;
        if len == 0 {
            flushes += 1;
            rest = &rest[4..];
            continue;
        }
        let line = rest.get(4..len)?;
        rest = &rest[len..];
        // The capabilities follow the first ref after a NUL.
        let line = line.split(|b| *b == 0).next().unwrap_or(line);
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let Some((sha, name)) = line.trim_end().split_once(' ') else {
            continue;
        };
        let Some(short) = name.strip_prefix(prefix) else {
            continue;
        };
        if let Some(peeled) = short.strip_suffix("^{}") {
            if let Some(tag) = refs.last_mut().filter(|r| r.name == peeled) {
                tag.sha = sha.to_string();
            }
            continue;
        }
        refs.push(GitRef {
            name: short.to_string(),
            sha: sha.to_string(),
        });
    }
    // One flush closes the service line, a second one the ref list.
    (flushes >= 2).then_some(refs)
}

#[derive(Deserialize)]
pub(super) struct SrcGitPerson {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    /// Seconds since 1970, unlike every other time of the API.
    #[serde(default)]
    timestamp: Option<i64>,
}

#[derive(Deserialize)]
pub(super) struct SrcCommitFile {
    path: String,
    #[serde(default, deserialize_with = "nullable")]
    additions: u64,
    #[serde(default, deserialize_with = "nullable")]
    deletions: u64,
}

#[derive(Deserialize)]
pub(super) struct SrcCommit {
    pub(super) sha: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    author: Option<SrcGitPerson>,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) parents: Vec<String>,
    /// Only `GET /commits/{sha}` has it.
    #[serde(default)]
    files: Option<Vec<SrcCommitFile>>,
}

impl SrcCommit {
    pub(super) fn authored_at(&self) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(self.author.as_ref()?.timestamp?, 0)
    }

    /// Whether the author's name or email contains `needle` (lower case).
    pub(super) fn is_by(&self, needle: &str) -> bool {
        self.author.as_ref().is_some_and(|a| {
            [&a.name, &a.email]
                .into_iter()
                .flatten()
                .any(|v| v.to_lowercase().contains(needle))
        })
    }

    pub(super) fn into_model(self, site: Site<'_>) -> Commit {
        let created_at = self.authored_at();
        let stats = self.files.as_ref().map(|files| {
            let additions = files.iter().map(|f| f.additions).sum();
            let deletions = files.iter().map(|f| f.deletions).sum();
            CommitStats {
                additions,
                deletions,
                total: additions + deletions,
            }
        });
        Commit {
            url: Some(format!("{}/commit/{}", site.repo_url(), self.sha)),
            sha: self.sha,
            message: self.message.or(self.title).unwrap_or_default(),
            author: self.author.and_then(|a| git_person(a.name, a.email)),
            committer: None,
            created_at,
            parents: self.parents,
            verified: false,
            stats,
            files_changed: self
                .files
                .unwrap_or_default()
                .into_iter()
                .map(|f| f.path)
                .collect(),
        }
    }
}

/// `GET /search/commits` and `GET /search/code` answer in the shape of GitHub's search API.
#[derive(Deserialize)]
pub(super) struct SrcSearchPage<T> {
    #[serde(default = "Vec::new")]
    pub(super) items: Vec<T>,
    #[serde(default)]
    pub(super) total_count: Option<usize>,
}

#[derive(Deserialize)]
struct SrcFoundPerson {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default, deserialize_with = "millis")]
    date: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct SrcFoundCommitText {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    author: Option<SrcFoundPerson>,
    #[serde(default)]
    committer: Option<SrcFoundPerson>,
}

#[derive(Deserialize)]
struct SrcSha {
    sha: String,
}

/// The repository of a search result.
#[derive(Deserialize)]
pub(super) struct SrcFoundIn {
    full_name: String,
}

impl SrcFoundIn {
    pub(super) fn is(&self, site: Site<'_>) -> bool {
        self.full_name.eq_ignore_ascii_case(&site.full_name())
    }
}

#[derive(Deserialize)]
pub(super) struct SrcFoundCommit {
    #[serde(default)]
    pub(super) repository: Option<SrcFoundIn>,
    sha: String,
    #[serde(default)]
    html_url: Option<String>,
    commit: SrcFoundCommitText,
    #[serde(default = "Vec::new")]
    parents: Vec<SrcSha>,
}

impl SrcFoundCommit {
    pub(super) fn into_model(self, site: Site<'_>) -> Commit {
        Commit {
            url: self
                .html_url
                .or_else(|| Some(format!("{}/commit/{}", site.repo_url(), self.sha))),
            sha: self.sha,
            message: self.commit.message.unwrap_or_default(),
            created_at: self.commit.author.as_ref().and_then(|a| a.date),
            author: self.commit.author.and_then(|a| git_person(a.name, a.email)),
            committer: self
                .commit
                .committer
                .and_then(|a| git_person(a.name, a.email)),
            parents: self.parents.into_iter().map(|p| p.sha).collect(),
            verified: false,
            stats: None,
            files_changed: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct SrcTextMatch {
    #[serde(default)]
    pub(super) fragment: Option<String>,
    #[serde(default)]
    pub(super) line: Option<u64>,
    #[serde(default)]
    pub(super) html_url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct SrcFoundFile {
    #[serde(default)]
    pub(super) repository: Option<SrcFoundIn>,
    pub(super) path: String,
    #[serde(default)]
    pub(super) sha: Option<String>,
    #[serde(default)]
    pub(super) html_url: Option<String>,
    #[serde(default = "Vec::new")]
    pub(super) text_matches: Vec<SrcTextMatch>,
}

#[derive(Deserialize)]
pub(super) struct SrcEntry {
    name: String,
    path: String,
    #[serde(default, rename = "type")]
    kind: String,
}

impl SrcEntry {
    pub(super) fn into_model(self) -> FileEntry {
        FileEntry {
            kind: match self.kind.as_str() {
                "dir" | "tree" => FileKind::Dir,
                "symlink" => FileKind::Symlink,
                "submodule" | "commit" => FileKind::Submodule,
                _ => FileKind::File,
            },
            name: self.name,
            path: self.path,
            sha: None,
            size: None,
            download_url: None,
        }
    }
}

/// `GET /contents/{path}`: a file (`content`, `size`) or a folder (`entries`).
#[derive(Deserialize)]
pub(super) struct SrcContents {
    /// The commit the path was read at, not a blob id.
    pub(super) sha: String,
    #[serde(default)]
    pub(super) size: Option<u64>,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) binary: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) truncated: bool,
    #[serde(default)]
    pub(super) content: Option<String>,
    #[serde(default)]
    pub(super) entries: Option<Vec<SrcEntry>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum SrcPerson {
    Login(String),
    Person { username: String },
}

impl SrcPerson {
    fn into_login(self) -> String {
        match self {
            Self::Login(login) | Self::Person { username: login } => login,
        }
    }
}

fn label(name: String) -> Label {
    Label {
        name,
        color: String::new(),
        description: String::new(),
        url: None,
    }
}

#[derive(Deserialize)]
pub(super) struct SrcLabel {
    pub(super) name: String,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

impl SrcLabel {
    pub(super) fn into_model(self) -> Label {
        Label {
            name: self.name,
            color: self.color.unwrap_or_default(),
            description: self.description.unwrap_or_default(),
            url: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcMilestone {
    number: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) title: String,
    #[serde(default)]
    pub(super) description: Option<String>,
    /// A day, `YYYY-MM-DD`.
    #[serde(default)]
    pub(super) due_on: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    progress: Option<SrcProgress>,
    #[serde(default)]
    html_url: Option<String>,
}

/// The planned issues of a milestone that the caller can read.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SrcProgress {
    #[serde(default)]
    closed_issues: Option<u64>,
    #[serde(default)]
    total_issues: Option<u64>,
}

impl SrcMilestone {
    pub(super) fn into_model(self, site: Site<'_>) -> Milestone {
        let (closed, total) = self
            .progress
            .map_or((None, None), |p| (p.closed_issues, p.total_issues));
        Milestone {
            url: self
                .html_url
                .or_else(|| Some(format!("{}/milestones/{}", site.repo_url(), self.number))),
            number: self.number,
            title: self.title,
            description: self.description.unwrap_or_default(),
            state: non_empty(self.state).unwrap_or_else(|| "open".to_string()),
            open_issues: total
                .zip(closed)
                .map(|(all, done)| all.saturating_sub(done)),
            closed_issues: closed,
            due_on: self
                .due_on
                .and_then(|day| NaiveDate::parse_from_str(&day, "%Y-%m-%d").ok())
                .map(|day| day.and_time(NaiveTime::MIN).and_utc()),
        }
    }
}

/// An issue (or a pull request read through the issue routes), as a list row or in detail.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcIssue {
    pub(super) number: u64,
    /// `issue` or `pull`; only in the detail.
    #[serde(default)]
    kind: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    title: String,
    #[serde(default, deserialize_with = "visibility")]
    visibility: Option<Visibility>,
    /// Only in the detail.
    #[serde(default)]
    body: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    state: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) labels: Vec<String>,
    #[serde(default = "Vec::new", deserialize_with = "nullable")]
    assignees: Vec<SrcPerson>,
    #[serde(default, deserialize_with = "milestone_title")]
    milestone: Option<String>,
    /// Only in list rows.
    #[serde(default, deserialize_with = "nullable")]
    pub(super) comments: u64,
    #[serde(default, deserialize_with = "millis")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    pub(super) updated_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    pub(super) closed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    html_url: Option<String>,
    /// Comments and events, 100 a page, oldest first; only in the detail.
    #[serde(default = "Vec::new", deserialize_with = "nullable")]
    pub(super) timeline: Vec<SrcTimelineEntry>,
    #[serde(default)]
    pub(super) next: Option<String>,
}

impl SrcIssue {
    /// The detail has no count; list rows count the same entries.
    pub(super) fn count_comments(&mut self) {
        self.comments = self.timeline.iter().filter(|e| e.id.is_some()).count() as u64;
    }

    pub(super) fn into_model(self, site: Site<'_>) -> Issue {
        let route = if self.kind.as_deref() == Some("pull") {
            "pull"
        } else {
            "issues"
        };
        Issue {
            visibility: self.visibility,
            url: self
                .html_url
                .or_else(|| Some(format!("{}/{route}/{}", site.repo_url(), self.number))),
            number: self.number,
            title: self.title,
            body: self.body.unwrap_or_default(),
            state: if self.state == "open" {
                IssueState::Open
            } else {
                IssueState::Closed
            },
            author: non_empty(self.author).map(|a| site.user(&a)),
            assignees: self
                .assignees
                .into_iter()
                .map(|a| site.user(&a.into_login()))
                .collect(),
            labels: self.labels.into_iter().map(label).collect(),
            milestone: non_empty(self.milestone),
            comments_count: self.comments,
            created_at: self.created_at,
            updated_at: self.updated_at,
            closed_at: self.closed_at,
        }
    }
}

/// A comment, a review or a line comment (`id` set), or an event such as `labeled`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcTimelineEntry {
    #[serde(default)]
    pub(super) id: Option<u64>,
    #[serde(default)]
    comment: Option<String>,
    #[serde(default)]
    author: Option<String>,
    /// `visible`, `screening`, `quarantined` or `hidden`.
    #[serde(default)]
    moderation: Option<String>,
    #[serde(default, deserialize_with = "millis")]
    at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    updated_at: Option<DateTime<Utc>>,
    /// The verdict of a review.
    #[serde(default)]
    review: Option<String>,
    /// Set on a line comment.
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    reply_to: Option<u64>,
}

impl SrcTimelineEntry {
    /// A text of the conversation: not an event, not a line comment (those are review threads),
    /// not the empty body of a bare verdict and not the placeholder of a held comment.
    pub(super) fn is_conversation(&self) -> bool {
        let is_empty = self.comment.as_deref().is_none_or(str::is_empty);
        let is_held = self.moderation.as_deref().is_some_and(|m| m != "visible");
        self.id.is_some()
            && self.path.is_none()
            && !(is_empty && (self.review.is_some() || is_held))
    }

    /// The forge shows that there is a comment, but not its text.
    pub(super) fn is_withheld(&self) -> bool {
        self.comment.is_none()
    }

    /// Map to a comment below `page`, the web page of its item. `None` for an event.
    pub(super) fn into_comment(self, site: Site<'_>, page: &str) -> Option<Comment> {
        let id = self.id?;
        let created_at = self.at.unwrap_or_default();
        Some(Comment {
            id: id.to_string(),
            body: self.comment.unwrap_or_default(),
            author: non_empty(self.author).map_or_else(ghost_user, |a| site.user(&a)),
            created_at,
            updated_at: self.updated_at.filter(|at| *at > created_at),
            reply_to: self.reply_to.map(|r| r.to_string()),
            url: Some(format!("{page}#comment-{id}")),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcThread {
    pub(super) id: u64,
    #[serde(default)]
    pub(super) path: Option<String>,
    #[serde(default)]
    pub(super) line: Option<u64>,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) outdated: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) resolved: bool,
    #[serde(default = "Vec::new", deserialize_with = "nullable")]
    pub(super) comments: Vec<SrcTimelineEntry>,
}

/// The answer to a new comment or review.
#[derive(Deserialize)]
pub(super) struct SrcCreatedComment {
    pub(super) id: u64,
}

/// The answer to a new issue or pull request.
#[derive(Deserialize)]
pub(super) struct SrcCreatedItem {
    pub(super) number: u64,
    #[serde(default)]
    pub(super) visibility: Value,
}

/// One emoji of `GET .../reactions`; `users` names at most 100 of `count` people.
#[derive(Deserialize)]
pub(super) struct SrcReaction {
    content: String,
    #[serde(default, deserialize_with = "nullable")]
    count: usize,
    #[serde(default, deserialize_with = "nullable")]
    users: Vec<String>,
}

impl SrcReaction {
    pub(super) fn into_models(self, site: Site<'_>) -> Vec<Reaction> {
        let count = self.count.max(self.users.len());
        let mut users = self.users.into_iter();
        (0..count)
            .map(|_| Reaction {
                id: None,
                content: self.content.clone(),
                user: users.next().map(|u| site.user(&u)),
                created_at: None,
            })
            .collect()
    }
}

/// A pull request, as a list row or in detail (`body`, `headRepo`, merge facts).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcPull {
    pub(super) number: u64,
    #[serde(default, deserialize_with = "nullable")]
    title: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) state: String,
    /// `private` on a pull request only the writers (and its author) can read.
    #[serde(default, deserialize_with = "visibility")]
    visibility: Option<Visibility>,
    #[serde(default, deserialize_with = "nullable")]
    draft: bool,
    #[serde(default)]
    author: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    labels: Vec<String>,
    #[serde(default = "Vec::new", deserialize_with = "nullable")]
    assignees: Vec<SrcPerson>,
    #[serde(default)]
    base: Option<String>,
    /// The head branch, `owner:branch` for a fork, or `refs/pull/{n}/head` when a pull request
    /// synced from GitHub has its branch there. `null` when the head is hidden.
    #[serde(default)]
    pub(super) head: Option<String>,
    /// GitHub's name of the head: `owner:branch` for a fork, else the branch.
    #[serde(default)]
    github_head_label: Option<String>,
    /// Only in the detail. It names this repository, not the fork, for a head on GitHub.
    #[serde(default)]
    head_repo: Option<String>,
    #[serde(default)]
    pub(super) head_sha: Option<String>,
    #[serde(default)]
    merged_by: Option<String>,
    #[serde(default)]
    mergeable: Option<bool>,
    #[serde(default)]
    changed_files: Option<u64>,
    #[serde(default, deserialize_with = "millis")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    updated_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    merged_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    closed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    html_url: Option<String>,
}

/// Where a pull request's commits come from.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Head {
    pub(super) branch: String,
    pub(super) repo: Option<String>,
    pub(super) from_fork: Option<bool>,
}

impl SrcPull {
    pub(super) fn source(&self, site: Site<'_>) -> Head {
        let Some(head) = self.head.as_deref().filter(|h| !h.is_empty()) else {
            // The forge hides a head whose fork became private.
            return Head {
                branch: String::new(),
                repo: None,
                from_fork: Some(true),
            };
        };
        let head_repo = self.head_repo.as_deref().filter(|r| !r.is_empty());
        let other_repo = head_repo.filter(|r| !site.is_own_repo(r));
        if head.starts_with("refs/pull/") {
            // The branch lives on GitHub. Its label is the only witness of a fork, and nothing
            // names the fork's repository: `headRepo` is this one.
            return match self.github_head_label.as_deref() {
                Some(l) if !l.is_empty() => Head {
                    branch: l.split_once(':').map_or(l, |(_, b)| b).to_string(),
                    repo: None,
                    from_fork: l.contains(':').then_some(true),
                },
                _ => Head {
                    branch: head.to_string(),
                    repo: None,
                    from_fork: None,
                },
            };
        }
        let head = head.strip_prefix("refs/heads/").unwrap_or(head);
        // A branch name cannot hold a colon, so it can only follow the fork's owner.
        if let Some((_, branch)) = head.split_once(':') {
            return Head {
                branch: branch.to_string(),
                repo: other_repo.map(str::to_string),
                from_fork: Some(true),
            };
        }
        let (repo, from_fork) = match (head_repo, other_repo) {
            (_, Some(other)) => (Some(other.to_string()), Some(true)),
            (Some(_), None) => (Some(site.full_name()), Some(false)),
            // A list row has no `headRepo`. A public one with a bare branch is from here; the
            // branch of a private one lives in the repository's private companion.
            (None, None) if self.visibility == Some(Visibility::Public) => {
                (Some(site.full_name()), Some(false))
            }
            (None, None) => (None, None),
        };
        Head {
            branch: head.to_string(),
            repo,
            from_fork,
        }
    }

    pub(super) fn into_model(self, site: Site<'_>) -> PullRequest {
        let source = self.source(site);
        let state = match self.state.as_str() {
            "open" => PullRequestState::Open,
            "merged" => PullRequestState::Merged,
            _ => PullRequestState::Closed,
        };
        PullRequest {
            visibility: self.visibility,
            url: self
                .html_url
                .or_else(|| Some(format!("{}/pull/{}", site.repo_url(), self.number))),
            number: self.number,
            title: self.title,
            body: self.body.unwrap_or_default(),
            state,
            draft: self.draft,
            source_branch: source.branch,
            target_branch: self.base.unwrap_or_default(),
            head_sha: non_empty(self.head_sha),
            head_repo: source.repo,
            from_fork: source.from_fork,
            author: non_empty(self.author).map(|a| site.user(&a)),
            assignees: self
                .assignees
                .into_iter()
                .map(|a| site.user(&a.into_login()))
                .collect(),
            labels: self.labels.into_iter().map(label).collect(),
            merged_by: non_empty(self.merged_by).map(|a| site.user(&a)),
            // The stored fact stays `true` after a merge, where it means nothing.
            mergeable: self.mergeable.filter(|_| state == PullRequestState::Open),
            commits_count: None,
            review_comments_count: None,
            // Only the sum of both is known (`changedLines`).
            additions: None,
            deletions: None,
            changed_files: self.changed_files,
            created_at: self.created_at,
            updated_at: self.updated_at,
            merged_at: self.merged_at,
            closed_at: self.closed_at.or(self.merged_at),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcPullFile {
    pub(super) path: String,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) status: String,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) additions: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) deletions: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) truncated: bool,
}

/// `GET /pulls/{n}/files` and `/diff`. The data is `null`, not empty, when it is unavailable.
#[derive(Deserialize, Default)]
pub(super) struct SrcPullDetails {
    #[serde(default, rename = "headSha")]
    pub(super) head_sha: Option<String>,
    #[serde(default)]
    unavailable: Option<Value>,
    #[serde(default, rename = "tooLarge")]
    too_large: Option<Value>,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) truncated: bool,
    #[serde(default)]
    pub(super) files: Option<Vec<SrcPullFile>>,
    #[serde(default)]
    pub(super) patch: Option<String>,
}

impl SrcPullDetails {
    /// Why the comparison has no data, in the forge's words.
    pub(super) fn refusal(&self) -> String {
        [&self.too_large, &self.unavailable]
            .into_iter()
            .flatten()
            .find_map(|reason| match reason {
                Value::Null | Value::Bool(_) => None,
                Value::String(text) => Some(text.clone()),
                other => Some(other.to_string()),
            })
            .unwrap_or_else(|| "the forge has no comparison of its commits".to_string())
    }
}

/// The hunks of each file of a unified diff, by path (the old path of a deleted file).
pub(super) fn split_patch(patch: &str) -> Vec<(String, String)> {
    let mut sections: Vec<(String, String)> = Vec::new();
    let (mut old, mut hunks): (Option<String>, Option<String>) = (None, None);
    let mut path: Option<String> = None;
    let mut flush = |path: &mut Option<String>, hunks: &mut Option<String>| {
        if let (Some(p), Some(h)) = (path.take(), hunks.take()) {
            sections.push((p, h));
        }
    };
    for line in patch.split_inclusive('\n') {
        // Every line of a hunk has a prefix, so this can only be a new file.
        if line.starts_with("diff --git ") {
            flush(&mut path, &mut hunks);
            old = None;
            continue;
        }
        if let Some(body) = hunks.as_mut() {
            body.push_str(line);
        } else if line.starts_with("@@") {
            hunks = Some(line.to_string());
        } else if let Some(name) = line.strip_prefix("--- a/") {
            old = Some(name.trim_end_matches(['\r', '\n', '\t']).to_string());
        } else if let Some(name) = line.strip_prefix("+++ b/") {
            path = Some(name.trim_end_matches(['\r', '\n', '\t']).to_string());
        } else if line.starts_with("+++ /dev/null") {
            path = old.take();
        }
    }
    flush(&mut path, &mut hunks);
    sections
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcCheckRun {
    #[serde(default, deserialize_with = "nullable")]
    name: String,
    #[serde(default, deserialize_with = "nullable")]
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    /// A job of this forge; empty for a check synced from GitHub.
    #[serde(default)]
    job_id: Option<String>,
    /// The page of a check synced from GitHub.
    #[serde(default)]
    url: Option<String>,
    /// A later run replaced this one.
    #[serde(default, deserialize_with = "nullable")]
    pub(super) superseded: bool,
    #[serde(default, deserialize_with = "millis")]
    started_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    completed_at: Option<DateTime<Utc>>,
}

/// The state of a check or a CI run. A conclusion this crate does not know is `Unknown`, so it can
/// never turn a commit green.
fn check_state(status: &str, conclusion: Option<&str>) -> CommitStatusState {
    match (status, conclusion) {
        ("cancelled", _) => CommitStatusState::Error,
        ("completed", Some("success" | "neutral" | "skipped")) => CommitStatusState::Success,
        ("completed", Some("failure" | "timed_out" | "action_required" | "startup_failure")) => {
            CommitStatusState::Failure
        }
        ("completed", Some("error" | "cancelled" | "stale")) => CommitStatusState::Error,
        ("completed", _) => CommitStatusState::Unknown,
        _ => CommitStatusState::Pending,
    }
}

impl SrcCheckRun {
    pub(super) fn into_model(self, site: Site<'_>) -> StatusCheck {
        let state = check_state(&self.status, self.conclusion.as_deref());
        let summary = self
            .summary
            .as_deref()
            .and_then(|s| s.lines().find(|l| !l.trim().is_empty()))
            .map(|l| l.trim_start_matches(['#', ' ']).trim().to_string());
        StatusCheck {
            context: self.name,
            state,
            description: summary
                .filter(|s| !s.is_empty())
                .or(self.conclusion)
                .or_else(|| non_empty(Some(self.status))),
            target_url: non_empty(self.url).or_else(|| {
                non_empty(self.job_id).map(|id| format!("{}/jobs/{id}", site.repo_url()))
            }),
            created_at: self.started_at,
            updated_at: self.completed_at,
        }
    }
}

/// One run of one workflow on one commit.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcRun {
    pub(super) id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) workflow: String,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) event: String,
    #[serde(default, rename = "ref")]
    git_ref: Option<String>,
    #[serde(default)]
    pub(super) head_sha: Option<String>,
    #[serde(default)]
    pub(super) pull_number: Option<u64>,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) status: String,
    #[serde(default)]
    pub(super) conclusion: Option<String>,
    /// Why a run that failed with no jobs never started.
    #[serde(default)]
    plan_errors: Option<Vec<String>>,
    #[serde(default, deserialize_with = "millis")]
    pub(super) created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    updated_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    finished_at: Option<DateTime<Utc>>,
    #[serde(default)]
    html_url: Option<String>,
    /// Only in the detail.
    #[serde(default = "Vec::new", deserialize_with = "nullable")]
    pub(super) jobs: Vec<SrcJob>,
}

impl SrcRun {
    pub(super) fn url(&self, site: Site<'_>) -> String {
        self.html_url
            .clone()
            .unwrap_or_else(|| format!("{}/ci/{}", site.repo_url(), self.id))
    }

    pub(super) fn state(&self) -> CommitStatusState {
        check_state(&self.status, self.conclusion.as_deref())
    }

    /// The run as one check of its commit, for what its check runs do not show.
    pub(super) fn into_check(self, site: Site<'_>) -> StatusCheck {
        let url = self.url(site);
        StatusCheck {
            state: self.state(),
            description: self
                .plan_errors
                .filter(|e| !e.is_empty())
                .map(|e| e.join("; "))
                .or(self.conclusion)
                .or(Some(self.status)),
            context: self.workflow,
            target_url: Some(url),
            created_at: self.created_at,
            updated_at: self.finished_at.or(self.updated_at),
        }
    }

    pub(super) fn into_model(self, site: Site<'_>) -> WorkflowRun {
        let url = self.url(site);
        WorkflowRun {
            id: self.id,
            workflow_id: self.workflow.clone(),
            name: self.workflow,
            status: self.status,
            conclusion: self.conclusion,
            branch: self.git_ref.map(|r| {
                r.strip_prefix("refs/heads/")
                    .or_else(|| r.strip_prefix("refs/tags/"))
                    .unwrap_or(&r)
                    .to_string()
            }),
            commit_sha: self.head_sha,
            run_number: None,
            url: Some(url),
            logs_url: None,
            created_at: self.created_at,
            updated_at: self.updated_at.or(self.finished_at),
            started_at: None,
            completed_at: self.finished_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcJob {
    /// The job's name with its matrix cell, such as `test (shard: 1)`. It addresses the job.
    pub(super) key: String,
    #[serde(default, deserialize_with = "nullable")]
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default, deserialize_with = "millis")]
    started_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    finished_at: Option<DateTime<Utc>>,
}

/// The job of `run_id` with `key`, in one text: the log route needs both.
pub(super) fn job_id(run_id: &str, key: &str) -> String {
    format!("{run_id}/{key}")
}

impl SrcJob {
    pub(super) fn into_model(
        self,
        run_id: &str,
        run_url: &str,
        steps: Vec<WorkflowStep>,
    ) -> WorkflowJob {
        WorkflowJob {
            id: job_id(run_id, &self.key),
            run_id: run_id.to_string(),
            url: Some(format!("{run_url}?job={}", encode_segment(&self.key))),
            name: self.key,
            status: self.status,
            conclusion: self.conclusion,
            runner_name: None,
            started_at: self.started_at,
            completed_at: self.finished_at,
            steps,
        }
    }
}

/// `GET /ci/runs/{id}/timing`, the only JSON route that names the steps of a job.
#[derive(Deserialize)]
pub(super) struct SrcTiming {
    #[serde(default = "Vec::new", deserialize_with = "nullable")]
    pub(super) jobs: Vec<SrcJobTiming>,
}

#[derive(Deserialize)]
pub(super) struct SrcJobTiming {
    pub(super) key: String,
    #[serde(default = "Vec::new", deserialize_with = "nullable")]
    spans: Vec<SrcSpan>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SrcSpan {
    #[serde(default, deserialize_with = "nullable")]
    name: String,
    /// `step`, or `wait` and `forge` for the work around the steps.
    #[serde(default, deserialize_with = "nullable")]
    kind: String,
    #[serde(default)]
    duration_ms: Option<f64>,
    #[serde(default)]
    conclusion: Option<String>,
}

impl SrcJobTiming {
    pub(super) fn into_steps(self) -> Vec<WorkflowStep> {
        self.spans
            .into_iter()
            .filter(|s| s.kind == "step")
            .zip(1..)
            .map(|(s, number)| WorkflowStep {
                name: s.name,
                status: if s.duration_ms.is_some() {
                    "completed"
                } else {
                    "running"
                }
                .to_string(),
                conclusion: s.conclusion,
                number: Some(number),
                started_at: None,
                completed_at: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub(super) struct SrcWorkflow {
    pub(super) name: String,
    #[serde(default, deserialize_with = "nullable")]
    file: String,
    #[serde(default, deserialize_with = "nullable")]
    state: String,
}

impl SrcWorkflow {
    pub(super) fn into_model(self, site: Site<'_>) -> Workflow {
        Workflow {
            id: self.name.clone(),
            badge_url: Some(format!(
                "{}/ci/badge.svg?workflow={}",
                site.repo_url(),
                encode_segment(&self.name)
            )),
            name: self.name,
            path: self.file,
            state: self.state,
            created_at: None,
            updated_at: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcCiArtifact {
    id: String,
    #[serde(default, deserialize_with = "nullable")]
    name: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default, deserialize_with = "millis")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    download_url: Option<String>,
}

impl SrcCiArtifact {
    pub(super) fn into_model(self) -> WorkflowArtifact {
        WorkflowArtifact {
            id: self.id,
            name: self.name,
            size_in_bytes: self.size,
            expired: false,
            download_url: self.download_url,
            created_at: self.created_at,
            expires_at: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcReleaseFile {
    name: String,
    #[serde(default, deserialize_with = "nullable")]
    size: u64,
    #[serde(default)]
    content_type: Option<String>,
    #[serde(default, deserialize_with = "millis")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    url: Option<String>,
}

impl SrcReleaseFile {
    pub(super) fn into_model(self, site: Site<'_>, tag: &str) -> Asset {
        Asset {
            url: self.url.unwrap_or_else(|| {
                format!(
                    "{}/releases/download/{}/{}",
                    site.repo_url(),
                    encode_segment(tag),
                    encode_segment(&self.name)
                )
            }),
            name: self.name,
            size: self.size,
            download_count: 0,
            content_type: self.content_type,
            created_at: self.created_at,
            updated_at: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SrcRelease {
    pub(super) tag: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) draft: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) prerelease: bool,
    /// The commit of the tag.
    #[serde(default)]
    target_oid: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default, deserialize_with = "millis")]
    created_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "millis")]
    published_at: Option<DateTime<Utc>>,
    #[serde(default)]
    url: Option<String>,
    /// List rows count the files, one release names them.
    #[serde(default, deserialize_with = "nullable")]
    pub(super) file_count: u64,
    #[serde(default = "Vec::new", deserialize_with = "nullable")]
    files: Vec<SrcReleaseFile>,
}

impl SrcRelease {
    pub(super) fn into_model(self, site: Site<'_>) -> Release {
        Release {
            url: self.url.or_else(|| {
                Some(format!(
                    "{}/releases/tag/{}",
                    site.repo_url(),
                    encode_segment(&self.tag)
                ))
            }),
            name: non_empty(self.name).unwrap_or_else(|| self.tag.clone()),
            body: self.body.unwrap_or_default(),
            draft: self.draft,
            prerelease: self.prerelease,
            target_commitish: self.target_oid,
            author: non_empty(self.author).map(|a| site.user(&a)),
            assets: self
                .files
                .into_iter()
                .map(|f| f.into_model(site, &self.tag))
                .collect(),
            created_at: self.created_at,
            published_at: self.published_at,
            tag_name: self.tag,
        }
    }
}

/// The start of a push in parts.
#[derive(Deserialize)]
pub(super) struct SrcUpload {
    pub(super) id: String,
}

#[derive(Deserialize)]
pub(super) struct SrcPushedRef {
    #[serde(rename = "ref")]
    pub(super) name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub(super) ok: bool,
    #[serde(default)]
    pub(super) error: Option<String>,
}

#[derive(Default, Deserialize)]
pub(super) struct SrcPushResult {
    #[serde(default = "Vec::new")]
    pub(super) refs: Vec<SrcPushedRef>,
}
