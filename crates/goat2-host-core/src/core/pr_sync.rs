//! Headless thread pull request discovery & snapshot sync reactor.
//!
//! Ported from GOAT 1 `apps/server/src/orchestration-v2/ThreadPullRequestService.ts:492-555`
//! (@ `064e2b2814d`): discovers branch PRs without requiring a UI click, refreshes open linked PR
//! snapshots so sidebar/phone `ThreadCard.pullRequests` stays current, emits card refreshes, and
//! triggers immediate auto-settlement when a linked PR merges or closes.
//!
//! Guarded by `host.forge().can_discover_prs()` so isolated test hosts never spawn ambient `gh`.
//! Portions adapted from T3 Code @ `333cad380384dd42cf30c33c5cb95c57c404ca8b`.
//! Copyright (c) 2026 T3 Tools Inc.; MIT License.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Weak;
use std::time::{Duration, Instant};

use futures_util::stream::{self, StreamExt};
use goat2_contracts::{
    PullRequestRef, PullRequestState, ThreadCard, ThreadId, ThreadKind, ThreadStatus,
};
use tokio::sync::broadcast;

use super::{Host, Inner};
use crate::api::CardUpdate;

const SWEEP_INTERVAL: Duration = Duration::from_secs(60);
const SYNC_CONCURRENCY: usize = 4;
const SETTLED_BACKFILL_LIMIT: usize = 50;
const BASE_BACKOFF: Duration = Duration::from_secs(60);
const MAX_BACKOFF: Duration = Duration::from_secs(600);

mod linked;
use goat2_host_ports::core::pr_sync_rechecks as rechecks;
use rechecks::BackfillQueue;
pub(crate) use rechecks::SweepPolicy;
#[cfg(test)]
use rechecks::{FingerprintCadence, NoPrRechecks, ProbeCursor};

