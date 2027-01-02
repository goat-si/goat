//! The auto-settle sweep over the card index: [STARTUP_SWEEP_DELAY] after host start and then every
//! `HostOptions::auto_settle_sweep` (PRD part5/thread-actions.md proposes hourly; v1 swept every
//! minute, ThreadSettlementService.ts:949-954, and re-swept on events).
//!
//! The snooze wake timer ([wake_loop]): one task on the nearest `snoozedUntil` (PRD section 4)
//! that retires an expired snooze with a card change every subscriber sees.

use std::sync::{Arc, Weak};
use std::time::Instant;

use goat2_contracts::{LogEvent, ThreadCard, ThreadId};

use super::rules::{self, AutoSettlePolicy, CardTimes, now_ms};
use crate::core::{Host, Inner};

/// How long after [Host::start] the first auto-settle pass runs, unless a quiet time under one day
/// (v1's minimum, only reachable through `GOAT2_AUTO_SETTLE_AFTER_SECS`) asks for it right away.
const STARTUP_SWEEP_DELAY: std::time::Duration = std::time::Duration::from_secs(30);
const ONE_DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Start the sweep. Called from [Host::start].
pub(crate) fn start(host: &Host) {
    let weak = Arc::downgrade(&host.inner);
    let sweep = tokio::spawn(sweep_loop(weak.clone()));
    host.track(&sweep);
    let wakes = tokio::spawn(wake_loop(weak));
    host.track(&wakes);
}

async fn sweep_loop(host: Weak<Inner>) {
    // P4-B: the start-up pass (a scan of every card) waits out the clients' first loads.
    let short = host
        .upgrade()
        .and_then(|inner| inner.opts.auto_settle_after)
        .is_some_and(|after| after < ONE_DAY);
    if !short {
        tokio::time::sleep(STARTUP_SWEEP_DELAY).await;
    }
    loop {
        let Some(inner) = host.upgrade() else { return };
        let host_ref = Host { inner };
        let every = host_ref.inner.opts.auto_settle_sweep;
        sweep(&host_ref, host_ref.inner.opts.auto_settle_after).await;
        drop(host_ref);
        tokio::time::sleep(every).await;
    }
}

/// One pass over the card index: every card v1 would settle by inactivity is settled
/// ([settle_quiet], v1 `thread.auto-settle` with the card as its snapshot).
/// Also performs best-effort pruning of expired 7-day thread soft-delete receipts and snapshots.
pub(crate) async fn sweep(host: &Host, after: Option<std::time::Duration>) -> usize {
    let now = now_ms();
    let data_dir = host.inner.opts.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        let _guard = super::RECEIPTS_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        super::prune_expired_delete_receipts(&data_dir, now)
    })
    .await
    {
        Ok(Ok(pruned)) if pruned > 0 => {
            tracing::info!(pruned, "pruned expired thread delete receipts");
        }
        Ok(Ok(_)) => {}
        Ok(Err(err)) => {
            tracing::warn!(%err, "failed to prune expired thread delete receipts during sweep");
        }
        Err(err) => {
            tracing::warn!(%err, "expired thread delete receipt prune task failed");
        }
    }
    // Threads whose receipts expired (or that went away otherwise) lose their artifact links;
    // the artifacts stay. Also runs at host start, as this sweep does.
    host.detach_gone_artifact_threads_async().await;

    let settings = host.inner.settings.get();
    let policy = AutoSettlePolicy {
        after_ms: after.map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
        on_merge: settings.sidebar_auto_settle_on_merge,
        keep_pull_requests: settings.sidebar_auto_settle_keep_pull_requests,
    };
    let started = Instant::now();
    // Fast unlocked pre-filter to skip obviously ineligible cards (already settled, archived,
    // pinned, busy, bot); every candidate is then re-read and committed atomically under
    // pr_watch_lock + forge.thread_prs_save_lock + store.append_decided.
    // Only linked PRs can settle a thread before its inactivity deadline. Keep the
    // authoritative decision under the locks, but avoid verifying every young idle log.
    let linked: std::collections::HashSet<_> =
        host.forge().linked_thread_ids().into_iter().collect();
    let candidates: Vec<ThreadId> = host
        .inner
        .store
        .cards()
        .into_iter()
        .filter(|card| {
            card.settled_at.is_none()
                && (linked.contains(&card.id)
                    || rules::resolve_auto_settlement_at_with_policy(
                        card,
                        &CardTimes::of(card),
                        now,
                        policy,
                    )
                    .is_some())
        })
        .map(|card| card.id)
        .collect();
    let mut settled = 0;
    for id in candidates {
        if try_settle_thread(host, &id, policy, now).await {
            settled += 1;
        }
    }
    let took = started.elapsed();
    if took >= crate::stall::STALL_THRESHOLD {
        host.inner.stall.record(
            "auto_settle_sweep",
            took.as_millis() as u64,
            serde_json::json!({ "settled": settled }),
        );
    }
    settled
}

