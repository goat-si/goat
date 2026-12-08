//! Headless thread pull request discovery & snapshot sync reactor.
//!
//! Ported from GOAT 1 `apps/server/src/orchestration-v2/ThreadPullRequestService.ts:492-555`
//! (@ `064e2b2814d`): discovers branch PRs without requiring a UI click, refreshes open linked PR
//! snapshots so sidebar/phone `ThreadCard.pullRequests` stays current, emits card refreshes, and
//! triggers immediate auto-settlement when a linked PR merges or closes.
//!
//! Guarded by `host.forge().can_discover_prs()` so isolated test hosts never spawn ambient `gh`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Weak;
use std::time::{Duration, Instant};

use futures_util::stream::{self, StreamExt};
use goat2_contracts::{
    PullRequestRef, PullRequestState, PullRequestSummary, ThreadCard, ThreadId, ThreadKind,
    ThreadStatus,
};
use tokio::sync::broadcast;

use super::{Host, Inner};
use crate::api::CardUpdate;
use crate::forge::host::LinkedRefresh;

const SWEEP_INTERVAL: Duration = Duration::from_secs(60);
const SYNC_CONCURRENCY: usize = 4;
const SETTLED_BACKFILL_LIMIT: usize = 50;
const BASE_BACKOFF: Duration = Duration::from_secs(60);
const MAX_BACKOFF: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, PartialEq, Eq)]
struct SeenCard {
    status: ThreadStatus,
    archived: bool,
    settled: bool,
    cwd: Option<String>,
    branch: Option<String>,
}

