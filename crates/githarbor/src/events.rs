//! What happened in a repository since the last look: pull requests and CI runs, by polling.
//!
//! Built on the forges' lists, not on their activity feeds: GitHub's feed is up to hours late and
//! has no CI runs, GitLab's filters by day. Nothing is stored here, all state is in the cursor.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{PullRequest, WorkflowRun};
use crate::repository::Repository;
use crate::traits::ForgeRepository;

/// Events up to this much older than the newest known change are looked at again, because a forge
/// may list a change a little late and timestamps can be equal. The cursor has their ids.
const OVERLAP: Duration = Duration::seconds(60);
/// Most items read per list and poll. With more changes the page is marked as truncated.
const MAX_ITEMS: usize = 300;
/// Items read for the first cursor, to know the runs that are unfinished.
const FIRST_ITEMS: usize = 100;
/// Most unfinished runs a cursor remembers.
const MAX_PENDING: usize = 300;
/// Most unfinished runs read one by one per poll, when the list does not have them any more.
const MAX_PENDING_READS: usize = 10;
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
}

impl EventKind {
    pub const ALL: [Self; 5] = [
        Self::PullRequestOpened,
        Self::PullRequestUpdated,
        Self::PullRequestMerged,
        Self::PullRequestClosed,
        Self::WorkflowRunCompleted,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PullRequestOpened => "pull_request.opened",
            Self::PullRequestUpdated => "pull_request.updated",
            Self::PullRequestMerged => "pull_request.merged",
            Self::PullRequestClosed => "pull_request.closed",
            Self::WorkflowRunCompleted => "workflow_run.completed",
        }
    }

    fn is_run(self) -> bool {
        self == Self::WorkflowRunCompleted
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
}

/// Options for [`Repository::poll_events`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PollEventsOpts {
    /// Empty: all that the forge supports, see [`Repository::event_kinds`].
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
    /// More changed than one poll reads (300 pull requests or runs), so older events can be missing.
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
}

/// What [`ForgeRepository`] can list for events.
#[derive(Debug, Clone, Copy, Default)]
pub struct EventSources {
    pub pull_requests: bool,
    pub workflow_runs: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct Cursor {
    v: u8,
    repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pulls: Option<State>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runs: Option<State>,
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
            id,
            kind,
            timestamp: at,
            pull_request: Some(pr.clone()),
            workflow_run: None,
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

fn last_change(run: &WorkflowRun) -> Option<DateTime<Utc>> {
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
            id,
            kind: EventKind::WorkflowRunCompleted,
            timestamp: at,
            pull_request: None,
            workflow_run: Some(run.clone()),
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
        if !left {
            state.newest = self.newest.max(state.newest);
            if let Some(since) = state.since() {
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
        pending: Vec::new(),
        known_unfinished: HashSet::new(),
        before,
    })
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
    })
}

impl Repository {
    /// Event kinds that [`poll_events`](Self::poll_events) supports on this forge.
    pub fn event_kinds(&self) -> Vec<EventKind> {
        let sources = self.provider().event_sources();
        EventKind::ALL
            .into_iter()
            .filter(|kind| {
                if kind.is_run() {
                    sources.workflow_runs
                } else {
                    sources.pull_requests
                }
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
            supported.iter().copied().collect()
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
        let (pulls_before, runs_before) = match opts.cursor.as_deref() {
            None => (None, None),
            Some(raw) => {
                let cursor: Cursor = serde_json::from_str(raw)
                    .map_err(|e| Error::Validation(format!("invalid event cursor: {e}")))?;
                if cursor.v != CURSOR_VERSION || cursor.repo != name {
                    return Err(Error::Validation(format!(
                        "event cursor is of another repository or version: '{}' (version {})",
                        cursor.repo, cursor.v
                    )));
                }
                (cursor.pulls, cursor.runs)
            }
        };

        let started = (pulls_before.is_some(), runs_before.is_some());
        let want_runs = wanted.iter().any(|kind| kind.is_run());
        let want_pulls = wanted.iter().any(|kind| !kind.is_run());
        let (pulls, runs) = tokio::try_join!(
            async {
                match want_pulls {
                    true => read_pull_requests(repo, pulls_before.clone())
                        .await
                        .map(Some),
                    false => Ok(None),
                }
            },
            async {
                match want_runs {
                    true => read_runs(repo, runs_before.clone()).await.map(Some),
                    false => Ok(None),
                }
            },
        )?;

        let truncated = [&pulls, &runs].into_iter().flatten().any(|s| s.truncated);
        let mut events: Vec<ForgeEvent> = [(&pulls, started.0), (&runs, started.1)]
            .into_iter()
            .filter(|(_, started)| *started)
            .filter_map(|(source, _)| source.as_ref())
            .flat_map(|source| &source.candidates)
            .map(|candidate| candidate.event.clone())
            .filter(|event| wanted.contains(&event.kind))
            .collect();
        events.sort_by(|a, b| (a.timestamp, &a.id).cmp(&(b.timestamp, &b.id)));
        let has_more = events.len() > limit;
        events.truncate(limit);
        let returned: HashSet<String> = events.iter().map(|e| e.id.clone()).collect();

        let next = |source: Option<Source>, started: bool, before: Option<State>| match source {
            // Not asked for this time: its position stays good.
            None => before,
            Some(source) if started => Some(source.after(&wanted, &returned)),
            // Read for the first time, it has only things of the past: all of it is handled.
            Some(source) => {
                let state = source.after(&HashSet::new(), &returned);
                Some(State {
                    start: state.newest,
                    ..state
                })
            }
        };
        let cursor = Cursor {
            v: CURSOR_VERSION,
            repo: name,
            pulls: next(pulls, started.0, pulls_before),
            runs: next(runs, started.1, runs_before),
        };
        let running = want_runs && cursor.runs.as_ref().is_some_and(|s| !s.pending.is_empty());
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