/// Check a single thread immediately for PR merge/close or inactivity auto-settlement (called when
/// PR state updates to merged/closed or an explicit watch ends).
pub(crate) async fn settle_thread_if_due(host: &Host, thread_id: &ThreadId) -> bool {
    let settings = host.inner.settings.get();
    let policy = AutoSettlePolicy {
        after_ms: host
            .inner
            .opts
            .auto_settle_after
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
        on_merge: settings.sidebar_auto_settle_on_merge,
        keep_pull_requests: settings.sidebar_auto_settle_keep_pull_requests,
    };
    try_settle_thread(host, thread_id, policy, now_ms()).await
}

/// Atomically evaluate and commit auto-settlement for one thread against its authoritative
/// durable card, full persisted PR link set (not truncated to the 32-item wire cap), and live
/// PR watch state. Holding `pr_watch_lock` + `forge.thread_prs_save_lock` across
/// `store.append_decided` ensures concurrent watch registration, PR link/unlink, or PR discovery
/// can never race settlement commit.
async fn try_settle_thread(host: &Host, id: &ThreadId, policy: AutoSettlePolicy, now: i64) -> bool {
    let appended = match host
        .append_decided_with_pr_state(id, |card, prs, has_active_watch| {
            let fenced = host
                .inner
                .runtime
                .lock()
                .expect("runtime")
                .get(id)
                .is_some_and(|rt| rt.fenced.is_some());
            if fenced {
                return Vec::new();
            }
            let Some(at) = rules::resolve_auto_settlement_at_with_prs(
                card,
                &CardTimes::of(card),
                now,
                policy,
                prs,
                has_active_watch,
            ) else {
                return Vec::new();
            };
            let snapshot = crate::store::card_cursor(card);
            let change = match super::decide_auto_settle_with_watches(
                card,
                &snapshot,
                at,
                now,
                has_active_watch,
            ) {
                Ok(change) => change,
                Err(refusal) => {
                    tracing::debug!(
                        thread = %id,
                        reason = %refusal.message,
                        "automatic thread settlement skipped"
                    );
                    return Vec::new();
                }
            };
            if change == goat2_contracts::ThreadChanged::default() {
                return Vec::new();
            }
            vec![LogEvent::ThreadChanged(Box::new(change))]
        })
        .await
    {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(err) => {
            tracing::warn!(thread = %id, %err, "automatic thread settlement could not be written");
            false
        }
    };
    if appended {
        // A live engine session stops as on a manual settle. Only a thread whose actor is
        // already running can hold one; no actor is started for this.
        host.send_if_live(id, crate::core::actor::Msg::Settled);
        crate::projects::scripts::on_thread_settled(host, id.clone());
        let devices = host.devices().clone();
        let tid = id.clone();
        let device_cleanup = tokio::spawn(async move {
            devices.release_thread(tid.as_str()).await;
        });
        host.track(&device_cleanup);
    }
    appended
}

// ---------------------------------------------------------------------------- snooze wake timer

/// When a snooze runs out the host retires it as v1's mark-unread retires an expired one
/// (Orchestrator.ts:3166-3180): `snoozedUntil` and `snoozedAt` cleared, `lastSnoozeWakeAt` = the
/// expired `snoozedUntil` (lane C's card doc; v1's inactivity math reads the same instant,
/// ThreadSettlementService.ts:263-267). Being a card change, it reaches every subscriber (PRD
/// part5/thread-actions.md section 4: one host timer on the nearest `snoozedUntil`).
///
/// The timer follows the card broadcast (each thread's cards arrive in commit order, under the
/// per-thread publish lock), seeded from the card index at start and again after a lag; it never
/// reads a thread's log to decide. The write is conditional on the card it decided on, so an
pub(crate) use goat2_host_ports::thread_actions::timers_state::{
    DueUsageLimit, UsageLimitDue, UsageLimitResumes, Wakes, wake_change,
};

