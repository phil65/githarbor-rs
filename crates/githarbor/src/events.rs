//! What happened in a repository since the last look, by polling: pull requests, CI runs, comments,
//! reviews, releases and pushes.
//!
//! Built on the forges' lists. GitHub's activity feed is up to hours late and has no CI runs.
//! GitLab's is only used for comments and pushes, which have no list there. Nothing is stored here,
//! all state is in the cursor.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{Comment, PullRequest, Push, Release, Review, WorkflowRun};
use crate::repository::Repository;
use crate::traits::ForgeRepository;

/// Events up to this much older than the newest known change are looked at again, because a forge
/// may list a change a little late and timestamps can be equal. The cursor has their ids.
pub(crate) const OVERLAP: Duration = Duration::seconds(60);
/// Most items read per list and poll. With more changes the page is marked as truncated.
pub(crate) const MAX_ITEMS: usize = 300;
/// Items read for the first cursor, to know the runs that are unfinished.
const FIRST_ITEMS: usize = 100;
/// Most unfinished runs a cursor remembers.
const MAX_PENDING: usize = 300;
/// Most unfinished runs read one by one per poll, when the list does not have them any more.
const MAX_PENDING_READS: usize = 10;
/// Most pull requests per poll whose reviews are read. The rest waits for the next poll.
const MAX_REVIEW_READS: usize = 20;
const DEFAULT_LIMIT: usize = 100;
const CURSOR_VERSION: u8 = 1;

/// Kind of a [`ForgeEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum EventKind {
    #[serde(rename = "pull_request.opened")]
    PullRequestOpened,
    /// Any other change: a push, a comment, a review, a label, a new title, reopening.
    #[serde(rename = "pull_request.updated")]
    PullRequestUpdated,
    #[serde(rename = "pull_request.merged")]
    PullRequestMerged,
    /// Closed without a merge.
    #[serde(rename = "pull_request.closed")]
    PullRequestClosed,
    /// A CI run ended, whatever the outcome (`workflow_run.conclusion`).
    #[serde(rename = "workflow_run.completed")]
    WorkflowRunCompleted,
    /// A new comment on an issue.
    #[serde(rename = "issue.commented")]
    IssueCommented,
    /// A new comment on a pull request, on GitHub and GitLab also one on its diff.
    #[serde(rename = "pull_request.commented")]
    PullRequestCommented,
    /// A review was submitted, whatever the verdict (`review.state`).
    #[serde(rename = "pull_request.reviewed")]
    PullRequestReviewed,
    #[serde(rename = "release.published")]
    ReleasePublished,
    /// The tip of a branch is another commit: a push, a merge, or a new branch.
    #[serde(rename = "branch.pushed")]
    BranchPushed,
}

/// Where events come from. Each has its own position in the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    Pulls,
    Runs,
    Comments,
    Reviews,
    Releases,
    Pushes,
}

impl EventKind {
    pub const ALL: [Self; 10] = [
        Self::PullRequestOpened,
        Self::PullRequestUpdated,
        Self::PullRequestMerged,
        Self::PullRequestClosed,
        Self::WorkflowRunCompleted,
        Self::IssueCommented,
        Self::PullRequestCommented,
        Self::PullRequestReviewed,
        Self::ReleasePublished,
        Self::BranchPushed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PullRequestOpened => "pull_request.opened",
            Self::PullRequestUpdated => "pull_request.updated",
            Self::PullRequestMerged => "pull_request.merged",
            Self::PullRequestClosed => "pull_request.closed",
            Self::WorkflowRunCompleted => "workflow_run.completed",
            Self::IssueCommented => "issue.commented",
            Self::PullRequestCommented => "pull_request.commented",
            Self::PullRequestReviewed => "pull_request.reviewed",
            Self::ReleasePublished => "release.published",
            Self::BranchPushed => "branch.pushed",
        }
    }

    fn list(self) -> List {
        match self {
            Self::PullRequestOpened
            | Self::PullRequestUpdated
            | Self::PullRequestMerged
            | Self::PullRequestClosed => List::Pulls,
            Self::WorkflowRunCompleted => List::Runs,
            Self::IssueCommented | Self::PullRequestCommented => List::Comments,
            Self::PullRequestReviewed => List::Reviews,
            Self::ReleasePublished => List::Releases,
            Self::BranchPushed => List::Pushes,
        }
    }

    /// Whether a poll that names no kinds has it. The others cost requests of their own.
    fn is_default(self) -> bool {
        matches!(self.list(), List::Pulls | List::Runs)
    }
}

