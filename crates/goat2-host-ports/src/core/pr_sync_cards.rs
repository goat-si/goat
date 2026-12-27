//! Which thread cards the pull request sync reads, when a card change asks for one, and the bookkeeping of
//! its results and backoff. Moved unchanged from goat2-host-core `core/pr_sync.rs`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use goat2_contracts::{ThreadCard, ThreadId, ThreadKind, ThreadStatus};

const BASE_BACKOFF: Duration = Duration::from_secs(60);
const MAX_BACKOFF: Duration = Duration::from_secs(600);

pub fn event_refresh(old: Option<&SeenCard>, next: &SeenCard) -> Option<bool> {
    let Some(old) = old else { return Some(false) };
    let run_finished = !matches!(old.status, ThreadStatus::Idle | ThreadStatus::Failed)
        && matches!(next.status, ThreadStatus::Idle | ThreadStatus::Failed);
    if run_finished || old.settled && !next.settled {
        Some(true)
    } else if old.archived && !next.archived || old.cwd != next.cwd || old.branch != next.branch {
        Some(false)
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenCard {
    pub status: ThreadStatus,
    pub archived: bool,
    pub settled: bool,
    pub cwd: Option<String>,
    pub branch: Option<String>,
}

impl SeenCard {
    pub fn of(card: &ThreadCard) -> Self {
        Self {
            status: card.status.clone(),
            archived: card.archived_at.is_some(),
            settled: card.settled_at.is_some(),
            cwd: card.effective_cwd.clone(),
            branch: card.workspace.as_ref().and_then(|w| w.branch.clone()),
        }
    }
}

#[derive(Default)]
pub struct BackoffState {
    entries: HashMap<ThreadId, (u32, Instant)>,
}

impl BackoffState {
    pub fn is_backed_off(&self, tid: &ThreadId, now: Instant) -> bool {
        self.entries
            .get(tid)
            .is_some_and(|(_, next_allowed)| *next_allowed > now)
    }

    pub fn record_success(&mut self, tid: &ThreadId) {
        self.entries.remove(tid);
    }

    pub fn record_failure(&mut self, tid: &ThreadId, now: Instant) {
        let count = self
            .entries
            .get(tid)
            .map(|(n, _)| n.saturating_add(1))
            .unwrap_or(1);
        let shift = count.saturating_sub(1).min(4);
        let delay = BASE_BACKOFF.saturating_mul(1u32 << shift).min(MAX_BACKOFF);
        self.entries.insert(tid.clone(), (count, now + delay));
    }
}

pub fn is_syncable_card(card: &ThreadCard) -> bool {
    card.machine.is_none() && card.kind != ThreadKind::Bot && card.archived_at.is_none()
}

/// Automatic discovery skips child work; an explicit per-thread read remains available.
/// GOAT 1 `ThreadPullRequestService.ts:155-160` excludes subagent children from sweeps.
pub fn is_periodic_card(card: &ThreadCard) -> bool {
    is_syncable_card(card) && card.kind != ThreadKind::Worker && card.parent.is_none()
}

pub fn is_settled_card(card: &ThreadCard) -> bool {
    card.settled_at.is_some()
        || card.settled_override == Some(goat2_contracts::SettledOverride::Settled)
}

/// What one thread's sync did: discovery and the linked pull request refresh report separately.
#[derive(Debug, Default)]
pub struct Parts {
    pub changed: bool,
    pub discovery_err: Option<String>,
    pub refresh_err: Option<String>,
}

impl Parts {
    pub fn merge(&mut self, other: Parts) {
        self.changed |= other.changed;
        self.discovery_err = self.discovery_err.take().or(other.discovery_err);
        self.refresh_err = self.refresh_err.take().or(other.refresh_err);
    }

    /// A linked refresh failure fails the sync; a discovery failure only when nothing changed.
    pub fn result(self) -> Result<bool, String> {
        if let Some(err) = self.refresh_err {
            return Err(err);
        }
        match self.discovery_err {
            Some(err) if !self.changed => Err(err),
            _ => Ok(self.changed),
        }
    }
}

/// GOAT 1 `ThreadPullRequestService.ts:213-246`: a project/worktree/branch is one discovery group.
pub fn discovery_key(card: &ThreadCard) -> Option<String> {
    let cwd = crate::worktree::wiring::thread_cwd_candidate(card)?;
    let branch = card
        .workspace
        .as_ref()
        .and_then(|workspace| workspace.branch.as_deref());
    Some(format!(
        "{:?}",
        (card.project_id.as_ref().map(|id| id.as_str()), cwd, branch)
    ))
}

pub fn card_idle(card: &ThreadCard) -> Duration {
    chrono::DateTime::parse_from_rfc3339(&card.updated_at)
        .ok()
        .and_then(|updated| {
            chrono::Utc::now()
                .signed_duration_since(updated)
                .to_std()
                .ok()
        })
        .unwrap_or_default()
}