pub(crate) enum WakeResult {
    /// Written, or no longer needed.
    Done,
    /// Another write came first: the card the store holds now decides again.
    Raced,
    /// The write failed (store error): try again later.
    Retry,
}

/// Retire one expired snooze with a write conditional on that card.
pub(crate) fn wake(host: &Host, card: &ThreadCard) -> WakeResult {
    let Some(until) = card.snoozed_until.as_deref() else {
        return WakeResult::Done;
    };
    let fenced = host
        .inner
        .runtime
        .lock()
        .expect("runtime")
        .get(&card.id)
        .is_some_and(|rt| rt.fenced.is_some());
    if fenced {
        return WakeResult::Done;
    }
    let snapshot = crate::store::card_cursor(card);
    match host.append_timer_wake(
        &card.id,
        &snapshot,
        until,
        LogEvent::ThreadChanged(Box::new(wake_change(card, until))),
    ) {
        Ok(Some(_)) => WakeResult::Done,
        Ok(None) => WakeResult::Raced,
        Err(err) => {
            tracing::debug!(thread = %card.id, %err, "snooze wake could not be written");
            WakeResult::Retry
        }
    }
}

fn usage_limit_for_card(inner: &Inner, card: &ThreadCard) -> Option<UsageLimitDue> {
    if card.archived_at.is_some() || card.active_run_id.is_some() || card.needs_you.is_none() {
        return None;
    }
    let fold = inner.store.fold(&card.id)?;
    let req = crate::core::actor::usage_limit::active_usage_limit_request(&fold.open_requests)?;
    let base_ms = i64::try_from(inner.opts.usage_limit_recheck.as_millis()).unwrap_or(i64::MAX);
    let due_ms = crate::core::actor::usage_limit::usage_limit_due_ms(req, base_ms)?;
    Some((req.request_id.clone(), req.expires_at.clone(), due_ms))
}

async fn dispatch_auto_resume(
    host: &Host,
    entry: &DueUsageLimit,
) -> crate::core::actor::usage_limit::AutoResumeOutcome {
    let Some(tx) = host.actor(&entry.thread_id) else {
        return crate::core::actor::usage_limit::AutoResumeOutcome::Done;
    };
    let (reply, rx) = tokio::sync::oneshot::channel();
    if tx
        .send(crate::core::actor::Msg::AutoResumeUsageLimited {
            request_id: entry.request_id.clone(),
            reset_at: entry.reset_at.clone(),
            reply,
        })
        .is_err()
    {
        return crate::core::actor::usage_limit::AutoResumeOutcome::Retry;
    }
    rx.await
        .unwrap_or(crate::core::actor::usage_limit::AutoResumeOutcome::Retry)
}

/// The longest single wait of the wake timer (see [wake_loop]).
const WAKE_RECHECK: std::time::Duration = std::time::Duration::from_secs(30);