impl fmt::Display for EventKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EventKind {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == s.trim())
            .ok_or_else(|| {
                let known: Vec<_> = Self::ALL.iter().map(|kind| kind.as_str()).collect();
                Error::Validation(format!(
                    "unknown event kind '{s}' (known: {})",
                    known.join(", ")
                ))
            })
    }
}

/// Something that happened in a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForgeEvent {
    /// The same event always has the same id. It can be delivered twice (after a crash, or when the
    /// forge touches a finished run again), so skip the ids you have handled.
    pub id: String,
    pub kind: EventKind,
    pub timestamp: DateTime<Utc>,
    /// The pull request as it is now, for the `pull_request.*` kinds.
    pub pull_request: Option<PullRequest>,
    /// The run as it is now, for the `workflow_run.*` kinds.
    pub workflow_run: Option<WorkflowRun>,
    /// Number of the issue or pull request, for the `issue.*` and `pull_request.*` kinds.
    pub number: Option<u64>,
    /// For the `*.commented` kinds.
    pub comment: Option<Comment>,
    /// For `pull_request.reviewed`.
    pub review: Option<Review>,
    /// For `release.published`.
    pub release: Option<Release>,
    /// For `branch.pushed`.
    pub push: Option<Push>,
}

#[cfg_attr(
    not(any(feature = "github", feature = "gitlab", feature = "gitea")),
    allow(dead_code)
)]
impl ForgeEvent {
    pub(crate) fn new(id: String, kind: EventKind, timestamp: DateTime<Utc>) -> Self {
        Self {
            id,
            kind,
            timestamp,
            pull_request: None,
            workflow_run: None,
            number: None,
            comment: None,
            review: None,
            release: None,
            push: None,
        }
    }

    pub(crate) fn comment(
        id: String,
        on_pull_request: bool,
        number: u64,
        at: DateTime<Utc>,
        comment: Comment,
    ) -> Self {
        let kind = match on_pull_request {
            true => EventKind::PullRequestCommented,
            false => EventKind::IssueCommented,
        };
        Self {
            number: Some(number),
            comment: Some(comment),
            ..Self::new(id, kind, at)
        }
    }

    pub(crate) fn release(id: String, at: DateTime<Utc>, release: Release) -> Self {
        Self {
            release: Some(release),
            ..Self::new(format!("release:{id}"), EventKind::ReleasePublished, at)
        }
    }
}

/// Options for [`Repository::poll_events`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PollEventsOpts {
    /// Empty: the `pull_request.opened`, `updated`, `merged` and `closed` and `workflow_run.*` kinds.
    /// The others have to be named, as each asks the forge for more. See
    /// [`Repository::event_kinds`] for what the forge supports.
    #[serde(default)]
    pub kinds: Vec<EventKind>,
    /// Cursor of the previous page. `None` starts now: the first page has no events.
    #[serde(default)]
    pub cursor: Option<String>,
    /// Most events in the page (default 100).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Result of [`Repository::poll_events`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct EventPage {
    /// Oldest first.
    pub events: Vec<ForgeEvent>,
    /// Pass it to the next poll. Opaque, and only good for the same repository.
    pub cursor: String,
    /// There are more events: poll again at once.
    pub has_more: bool,
    /// More changed than one poll reads (300 items of a list), so older events can be missing.
    pub truncated: bool,
    /// How long to wait before the next poll, unless `has_more`.
    pub next_poll_secs: u64,
}