fn event_refresh(old: Option<&SeenCard>, next: &SeenCard) -> Option<bool> {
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

fn spawn_sweep(
    future: impl std::future::Future<Output = ()> + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(future)
}

fn sweep_work(pending: Vec<ThreadId>, targets: Vec<ThreadId>) -> (Vec<ThreadId>, Vec<ThreadId>) {
    (pending, targets)
}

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

/// Automatic discovery skips child work; an explicit per-thread read remains available.
/// GOAT 1 `ThreadPullRequestService.ts:155-160` excludes subagent children from sweeps.
fn is_periodic_card(card: &ThreadCard) -> bool {
    is_syncable_card(card) && card.kind != ThreadKind::Worker && card.parent.is_none()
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
    if refresh && let Some(card) = host.inner.store.card(thread_id) {
        let mut policy = host
            .inner
            .forge
            .lock_pr_sync_policy()
            .expect("PR sync policy");
        if let Some(key) = discovery_key(&card) {
            policy.no_pr.reset(&key);
        }
        policy.fingerprints.reset(thread_id);
    }
    sync_thread_parts(host, thread_id, refresh, true, true)
        .await
        .result()
}

/// What one thread's sync did: discovery and the linked pull request refresh report separately.
#[derive(Debug, Default)]
struct Parts {
    changed: bool,
    discovery_err: Option<String>,
    refresh_err: Option<String>,
}

impl Parts {
    fn merge(&mut self, other: Parts) {
        self.changed |= other.changed;
        self.discovery_err = self.discovery_err.take().or(other.discovery_err);
        self.refresh_err = self.refresh_err.take().or(other.refresh_err);
    }

    /// A linked refresh failure fails the sync; a discovery failure only when nothing changed.
    fn result(self) -> Result<bool, String> {
        if let Some(err) = self.refresh_err {
            return Err(err);
        }
        match self.discovery_err {
            Some(err) if !self.changed => Err(err),
            _ => Ok(self.changed),
        }
    }
}

async fn sync_thread_parts(
    host: &Host,
    thread_id: &ThreadId,
    refresh: bool,
    discover: bool,
    refresh_linked: bool,
) -> Parts {
    let mut parts = Parts::default();
    let Some(card) = host.inner.store.card(thread_id) else {
        return parts;
    };
    if !is_syncable_card(&card) {
        return parts;
    }
    if discover
        && let Some(cwd_path) = crate::worktree::wiring::resolve_thread_cwd(&card)
            .await
            .ok()
            .map(PathBuf::from)
        && host.forge().can_discover_prs()
    {
        match host
            .forge()
            .discover_branch_prs(
                &card.id,
                &cwd_path,
                None,
                card.created_at.as_ref().map(|t| t.0.as_str()),
                refresh,
            )
            .await
        {
            Ok(discovered_changed) => {
                if discovered_changed {
                    parts.changed = true;
                    finish(host, &card.id, true, false).await;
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
                parts.discovery_err = Some(err.to_string());
            }
        }
    }
    if refresh_linked {
        for (_, linked) in linked::sync_linked(host, std::slice::from_ref(thread_id)).await {
            parts.merge(linked);
        }
    }
    parts
}

/// Refresh the thread's card after its pull requests changed, and settle it at once when a linked
/// pull request merged or closed (`terminal`: a read found one merged or closed).
async fn finish(host: &Host, thread_id: &ThreadId, changed: bool, terminal: bool) {
    if changed {
        host.refresh_pr_card(thread_id);
    }
    if (changed || terminal)
        && host.forge().linked_thread_prs(thread_id).iter().any(|l| {
            matches!(
                l.summary.state,
                PullRequestState::Merged | PullRequestState::Closed
            )
        })
    {
        crate::thread_actions::timers::settle_thread_if_due(host, thread_id).await;
        // P5-07 worktree_on_merge: a merged pull request asks the cleanup for a pass (its rules,
        // preview and safety checks decide; a clean, idle worktree of that branch may go).
        let merged = host
            .forge()
            .linked_thread_prs(thread_id)
            .iter()
            .any(|l| l.summary.state == PullRequestState::Merged);
        if merged
            && crate::worktree::cleanup_run::rules(&host.inner.settings.get())
                .is_some_and(|r| r.worktree_on_merge)
        {
            host.inner.forge.storage_cleanup().request_sweep();
        }
    }
}

/// Collect startup backfill targets: all unsettled syncable threads plus up to 50 most-recent
/// settled threads (v1 `ThreadPullRequestService.ts` backfill policy).
fn collect_backfill_targets(host: &Host) -> Vec<ThreadId> {
    let mut unsettled = Vec::new();
    let mut settled = Vec::new();
    for card in host.inner.store.cards() {
        if !is_periodic_card(&card) {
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
        if !is_periodic_card(&card) {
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
    run_batch(host, targets, refresh, None, refresh, false).await
}

/// GOAT 1 `ThreadPullRequestService.ts:213-246`: a project/worktree/branch is one discovery group.
fn discovery_key(card: &ThreadCard) -> Option<String> {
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

fn card_idle(card: &ThreadCard) -> Duration {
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

struct SweepMember {
    id: ThreadId,
    can_discover: bool,
    matching: bool,
    linked: bool,
    idle: Duration,
    active: bool,
}

async fn periodic_plan(
    host: &Host,
    targets: Vec<ThreadId>,
    refresh: bool,
    force_discover: bool,
    lifecycle_only: bool,
    now: Instant,
) -> Vec<(ThreadId, bool, bool)> {
    let mut groups: HashMap<String, Vec<SweepMember>> = HashMap::new();
    for id in targets {
        let Some(card) = host.inner.store.card(&id) else {
            continue;
        };
        if !is_syncable_card(&card) {
            continue;
        }
        let key = discovery_key(&card);
        let prs = host.forge().linked_thread_prs(&id);
        let linked = prs
            .iter()
            .any(|entry| entry.summary.state == PullRequestState::Open);
        let branch = card
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.branch.as_deref());
        let matching = branch.is_some_and(|branch| {
            prs.iter().any(|entry| {
                entry.summary.state == PullRequestState::Open && entry.summary.head_branch == branch
            })
        });
        let idle = card_idle(&card);
        let active = card.active_run_id.is_some() || idle < Duration::from_secs(30 * 60);
        if key.is_none() && !linked {
            continue;
        }
        let can_discover = key.is_some() && is_periodic_card(&card);
        let key = key.unwrap_or_else(|| format!("missing-cwd:{}", id.as_str()));
        groups.entry(key).or_default().push(SweepMember {
            id,
            can_discover,
            matching,
            linked,
            idle,
            active,
        });
    }
    // Read HEAD/upstream locally once per empty group. A commit or push made outside GOAT can
    // otherwise leave a negative result hidden until its long backoff expires.
    let mut probes: Vec<_> = groups
        .iter()
        .filter_map(|(key, members)| {
            if force_discover
                || lifecycle_only
                || members.iter().any(|member| member.matching)
                || !members.iter().any(|member| member.can_discover)
            {
                return None;
            }
            let card = host.inner.store.card(&members.first()?.id)?;
            Some((
                key.clone(),
                PathBuf::from(crate::worktree::wiring::thread_cwd_candidate(&card)?),
            ))
        })
        .collect();
    probes.sort_by(|a, b| a.0.cmp(&b.0));
    let keys: Vec<_> = probes.iter().map(|(key, _)| key.clone()).collect();
    let chosen: HashSet<_> = host
        .inner
        .forge
        .lock_pr_sync_policy()
        .expect("PR sync policy")
        .probes
        .select(&keys)
        .into_iter()
        .collect();
    probes.retain(|(key, _)| chosen.contains(key));
    let revisions: Vec<_> = stream::iter(probes.into_iter().map(|(key, cwd)| async move {
        let revision = host.forge().discovery_revision(&cwd).await;
        (key, cwd, revision)
    }))
    .buffer_unordered(SYNC_CONCURRENCY)
    .collect()
    .await;
    let mut policy = host
        .inner
        .forge
        .lock_pr_sync_policy()
        .expect("PR sync policy");
    for (key, cwd, revision) in revisions {
        if policy.no_pr.observe_revision(&key, revision) {
            host.forge().invalidate_discovery_cache_silent(&cwd, None);
        }
    }
    if !force_discover && !lifecycle_only {
        policy.no_pr.reads.retain(|key, _| groups.contains_key(key));
        policy
            .no_pr
            .revisions
            .retain(|key, _| groups.contains_key(key));
        let live: HashSet<_> = groups
            .values()
            .flat_map(|members| members.iter().map(|member| member.id.clone()))
            .collect();
        policy.fingerprints.reads.retain(|id, _| live.contains(id));
    }
    let candidates: Vec<_> = groups
        .iter()
        .filter(|(_, members)| {
            members.iter().any(|member| member.can_discover)
                && members.iter().all(|member| !member.matching)
        })
        .map(|(key, members)| {
            (
                key.clone(),
                members
                    .iter()
                    .map(|member| member.idle)
                    .min()
                    .unwrap_or_default(),
            )
        })
        .collect();
    let selected = if lifecycle_only {
        HashSet::new()
    } else if refresh {
        candidates.iter().map(|(key, _)| key.clone()).collect()
    } else {
        policy.no_pr.select(now, &candidates)
    };
    let mut plans = Vec::new();
    for (key, members) in groups {
        let any_matching = members.iter().any(|member| member.matching);
        if any_matching {
            policy.no_pr.reset(&key);
        }
        for member in members {
            let discover = !lifecycle_only
                && member.can_discover
                && (force_discover
                    || if any_matching {
                        !member.matching
                    } else {
                        selected.contains(&key)
                    });
            let due = member.linked
                && policy
                    .fingerprints
                    .take_if_due(&member.id, now, member.active);
            let refresh_linked = member.linked && (refresh || due);
            if discover || refresh_linked {
                plans.push((member.id, discover, refresh_linked));
            }
        }
    }
    plans
}

async fn run_batch(
    host: &Host,
    targets: Vec<ThreadId>,
    refresh: bool,
    mut backoff: Option<&mut BackoffState>,
    force_discover: bool,
    lifecycle_only: bool,
) -> usize {
    let now = Instant::now();
    let filtered: Vec<ThreadId> = targets
        .into_iter()
        .filter(|tid| backoff.as_ref().is_none_or(|b| !b.is_backed_off(tid, now)))
        .collect();
    let plans = periodic_plan(host, filtered, refresh, force_discover, lifecycle_only, now).await;
    if refresh {
        let mut cleared = HashSet::new();
        for (tid, discover, _) in &plans {
            if *discover
                && let Some(card) = host.inner.store.card(tid)
                && let Some(cwd) = crate::worktree::wiring::thread_cwd_candidate(&card)
                && cleared.insert(cwd.clone())
            {
                host.forge()
                    .invalidate_discovery_cache_silent(std::path::Path::new(&cwd), None);
            }
        }
    }
    // Discovery runs per thread; then every due thread's linked pull requests are refreshed in one
    // host-wide batch, so the same pull request is asked once (linked::sync_linked).
    let discover: Vec<ThreadId> = plans
        .iter()
        .filter(|(_, discover, _)| *discover)
        .map(|(tid, _, _)| tid.clone())
        .collect();
    let mut parts: HashMap<ThreadId, Parts> = stream::iter(discover.into_iter().map(|tid| {
        let host = host.clone();
        async move {
            let parts = sync_thread_parts(&host, &tid, false, true, false).await;
            (tid, parts)
        }
    }))
    .buffer_unordered(SYNC_CONCURRENCY)
    .collect()
    .await;
    let due: Vec<ThreadId> = plans
        .iter()
        .filter(|(_, _, refresh_linked)| *refresh_linked)
        .map(|(tid, _, _)| tid.clone())
        .collect();
    for (tid, linked) in linked::sync_linked(host, &due).await {
        parts.entry(tid).or_default().merge(linked);
    }
    let results: Vec<(ThreadId, Result<bool, String>)> = plans
        .into_iter()
        .map(|(tid, _, _)| {
            let result = parts.remove(&tid).unwrap_or_default().result();
            (tid, result)
        })
        .collect();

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
                host.inner
                    .forge
                    .lock_pr_sync_policy()
                    .expect("PR sync policy")
                    .fingerprints
                    .reset(&tid);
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
    let (mut card_rx, mut inv_rx, mut discovery_rx, mut seen, mut backfill) = {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let host = Host { inner };
        let rx = host.inner.cards_tx.subscribe();
        let inv_rx = host.forge().subscribe_invalidations();
        let discovery_rx = host.forge().subscribe_discovery_invalidations();
        let mut seen = HashMap::new();
        for card in host.inner.store.cards() {
            if is_syncable_card(&card) {
                seen.insert(card.id.clone(), SeenCard::of(&card));
            }
        }
        let mut queue = BackfillQueue::default();
        for id in collect_backfill_targets(&host) {
            if let Some(card) = host.inner.store.card(&id)
                && is_settled_card(&card)
                && let Some(key) = discovery_key(&card)
            {
                queue.insert(key, id);
            }
        }
        (rx, inv_rx, discovery_rx, seen, queue)
    };

    let mut backoff = BackoffState::default();
    let mut sweep: Option<tokio::task::JoinHandle<()>> = None;

    let mut interval = goat2_host_kit::util::interval_after(SWEEP_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = interval.tick() => {
                let Some(inner) = weak.upgrade() else { break };
                if sweep.as_ref().is_some_and(|task| !task.is_finished()) { continue; }
                let host = Host { inner };
                let targets = collect_sweep_targets(&host);
                let pending: Vec<_> = backfill.take(4).into_iter().flat_map(|(_, ids)| ids).collect();
                let (pending, targets) = sweep_work(pending, targets);
                sweep = Some(spawn_sweep(async move {
                    if pending.is_empty() { let _ = run_batch(&host, targets, false, None, false, false).await; }
                    else {
                        let _ = run_batch(&host, targets, false, None, false, true).await;
                        let _ = run_batch(&host, pending, false, None, true, false).await;
                    }
                }));
            }
            invalidated = discovery_rx.recv() => {
                if let Ok(cwd) = invalidated && let Some(inner) = weak.upgrade() {
                    let host = Host { inner };
                    let canonical = std::fs::canonicalize(&cwd).unwrap_or(cwd);
                    let mut targets = Vec::new();
                    {
                        let mut policy = host.inner.forge.lock_pr_sync_policy().expect("PR sync policy");
                        for card in host.inner.store.cards() {
                            if !is_periodic_card(&card) { continue; }
                            let Some(candidate) = crate::worktree::wiring::thread_cwd_candidate(&card) else { continue };
                            let path = std::fs::canonicalize(&candidate).unwrap_or_else(|_| PathBuf::from(candidate));
                            if path != canonical { continue; }
                            if let Some(key) = discovery_key(&card) { policy.no_pr.reset(&key); }
                            policy.fingerprints.reset(&card.id);
                            backoff.record_success(&card.id);
                            targets.push(card.id);
                        }
                    }
                    // Awaited here because it updates the loop's own backoff. Bounded: only the
                    // threads whose checkout is this folder, one discovery per branch group (four
                    // at a time), one linked batch, and every forge helper request has its own
                    // timeout, as for the card events below, which are awaited the same way.
                    let _ = run_batch(&host, targets, false, Some(&mut backoff), true, false).await;
                }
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
                        let should_sync = event_refresh(prev.as_ref(), &next)
                            .filter(|refresh| is_periodic_card(&card) || *refresh);
                        if let Some(refresh) = should_sync
                            && let Some(inner) = weak.upgrade()
                        {
                            let host = Host { inner };
                            if let Some(key) = discovery_key(&card) {
                                let mut policy = host.inner.forge.lock_pr_sync_policy().expect("PR sync policy");
                                policy.no_pr.reset(&key);
                                policy.fingerprints.reset(&card.id);
                            }
                            match sync_thread_now(&host, &card.id, refresh).await {
                                Ok(_) => backoff.record_success(&card.id),
                                Err(_) => backoff.record_failure(&card.id, Instant::now()),
                            }
                        }
                    }
                    // Explicitly ignore CardUpdate::Refreshed so our own refresh_pr_card never loops.
                    Ok(
                        CardUpdate::Refreshed(_)
                        | CardUpdate::RefreshedMany(_)
                        | CardUpdate::BotChanged(_)
                        | CardUpdate::BotProposalChanged(_)
                        | CardUpdate::BotWorkChanged { .. }
                        | CardUpdate::ProactiveChanged { .. }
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
    if let Some(task) = sweep {
        task.abort();
    }
}

#[cfg(test)]
mod tests;