async fn wake_loop(host: Weak<Inner>) {
    let (mut rx, mut settings_rx, seed, initial_limits) = {
        let Some(inner) = host.upgrade() else { return };
        // Subscribe before reading the index: no change falls between the two.
        let cards_rx = inner.cards_tx.subscribe();
        let settings_rx = inner.settings.watch();
        let seed = inner.store.cards();
        let breaker =
            goat2_host_kit::auto_resume_breaker::AutoResumeBreaker::shared(&inner.opts.data_dir);
        if let Ok(Some(notice)) = breaker.reconcile_after_restart(now_ms(), Some(&inner.settings)) {
            tracing::warn!(
                crashed_resumes = notice.crashed_resumes,
                "{}",
                notice.message
            );
            if let Some(tid) = notice.thread_id.as_deref() {
                let tid = ThreadId::new(tid);
                let host_ref = Host {
                    inner: Arc::clone(&inner),
                };
                if let Ok(lines) = inner.store.append(
                    &tid,
                    vec![
                        goat2_host_ports::core::usage_limit::auto_resume_stopped_notice_event(
                            &notice,
                        ),
                    ],
                ) {
                    host_ref.publish(&tid, &lines);
                }
            }
        }
        let limits: Vec<_> = seed
            .iter()
            .map(|card| usage_limit_for_card(&inner, card))
            .collect();
        (cards_rx, settings_rx, seed, limits)
    };
    let mut auto_resume_enabled = settings_rx.borrow().auto_resume_limited_threads;
    let mut wakes = Wakes::default();
    let mut limit_resumes = UsageLimitResumes::default();
    for (card, limit) in seed.into_iter().zip(initial_limits) {
        limit_resumes.update(&card, limit);
        wakes.update(Arc::new(card));
    }
    loop {
        // Never one long sleep: tokio's clock stops while the Mac sleeps (CLOCK_UPTIME_RAW), so a
        // snooze or usage-limit reset ending during a closed lid would wake that much late. Each
        // wait is at most WAKE_RECHECK and the wall clock decides again.
        let next_due = match (
            wakes.next_due(),
            auto_resume_enabled
                .then(|| limit_resumes.next_due())
                .flatten(),
        ) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let sleep = next_due.map(|due| {
            let wait = u64::try_from(due.saturating_sub(now_ms())).unwrap_or(0);
            tokio::time::sleep(std::time::Duration::from_millis(wait).min(WAKE_RECHECK))
        });
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(crate::api::CardUpdate::Changed(card)) => {
                    let limit = host.upgrade().and_then(|inner| usage_limit_for_card(&inner, &card));
                    limit_resumes.update(&card, limit);
                    wakes.update(card);
                }
                Ok(crate::api::CardUpdate::Removed { thread_id, card_seq }) => {
                    limit_resumes.remove(&thread_id, card_seq);
                    wakes.remove(&thread_id, card_seq);
                }
                // Cards were missed (this receiver or the host's card relay fell behind): seed
                // again from the store, dropping threads deleted in the gap.
                Ok(crate::api::CardUpdate::Reset(_))
                | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let Some(inner) = host.upgrade() else { return };
                    let cards = inner.store.cards();
                    limit_resumes.reseed(cards.clone(), |card| usage_limit_for_card(&inner, card));
                    wakes.reseed(cards);
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
            changed = settings_rx.changed() => match changed {
                Ok(()) => {
                    let enabled = settings_rx.borrow_and_update().auto_resume_limited_threads;
                    if !auto_resume_enabled && enabled {
                        if let Some(inner) = host.upgrade() {
                            let _ = goat2_host_kit::auto_resume_breaker::AutoResumeBreaker::shared(&inner.opts.data_dir)
                                .reset_on_reenable();
                        }
                        limit_resumes.clear_retries();
                    }
                    auto_resume_enabled = enabled;
                }
                Err(_) => return,
            },
            () = async { sleep.expect("guarded").await }, if sleep.is_some() => {
                let Some(inner) = host.upgrade() else { return };
                let host_ref = Host { inner };
                let now = now_ms();
                // Retire expired snoozes first so auto-resume sees the retired snooze state.
                for card in wakes.due(now) {
                    match wake(&host_ref, &card) {
                        WakeResult::Retry => {
                            let failures = wakes.retry_later(&card.id, now);
                            if failures == 1 || failures % 10 == 0 {
                                tracing::warn!(thread = %card.id, failures, "snooze wake could not be written; retrying");
                            }
                        }
                        WakeResult::Done => wakes.settled(&card.id),
                        WakeResult::Raced => {
                            wakes.redecide(&card.id, host_ref.inner.store.card(&card.id));
                        }
                    }
                }
                if auto_resume_enabled {
                    for entry in limit_resumes.due(now) {
                        match dispatch_auto_resume(&host_ref, &entry).await {
                            crate::core::actor::usage_limit::AutoResumeOutcome::Done => {
                                limit_resumes.settled(&entry.thread_id);
                            }
                            crate::core::actor::usage_limit::AutoResumeOutcome::Skip => {
                                // Condition may change later (e.g. a temporary hold or another
                                // open request clears, or a newer card updates the tracker):
                                // back off cleanly instead of dropping or busy-looping.
                                limit_resumes.retry_later(&entry.thread_id, now);
                            }
                            crate::core::actor::usage_limit::AutoResumeOutcome::Retry => {
                                let failures = limit_resumes.retry_later(&entry.thread_id, now);
                                if failures == 1 || failures % 10 == 0 {
                                    tracing::warn!(
                                        thread = %entry.thread_id,
                                        failures,
                                        "usage-limit auto-resume failed; retrying"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