/// Items of a list that may have changed since some time, and whether the list was cut off.
pub struct Changes<T> {
    pub items: Vec<T>,
    pub truncated: bool,
    /// Whether a change of any item, however old, is in `items`. Without that, unfinished runs
    /// missing from it are read one by one.
    pub complete: bool,
    /// Items from before the list, in their current state: older runs that are unfinished or were
    /// started again. They do not say how far the list was read.
    pub older: Vec<T>,
    /// Newest time up to which `older` has all that were started again, by the clock of the forge.
    pub older_until: Option<DateTime<Utc>>,
}

/// What [`ForgeRepository`] can list for events.
#[derive(Debug, Clone, Copy, Default)]
pub struct EventSources {
    pub pull_requests: bool,
    pub workflow_runs: bool,
    pub comments: bool,
    /// Reviews of a pull request. A new one has to count as a change of the pull request.
    pub reviews: bool,
    pub releases: bool,
    pub pushes: bool,
}

/// A list of things that only happen once, for [`ForgeRepository::event_log`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventLog {
    Comments,
    Releases,
    Pushes,
}

/// Result of [`ForgeRepository::event_log`].
#[derive(Debug, Default)]
pub struct LogPage {
    pub events: Vec<ForgeEvent>,
    /// Time of the newest entry read, also of those that are no event.
    pub newest: Option<DateTime<Utc>>,
    /// Older entries were not read.
    pub truncated: bool,
    /// Newer entries were not read.
    pub more: bool,
    /// The times can be from before the entry was there, so it only counts whether the id is known.
    /// The page then has the newest entries, whatever `since` was.
    pub by_id: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cursor {
    v: u8,
    repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pulls: Option<State>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runs: Option<State>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    comments: Option<State>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reviews: Option<State>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    releases: Option<State>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pushes: Option<State>,
}

impl Cursor {
    fn state(&mut self, list: List) -> &mut Option<State> {
        match list {
            List::Pulls => &mut self.pulls,
            List::Runs => &mut self.runs,
            List::Comments => &mut self.comments,
            List::Reviews => &mut self.reviews,
            List::Releases => &mut self.releases,
            List::Pushes => &mut self.pushes,
        }
    }
}

/// Position in one list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    /// `newest` of the first poll. What is older happened before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start: Option<DateTime<Utc>>,
    /// Newest change seen, by the clock of the forge.
    #[serde(default)]
    newest: Option<DateTime<Utc>>,
    /// Handled events that are recent enough to be looked at again.
    #[serde(default)]
    seen: BTreeMap<String, DateTime<Utc>>,
    /// Ids of unfinished runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending: Vec<String>,
    /// Only for lists where the ids count: there are older entries that `seen` does not have.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    partial: bool,
}

impl State {
    fn since(&self) -> Option<DateTime<Utc>> {
        self.newest
            .map(|t| (t - OVERLAP).max(self.start.unwrap_or(DateTime::<Utc>::MIN_UTC)))
    }

    fn is_new(&self, id: &str, at: DateTime<Utc>) -> bool {
        self.since().is_none_or(|since| at >= since) && !self.seen.contains_key(id)
    }
}

struct Candidate {
    event: ForgeEvent,
    /// Id of the update that is this same change, not to be reported on its own later.
    implied: Option<(String, DateTime<Utc>)>,
}

/// The new events of a pull request. Opening, merging and closing also count as an update on the
/// forge, which is only an event of its own when there is no other.
fn pull_request_events(pr: &PullRequest, state: &State) -> Vec<Candidate> {
    let number = pr.number;
    let update = pr
        .updated_at
        .map(|at| (format!("pr:{number}:updated:{}", at.timestamp_millis()), at));
    let closed_at = pr.closed_at.filter(|_| pr.merged_at.is_none());
    let steps = [
        (EventKind::PullRequestOpened, pr.created_at),
        (EventKind::PullRequestMerged, pr.merged_at),
        (EventKind::PullRequestClosed, closed_at),
    ];
    let candidate = |id: String, kind, at, implied| Candidate {
        event: ForgeEvent {
            pull_request: Some(pr.clone()),
            number: Some(number),
            ..ForgeEvent::new(id, kind, at)
        },
        implied,
    };
    let mut found = Vec::new();
    for (kind, at) in steps {
        let Some(at) = at else { continue };
        let id = match kind {
            EventKind::PullRequestOpened => format!("pr:{number}:opened"),
            EventKind::PullRequestMerged => format!("pr:{number}:merged"),
            // Can be closed again after reopening.
            _ => format!("pr:{number}:closed:{}", at.timestamp_millis()),
        };
        if state.is_new(&id, at) {
            found.push(candidate(id, kind, at, update.clone()));
        }
    }
    if found.is_empty()
        && let Some((id, at)) = update
        && state.is_new(&id, at)
    {
        found.push(candidate(id, EventKind::PullRequestUpdated, at, None));
    }
    found
}

