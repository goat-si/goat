//! The persisted pull request watch model (pr-watches.json) and its pure helpers, moved out of
//! goat2-host-core's core/pr_watch.rs (Wave F). The host keeps the reads, writes and wakes.

use goat2_contracts::{
    PullRequestCheckStatus, PullRequestChecksState, PullRequestDetail, PullRequestMergeability,
    PullRequestRef, PullRequestState, ThreadId,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    num::NonZeroU32,
    path::PathBuf,
};

use super::changes::RetainedEvent;

/// How often the host sweeps its pull request watches.
pub const INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);

/// Compact in-memory watch projection cached on `Inner` so `with_fence` / `serve_card` reads
/// watch state in O(1) without touching `pr-watches.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchCardState {
    pub host: String,
    pub repository: String,
    pub number: NonZeroU32,
    pub holding: bool,
    pub started_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Cursor {
    #[serde(default)]
    pub merge_queue_removal: Option<String>,
    #[serde(default)]
    pub merge_queue_baselined: bool,
    #[serde(default)]
    pub rebase_required: Option<bool>,
    #[serde(default)]
    pub rebase_notified: bool,
    pub head: Option<String>,
    pub checks: Option<Vec<String>>,
    pub remarks_through: String,
    pub remark_ids: BTreeSet<String>,
    pub state: PullRequestState,
    pub mergeability: Option<PullRequestMergeability>,
    pub conflicting: bool,
    #[serde(default)]
    pub failed_checks: Option<Vec<String>>,
    #[serde(default)]
    pub workflow_approvals_required: Option<u32>,
    #[serde(default)]
    pub approval_head: Option<String>,
    #[serde(default)]
    pub approval_checks: Option<Vec<String>>,
    #[serde(default)]
    pub context: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub id: String,
    pub text: String,
    pub cursor: Cursor,
    pub ended: bool,
    /// The input that carries this update (its client request id: this pending's own id, or a
    /// block's id), written before it is sent: replay after a crash finds it in the log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<String>,
    /// How many updates that input carries: the thread takes it only while all of them still
    /// wait (an unwatched PR's update never reaches it with the rest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_of: Option<usize>,
    /// The watch's counters before this update, so a newer read rebuilds it from the last
    /// delivered state. Absent on a final update and on updates older builds wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Base>,
    /// When this PR's first undelivered change was seen: a block lists PRs in this order.
    #[serde(default)]
    pub since_ms: i64,
    #[serde(default)]
    pub context_ids: Vec<String>,
}

impl Pending {
    pub fn delivery(&self) -> &str {
        self.batch.as_deref().unwrap_or(&self.id)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Base {
    pub comment_wakes: u32,
    pub checks_waiting_since_ms: Option<i64>,
    pub no_checks_reported: bool,
}

impl Base {
    pub fn of(w: &Watch) -> Self {
        Self {
            comment_wakes: w.comment_wakes,
            checks_waiting_since_ms: w.checks_waiting_since_ms,
            no_checks_reported: w.no_checks_reported,
        }
    }
    pub fn restore(&self, w: &mut Watch) {
        w.comment_wakes = self.comment_wakes;
        w.checks_waiting_since_ms = self.checks_waiting_since_ms;
        w.no_checks_reported = self.no_checks_reported;
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Watch {
    pub generation: String,
    pub thread_id: ThreadId,
    pub cwd: PathBuf,
    pub pr: PullRequestRef,
    pub url: String,
    pub cursor: Cursor,
    pub pending: Option<Pending>,
    pub failures: u32,
    pub retry_at_ms: i64,
    #[serde(default)]
    pub comment_wakes: u32,
    #[serde(default)]
    pub checks_waiting_since_ms: Option<i64>,
    #[serde(default)]
    pub no_checks_reported: bool,
    #[serde(default)]
    pub delivered_wakes: Vec<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub checks_pending: Option<bool>,
    #[serde(default)]
    pub retained_context: Vec<RetainedEvent>,
}

pub fn build_card_states(watches: &[Watch]) -> HashMap<ThreadId, Vec<WatchCardState>> {
    let mut map: HashMap<ThreadId, Vec<WatchCardState>> = HashMap::new();
    for w in watches {
        map.entry(w.thread_id.clone())
            .or_default()
            .push(WatchCardState {
                host: w.pr.host.clone(),
                repository: w.pr.repository.clone(),
                number: w.pr.number,
                // GOAT 1 orchestrationV2PendingBackgroundWork.ts:347: holds while checksPending !== false.
                holding: w.checks_pending != Some(false),
                started_at: w.started_at.clone(),
            });
    }
    map
}

pub fn compute_checks_pending(
    detail: &PullRequestDetail,
    no_checks_reported: bool,
) -> Option<bool> {
    if let Some(checks) = detail.checks.as_ref() {
        if checks.iter().any(|c| c.placeholder == Some(true)) {
            return Some(true);
        }
        if checks.is_empty() {
            return Some(!no_checks_reported);
        }
        let required = checks.iter().any(|c| c.required == Some(true));
        let pending = checks
            .iter()
            .filter(|c| !required || c.required == Some(true))
            .any(|c| {
                matches!(
                    c.status,
                    PullRequestCheckStatus::Pending
                        | PullRequestCheckStatus::ActionRequired
                        | PullRequestCheckStatus::Unknown(_)
                )
            });
        return Some(pending);
    }
    match detail.summary.checks_state {
        Some(PullRequestChecksState::Passing | PullRequestChecksState::Failing) => Some(false),
        Some(PullRequestChecksState::Pending) => Some(true),
        _ => None,
    }
}

pub fn same(w: &Watch, thread: &ThreadId, pr: &PullRequestRef) -> bool {
    &w.thread_id == thread
        && w.pr.number == pr.number
        && w.pr.host.eq_ignore_ascii_case(&pr.host)
        && w.pr.repository.eq_ignore_ascii_case(&pr.repository)
}

// GOAT 1 PullRequestWatchReactor.ts:571-575 ends settled watches before reading.
pub fn eligible(card: Option<&goat2_contracts::ThreadCard>) -> bool {
    card.is_some_and(|card| {
        card.archived_at.is_none()
            && card.settled_at.is_none()
            && card.settled_override != Some(goat2_contracts::SettledOverride::Settled)
    })
}

pub fn wake_ids(w: &Watch) -> Vec<String> {
    w.delivered_wakes
        .iter()
        .cloned()
        .chain(
            w.pending
                .iter()
                .flat_map(|p| [Some(p.id.clone()), p.batch.clone()])
                .flatten(),
        )
        .collect()
}

/// The wake inputs to cancel when `removed` watches stop: never one that also carries an update
/// of a watch that stays (a block of several PRs), so that update is not lost.
pub fn cancel_ids<'a>(removed: impl IntoIterator<Item = &'a Watch>, kept: &[Watch]) -> Vec<String> {
    let shared: BTreeSet<String> = kept.iter().flat_map(wake_ids).collect();
    let mut ids: Vec<String> = removed
        .into_iter()
        .flat_map(wake_ids)
        .filter(|id| !shared.contains(id))
        .collect();
    ids.dedup();
    ids
}