impl SeenCard {
    fn of(card: &ThreadCard) -> Self {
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
struct BackoffState {
    entries: HashMap<ThreadId, (u32, Instant)>,
}

impl BackoffState {
    fn is_backed_off(&self, tid: &ThreadId, now: Instant) -> bool {
        self.entries
            .get(tid)
            .is_some_and(|(_, next_allowed)| *next_allowed > now)
    }

    fn record_success(&mut self, tid: &ThreadId) {
        self.entries.remove(tid);
    }

    fn record_failure(&mut self, tid: &ThreadId, now: Instant) {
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

fn is_syncable_card(card: &ThreadCard) -> bool {
    card.machine.is_none() && card.kind != ThreadKind::Bot && card.archived_at.is_none()
}

fn is_settled_card(card: &ThreadCard) -> bool {
    card.settled_at.is_some()
        || card.settled_override == Some(goat2_contracts::SettledOverride::Settled)
}

/// Synchronize one thread's branch PR discovery and open linked PR snapshots.
/// Returns `Ok(true)` if linked PR state changed (and refreshes the thread card + triggers
/// immediate merge auto-settlement when a linked PR became merged or closed).
pub(crate) async fn sync_thread_now(
    host: &Host,
    thread_id: &ThreadId,
    refresh: bool,
) -> Result<bool, String> {
    let Some(card) = host.inner.store.card(thread_id) else {
        return Ok(false);
    };
    if !is_syncable_card(&card) {
        return Ok(false);
    }
    let cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .ok()
        .map(PathBuf::from);
    let mut changed = false;
    let mut saw_terminal_transition = false;

    let mut discovery_err: Option<String> = None;
    if let Some(ref cwd_path) = cwd
        && host.forge().can_discover_prs()
    {
        match host
            .forge()
            .discover_branch_prs(
                &card.id,
                cwd_path,
                None,
                card.created_at.as_ref().map(|t| t.0.as_str()),
                refresh,
            )
            .await
        {
            Ok(discovered_changed) => {
                if discovered_changed {
                    changed = true;
                }
            }
            Err(err) => {
                // Never let a branch discovery failure (e.g. broken checkout, no upstream,
                // transient discovery error) suppress refreshing already-linked PR snapshots.
                tracing::debug!(
                    thread = %card.id,
                    error = %err,
                    "headless branch PR discovery failed; continuing linked PR snapshot refresh"
                );
                discovery_err = Some(err.to_string());
            }
        }
    }

    // Refresh open linked PR snapshots when a forge service is configured so state transitions
    // (open -> merged/closed, checks, review decision, mergeability) reach ThreadCard without
    // requiring a UI click. Merged and closed PRs are not read again, and open ones only when the
    // batched GitHub fingerprint changed (ForgeHost::refresh_linked_summaries).
    let mut refresh_err: Option<String> = None;
    if host.forge().serves_forge() {
        // A link stored with a folder that is not on this host (written before links checked
        // their folder, or by another machine) refreshes through the host's own credential
        // context, and the refreshed summary stores that folder instead.
        let mut linked: Vec<(PathBuf, PullRequestSummary)> = Vec::new();
        for entry in host.forge().linked_thread_prs(&card.id) {
            let stored = if entry.cwd.as_os_str().is_empty() {
                cwd.clone().unwrap_or_default()
            } else {
                entry.cwd.clone()
            };
            let fetch_cwd = host.forge().credential_context_cwd(&stored).await;
            linked.push((fetch_cwd, entry.summary));
        }
        let refreshed = host
            .forge()
            // A turn end (`refresh`) is automatic: only changes are read.
            .refresh_linked_summaries(&card.id, linked.clone(), false)
            .await;
        for ((fetch_cwd, cached), result) in linked.into_iter().zip(refreshed) {
            let LinkedRefresh::Read(result) = result else {
                continue;
            };
            match result {
                Ok(summary) => {
                    let was_open = cached.state == PullRequestState::Open;
                    let is_terminal = matches!(
                        summary.state,
                        PullRequestState::Merged | PullRequestState::Closed
                    );
                    let updated = {
                        let _watch_guard = host.inner.pr_watch_lock.lock().await;
                        host.forge()
                            .update_linked_pr_summary(&card.id, fetch_cwd, summary)
                    };
                    if updated {
                        changed = true;
                        if was_open && is_terminal {
                            saw_terminal_transition = true;
                        }
                    } else if is_terminal {
                        saw_terminal_transition = true;
                    }
                }
                Err(crate::forge::host::ForgeHostError::Unavailable(_)) => {}
                Err(err) => {
                    tracing::debug!(
                        thread = %card.id,
                        pr = cached.number.get(),
                        error = %err,
                        "headless PR snapshot refresh failed"
                    );
                    if refresh_err.is_none() {
                        refresh_err = Some(err.to_string());
                    }
                }
            }
        }
    }

    if changed {
        host.refresh_pr_card(&card.id);
    }
    if changed || saw_terminal_transition {
        let has_terminal = host.forge().linked_thread_prs(&card.id).iter().any(|l| {
            matches!(
                l.summary.state,
                PullRequestState::Merged | PullRequestState::Closed
            )
        });
        if has_terminal {
            crate::thread_actions::timers::settle_thread_if_due(host, &card.id).await;
        }
    }
    if let Some(err) = refresh_err {
        return Err(err);
    }
    if let Some(err) = discovery_err
        && !changed
    {
        return Err(err);
    }
    Ok(changed)
}

/// Collect startup backfill targets: all unsettled syncable threads plus up to 50 most-recent
/// settled threads (v1 `ThreadPullRequestService.ts` backfill policy).
fn collect_backfill_targets(host: &Host) -> Vec<ThreadId> {
    let mut unsettled = Vec::new();
    let mut settled = Vec::new();
    for card in host.inner.store.cards() {
        if !is_syncable_card(&card) {
            continue;
        }
        if is_settled_card(&card) {
            settled.push((card.updated_at, card.id));
        } else {
            unsettled.push(card.id);
        }
    }
    settled.sort_by(|a, b| b.0.cmp(&a.0));
    settled.truncate(SETTLED_BACKFILL_LIMIT);
    unsettled.extend(settled.into_iter().map(|(_, id)| id));
    unsettled
}

/// Collect periodic sweep targets: all unsettled syncable threads plus any thread holding an
/// open linked PR.
fn collect_sweep_targets(host: &Host) -> Vec<ThreadId> {
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for card in host.inner.store.cards() {
        if !is_syncable_card(&card) {
            continue;
        }
        if !is_settled_card(&card) && seen.insert(card.id.clone()) {
            targets.push(card.id);
        }
    }
    for tid in host.forge().linked_thread_ids() {
        if seen.contains(&tid) {
            continue;
        }
        if let Some(card) = host.inner.store.card(&tid)
            && is_syncable_card(&card)
            && host
                .forge()
                .linked_thread_prs(&tid)
                .iter()
                .any(|l| l.summary.state == PullRequestState::Open)
            && seen.insert(tid.clone())
        {
            targets.push(tid);
        }
    }
    targets
}

/// Run one bounded-concurrency sweep across unsettled threads and open linked PRs.
pub(crate) async fn sweep_once(host: &Host, refresh: bool) -> usize {
    let targets = collect_sweep_targets(host);
    run_batch(host, targets, refresh, None).await
}

async fn run_batch(
    host: &Host,
    targets: Vec<ThreadId>,
    refresh: bool,
    mut backoff: Option<&mut BackoffState>,
) -> usize {
    let now = Instant::now();
    let filtered: Vec<ThreadId> = targets
        .into_iter()
        .filter(|tid| backoff.as_ref().is_none_or(|b| !b.is_backed_off(tid, now)))
        .collect();
    let results: Vec<(ThreadId, Result<bool, String>)> =
        stream::iter(filtered.into_iter().map(|tid| {
            let host = host.clone();
            async move {
                let res = sync_thread_now(&host, &tid, refresh).await;
                (tid, res)
            }
        }))
        .buffer_unordered(SYNC_CONCURRENCY)
        .collect()
        .await;

    let mut changed = 0usize;
    let done = Instant::now();
    for (tid, res) in results {
        match res {
            Ok(did_change) => {
                if let Some(b) = backoff.as_deref_mut() {
                    b.record_success(&tid);
                }
                if did_change {
                    changed += 1;
                }
            }
            Err(err) => {
                tracing::debug!(thread = %tid, error = %err, "headless PR sync failed");
                if let Some(b) = backoff.as_deref_mut() {
                    b.record_failure(&tid, done);
                }
            }
        }
    }
    changed
}

/// Start the background headless PR discovery & snapshot sync reactor.
/// No-op when `host.forge().can_discover_prs()` is false (keeps default test hosts isolated).
pub(crate) fn start(host: &Host) {
    if !host.forge().can_discover_prs() {
        return;
    }
    let weak = std::sync::Arc::downgrade(&host.inner);
    let task = tokio::spawn(run_loop(weak));
    host.track(&task);
}

async fn run_loop(weak: Weak<Inner>) {
    let (mut card_rx, mut inv_rx, mut seen, backfill_targets) = {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let host = Host { inner };
        let rx = host.inner.cards_tx.subscribe();
        let inv_rx = host.forge().subscribe_invalidations();
        let mut seen = HashMap::new();
        for card in host.inner.store.cards() {
            if is_syncable_card(&card) {
                seen.insert(card.id.clone(), SeenCard::of(&card));
            }
        }
        let targets = collect_backfill_targets(&host);
        (rx, inv_rx, seen, targets)
    };

    let mut backoff = BackoffState::default();
    if let Some(inner) = weak.upgrade() {
        let host = Host { inner };
        let _ = run_batch(&host, backfill_targets, false, Some(&mut backoff)).await;
    } else {
        return;
    }

    let mut interval = tokio::time::interval(SWEEP_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval.tick().await; // consume initial immediate tick

    loop {
        tokio::select! {
            _ = interval.tick() => {
                let Some(inner) = weak.upgrade() else { break };
                let host = Host { inner };
                let targets = collect_sweep_targets(&host);
                let _ = run_batch(&host, targets, false, Some(&mut backoff)).await;
            }
            inv = inv_rx.recv() => {
                if let Ok(pr_ref) = inv
                    && let Some(inner) = weak.upgrade()
                {
                    let host = Host { inner };
                    let wire_ref = PullRequestRef {
                        host: pr_ref.host,
                        repository: pr_ref.repository,
                        number: pr_ref.number,
                    };
                    for tid in host.forge().pull_request_linked_threads(&wire_ref) {
                        host.refresh_pr_card(&tid);
                    }
                }
            }
            msg = card_rx.recv() => {
                match msg {
                    Ok(CardUpdate::Changed(card)) => {
                        if !is_syncable_card(&card) {
                            seen.remove(&card.id);
                            continue;
                        }
                        let next = SeenCard::of(&card);
                        let prev = seen.insert(card.id.clone(), next.clone());
                        let should_sync = match prev {
                            None => Some(false),
                            Some(old) => {
                                let run_finished = !matches!(old.status, ThreadStatus::Idle | ThreadStatus::Failed)
                                    && matches!(next.status, ThreadStatus::Idle | ThreadStatus::Failed);
                                let unsettled = old.settled && !next.settled;
                                let unarchived = old.archived && !next.archived;
                                let workspace_moved = old.cwd != next.cwd || old.branch != next.branch;
                                if run_finished || unsettled {
                                    Some(true)
                                } else if unarchived || workspace_moved {
                                    Some(false)
                                } else {
                                    None
                                }
                            }
                        };
                        if let Some(refresh) = should_sync
                            && let Some(inner) = weak.upgrade()
                        {
                            let host = Host { inner };
                            match sync_thread_now(&host, &card.id, refresh).await {
                                Ok(_) => backoff.record_success(&card.id),
                                Err(_) => backoff.record_failure(&card.id, Instant::now()),
                            }
                        }
                    }
                    // Explicitly ignore CardUpdate::Refreshed so our own refresh_pr_card never loops.
                    Ok(
                        CardUpdate::Refreshed(_)
                        | CardUpdate::BotChanged(_)
                        | CardUpdate::BotProposalChanged(_)
                        | CardUpdate::BotWorkChanged { .. }
                        | CardUpdate::BotRemoved { .. },
                    ) => {}
                    Ok(CardUpdate::Removed { thread_id, .. }) => {
                        seen.remove(&thread_id);
                        backoff.record_success(&thread_id);
                    }
                    Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        let Some(inner) = weak.upgrade() else { break };
                        let host = Host { inner };
                        seen.clear();
                        for card in host.inner.store.cards() {
                            if is_syncable_card(&card) {
                                seen.insert(card.id.clone(), SeenCard::of(&card));
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}