pub(crate) fn last_change(run: &WorkflowRun) -> Option<DateTime<Utc>> {
    [
        run.created_at,
        run.started_at,
        run.updated_at,
        run.completed_at,
    ]
    .into_iter()
    .flatten()
    .max()
}

fn run_event(run: &WorkflowRun, state: &State) -> Option<Candidate> {
    if !run.is_finished() {
        return None;
    }
    let at = run.completed_at.or_else(|| last_change(run))?;
    // A run that is started again keeps its id, but not its start time. GitLab's list does not have
    // that time. The one of the last change would not do: it moves when a finished run is touched.
    let id = match (run.started_at, run.conclusion.as_deref()) {
        (Some(start), _) => format!("run:{}:{}", run.id, start.timestamp_millis()),
        (None, outcome) => format!("run:{}:{}", run.id, outcome.unwrap_or(&run.status)),
    };
    let known_unfinished = state.pending.contains(&run.id);
    if !(state.is_new(&id, at) || known_unfinished && !state.seen.contains_key(&id)) {
        return None;
    }
    Some(Candidate {
        event: ForgeEvent {
            workflow_run: Some(run.clone()),
            ..ForgeEvent::new(id, EventKind::WorkflowRunCompleted, at)
        },
        implied: None,
    })
}

/// One list with its position before and after the poll.
#[derive(Default)]
struct Source {
    before: State,
    newest: Option<DateTime<Utc>>,
    pending: Vec<String>,
    known_unfinished: HashSet<String>,
    candidates: Vec<Candidate>,
    truncated: bool,
    /// Not read to the end: the next poll goes on.
    more: bool,
    /// All entries of a list where only the ids count, not the times, and whether there are older ones.
    listed: Option<(BTreeMap<String, DateTime<Utc>>, bool)>,
    /// Pull requests whose reviews were read.
    reads: Vec<ReviewRead>,
}

/// The reviews of a pull request were read.
struct ReviewRead {
    /// Id of the state the pull request was in.
    id: String,
    at: DateTime<Utc>,
    /// Ids of the new reviews.
    reviews: Vec<String>,
}

impl Source {
    /// State after the events with the ids `returned` were delivered.
    ///
    /// While wanted events are left for the next page, the position stays where it was, so that the
    /// next poll finds them again. `seen` has what was delivered meanwhile.
    fn after(self, wanted: &HashSet<EventKind>, returned: &HashSet<String>) -> State {
        let mut state = State {
            pending: self.pending,
            ..self.before
        };
        let mut left = false;
        for Candidate { event, implied } in self.candidates {
            if wanted.contains(&event.kind) && !returned.contains(&event.id) {
                left = true;
                // Not in the list any more, or too old to be found again without this.
                if let Some(run) = event.workflow_run
                    && self.known_unfinished.contains(&run.id)
                {
                    state.pending.insert(0, run.id);
                }
                continue;
            }
            state.seen.insert(event.id, event.timestamp);
            state.seen.extend(implied);
        }
        for read in self.reads {
            if read.reviews.iter().all(|id| state.seen.contains_key(id)) {
                state.seen.insert(read.id, read.at);
            }
        }
        if !left {
            state.newest = self.newest.max(state.newest);
            if let Some((entries, partial)) = self.listed {
                state.seen = entries;
                state.partial = partial;
            } else if let Some(since) = state.since() {
                state.seen.retain(|_, at| *at >= since);
            }
        }
        state.pending.truncate(MAX_PENDING);
        state
    }
}

/// Keep the first of each. While pages are read, a change moves items to the next page.
fn dedup<T>(items: &mut Vec<T>, id: impl Fn(&T) -> String) {
    let mut ids = HashSet::new();
    items.retain(|item| ids.insert(id(item)));
}

async fn read_pull_requests(repo: &dyn ForgeRepository, before: Option<State>) -> Result<Source> {
    let start = before.is_none();
    let before = before.unwrap_or_default();
    let mut changes = repo
        .changed_pull_requests(before.since(), if start { FIRST_ITEMS } else { MAX_ITEMS })
        .await?;
    dedup(&mut changes.items, |pr| pr.number.to_string());
    let newest = changes.items.iter().filter_map(|pr| pr.updated_at).max();
    Ok(Source {
        newest,
        candidates: changes
            .items
            .iter()
            .flat_map(|pr| pull_request_events(pr, &before))
            .collect(),
        truncated: changes.truncated && !start,
        before,
        ..Default::default()
    })
}

async fn read_log(
    repo: &dyn ForgeRepository,
    log: EventLog,
    before: Option<State>,
) -> Result<Source> {
    let start = before.is_none();
    let before = before.unwrap_or_default();
    let mut page = repo.event_log(log, before.since(), start).await?;
    dedup(&mut page.events, |event| event.id.clone());
    let known = |event: &ForgeEvent| before.seen.contains_key(&event.id);
    let mut truncated = page.truncated && !start;
    let mut listed = None;
    // An entry was deleted, and an old one moved up into the page.
    let mut moved_up_to = None;
    if page.by_id {
        let entries = page.events.iter();
        let entries = entries.map(|event| (event.id.clone(), event.timestamp));
        listed = Some((entries.collect(), page.truncated));
        if before.partial {
            moved_up_to = before.seen.values().min().copied();
        }
        truncated &= !page.events.iter().any(known);
    }
    page.events.retain(|event| match page.by_id {
        true => !known(event) && moved_up_to.is_none_or(|at| event.timestamp > at),
        false => before.is_new(&event.id, event.timestamp),
    });
    Ok(Source {
        newest: page.newest,
        candidates: page
            .events
            .into_iter()
            .map(|event| Candidate {
                event,
                implied: None,
            })
            .collect(),
        truncated,
        more: page.more && !start,
        listed,
        before,
        ..Default::default()
    })
}

/// Reviews have no list of their own. Submitting one changes the pull request, so those of the
/// changed pull requests are read.
async fn read_reviews(repo: &dyn ForgeRepository, before: Option<State>) -> Result<Source> {
    let start = before.is_none();
    let before = before.unwrap_or_default();
    let mut changes = repo
        .changed_pull_requests(before.since(), if start { 1 } else { MAX_ITEMS })
        .await?;
    dedup(&mut changes.items, |pr| pr.number.to_string());
    let mut newest = changes.items.iter().filter_map(|pr| pr.updated_at).max();
    // At the start only those of the very second it starts at: they are of the past.
    let since = if start { newest } else { before.since() };
    let mut due: Vec<(bool, DateTime<Utc>, u64)> = changes
        .items
        .iter()
        .filter_map(|pr| Some((pr.updated_at?, pr.number)))
        .filter(|(at, _)| since.is_none_or(|since| *at >= since))
        .map(|(at, number)| (before.seen.contains_key(&read_id(number, at)), at, number))
        .collect();
    // Unread ones first, the oldest of them first. Those read in this state before are read again,
    // as there can be another review in the same second.
    due.sort_unstable();
    let later = due.split_off(due.len().min(MAX_REVIEW_READS));
    let unread = later.iter().find(|(read, ..)| !read);
    if unread.is_some() && !start {
        // Their reviews can be much older than their last change, so the position stays until all
        // are read. `seen` has those that were.
        newest = None;
    }
    let mut source = Source {
        newest,
        truncated: changes.truncated && !start,
        more: unread.is_some() && !start,
        ..Default::default()
    };
    for (_, updated, number) in due {
        let reviews = match repo.list_pr_reviews(number).await {
            Ok(reviews) => reviews,
            Err(Error::NotFound(_)) => Vec::new(),
            Err(e) => return Err(e),
        };
        let mut found = Vec::new();
        for review in reviews {
            let Some(at) = review.submitted_at else {
                continue;
            };
            let id = format!("review:{}", review.id);
            if !before.is_new(&id, at) {
                continue;
            }
            found.push(id.clone());
            source.candidates.push(Candidate {
                event: ForgeEvent {
                    number: Some(number),
                    review: Some(review),
                    ..ForgeEvent::new(id, EventKind::PullRequestReviewed, at)
                },
                implied: None,
            });
        }
        source.reads.push(ReviewRead {
            id: read_id(number, updated),
            at: updated,
            reviews: found,
        });
    }
    source.before = before;
    Ok(source)
}

fn read_id(number: u64, updated: DateTime<Utc>) -> String {
    format!("pr:{number}:{}", updated.timestamp_millis())
}

async fn read_list(
    repo: &dyn ForgeRepository,
    list: List,
    before: Option<State>,
) -> Result<Source> {
    let log = match list {
        List::Pulls => return read_pull_requests(repo, before).await,
        List::Runs => return read_runs(repo, before).await,
        List::Reviews => return read_reviews(repo, before).await,
        List::Comments => EventLog::Comments,
        List::Releases => EventLog::Releases,
        List::Pushes => EventLog::Pushes,
    };
    read_log(repo, log, before).await
}

async fn read_runs(repo: &dyn ForgeRepository, before: Option<State>) -> Result<Source> {
    let start = before.is_none();
    let before = before.unwrap_or_default();
    let changes = repo
        .changed_workflow_runs(before.since(), if start { FIRST_ITEMS } else { MAX_ITEMS })
        .await?;
    let mut runs = changes.items;
    dedup(&mut runs, |run| run.id.clone());
    // Not advanced by runs read one by one: it says how far the list was read.
    let newest = runs.iter().filter_map(last_change).max();
    let newest = newest.max(changes.older_until);
    runs.extend(changes.older);
    dedup(&mut runs, |run| run.id.clone());
    let listed: HashSet<String> = runs.iter().map(|run| run.id.clone()).collect();
    let mut missing = before.pending.iter().filter(|id| !listed.contains(*id));
    let mut asked = Vec::new();
    if !changes.complete {
        for id in missing.by_ref().take(MAX_PENDING_READS) {
            match repo.get_workflow_run(id).await {
                Ok(run) => asked.push(run),
                // Deleted.
                Err(Error::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
    }
    // A complete list brings them back by itself when they end.
    let unread: Vec<String> = match changes.complete {
        true => Vec::new(),
        false => missing.cloned().collect(),
    };
    let unfinished = |runs: &[WorkflowRun]| -> Vec<String> {
        let open = runs.iter().filter(|run| !run.is_finished());
        open.map(|run| run.id.clone()).collect()
    };
    // Those read now go last, so that all get their turn.
    let mut pending = unfinished(&runs);
    pending.extend(unread);
    pending.extend(unfinished(&asked));
    runs.extend(asked);
    Ok(Source {
        newest,
        candidates: runs
            .iter()
            .filter_map(|run| run_event(run, &before))
            .collect(),
        truncated: changes.truncated && !start || pending.len() > MAX_PENDING,
        pending,
        known_unfinished: before.pending.iter().cloned().collect(),
        before,
        ..Default::default()
    })
}

impl Repository {
    /// Event kinds that [`poll_events`](Self::poll_events) supports on this forge.
    pub fn event_kinds(&self) -> Vec<EventKind> {
        let sources = self.provider().event_sources();
        EventKind::ALL
            .into_iter()
            .filter(|kind| match kind.list() {
                List::Pulls => sources.pull_requests,
                List::Runs => sources.workflow_runs,
                List::Comments => sources.comments,
                List::Reviews => sources.reviews,
                List::Releases => sources.releases,
                List::Pushes => sources.pushes,
            })
            .collect()
    }

    /// What happened since the cursor of the previous page.
    ///
    /// Without a cursor there are no events yet, only the cursor to start from. A failed poll
    /// changes nothing: use the same cursor again.
    pub async fn poll_events(&self, opts: &PollEventsOpts) -> Result<EventPage> {
        let repo = self.provider();
        let supported = self.event_kinds();
        let wanted: HashSet<EventKind> = if opts.kinds.is_empty() {
            let default = supported.iter().copied();
            default.filter(|kind| kind.is_default()).collect()
        } else {
            opts.kinds.iter().copied().collect()
        };
        if wanted.is_empty() || !wanted.iter().all(|kind| supported.contains(kind)) {
            return Err(Error::NotSupported {
                feature: "events",
                forge: repo.forge(),
            });
        }
        let limit = opts.limit.unwrap_or(DEFAULT_LIMIT);
        if limit == 0 {
            return Err(Error::Validation("limit must be at least 1".into()));
        }
        let host = repo.web_base_url().trim_end_matches('/');
        let name = format!("{host}/{}/{}", repo.owner(), repo.name()).to_lowercase();
        let mut cursor = match opts.cursor.as_deref() {
            None => Cursor::default(),
            Some(raw) => {
                let cursor: Cursor = serde_json::from_str(raw)
                    .map_err(|e| Error::Validation(format!("invalid event cursor: {e}")))?;
                if cursor.v != CURSOR_VERSION || cursor.repo != name {
                    return Err(Error::Validation(format!(
                        "event cursor is of another repository or version: '{}' (version {})",
                        cursor.repo, cursor.v
                    )));
                }
                cursor
            }
        };
        cursor.v = CURSOR_VERSION;
        cursor.repo = name;

        let mut read = |list: List| {
            let before = cursor.state(list).clone();
            let wanted = &wanted;
            async move {
                if !wanted.iter().any(|kind| kind.list() == list) {
                    return Ok(None);
                }
                let started = before.is_some();
                let source = read_list(repo, list, before).await?;
                Ok::<_, Error>(Some((list, started, source)))
            }
        };
        let (pulls, runs, comments, reviews, releases, pushes) = tokio::try_join!(
            read(List::Pulls),
            read(List::Runs),
            read(List::Comments),
            read(List::Reviews),
            read(List::Releases),
            read(List::Pushes),
        )?;
        // Lists that were not asked for are not here: their position stays good.
        let sources: Vec<(List, bool, Source)> = [pulls, runs, comments, reviews, releases, pushes]
            .into_iter()
            .flatten()
            .collect();

        let truncated = sources.iter().any(|(.., source)| source.truncated);
        let mut events: Vec<ForgeEvent> = sources
            .iter()
            .filter(|(_, started, _)| *started)
            .flat_map(|(.., source)| &source.candidates)
            .map(|candidate| candidate.event.clone())
            .filter(|event| wanted.contains(&event.kind))
            .collect();
        events.sort_by(|a, b| (a.timestamp, &a.id).cmp(&(b.timestamp, &b.id)));
        let has_more = events.len() > limit || sources.iter().any(|(.., source)| source.more);
        events.truncate(limit);
        let returned: HashSet<String> = events.iter().map(|e| e.id.clone()).collect();

        for (list, started, source) in sources {
            *cursor.state(list) = Some(if started {
                source.after(&wanted, &returned)
            } else {
                // Read for the first time, it has only things of the past: all of it is handled.
                let state = source.after(&HashSet::new(), &returned);
                State {
                    start: state.newest,
                    ..state
                }
            });
        }
        let running = wanted.iter().any(|kind| kind.list() == List::Runs)
            && cursor.runs.as_ref().is_some_and(|s| !s.pending.is_empty());
        Ok(EventPage {
            events,
            cursor: serde_json::to_string(&cursor).map_err(|e| Error::Decode {
                context: "event cursor".into(),
                message: e.to_string(),
            })?,
            has_more,
            truncated,
            next_poll_secs: if running { 30 } else { 60 },
        })
    }
}

#[cfg(all(test, feature = "github", feature = "gitlab", feature = "gitea"))]
#[path = "events_tests.rs"]
mod tests;
