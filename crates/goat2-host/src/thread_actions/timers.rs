//! The auto-settle sweep over the card index: at host start and then every
//! `HostOptions::auto_settle_sweep` (PRD part5/thread-actions.md proposes hourly; v1 swept every
//! minute, ThreadSettlementService.ts:949-954, and re-swept on events).
//!
//! The snooze wake timer (PRD section 4: one timer on the nearest `snoozedUntil` that tells the
//! screens) is the next P5-T slice: a wake must change a card field to give the card a new
//! `cardSeq` (the store publishes only real card changes), and lane C's C5-2c supplied that field,
//! `lastSnoozeWakeAt`. Until then the screens see a snooze run out from `snoozedUntil` and their
//! own clock, as v1's client did.

use std::sync::{Arc, Weak};
use std::time::Instant;

use goat2_contracts::{LogEvent, ThreadCard};

use super::rules::{self, CardTimes, now_ms};
use crate::core::{Host, Inner};

/// Start the sweep. Called from [Host::start].
pub(crate) fn start(host: &Host) {
    let weak = Arc::downgrade(&host.inner);
    let sweep = tokio::spawn(sweep_loop(weak));
    host.track(&sweep);
}

async fn sweep_loop(host: Weak<Inner>) {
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
pub(crate) async fn sweep(host: &Host, after: Option<std::time::Duration>) -> usize {
    let Some(after) = after else {
        return 0;
    };
    let started = Instant::now();
    let now = now_ms();
    let after_ms = i64::try_from(after.as_millis()).unwrap_or(i64::MAX);
    let due: Vec<(ThreadCard, i64)> = host
        .inner
        .store
        .cards()
        .into_iter()
        .filter_map(|card| {
            rules::resolve_auto_settlement_at(&card, &CardTimes::of(&card), now, Some(after_ms))
                .map(|at| (card, at))
        })
        .collect();
    let mut settled = 0;
    for (card, at) in due {
        if settle_quiet(host, &card, at, now) {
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

/// Settle one quiet thread from its index card alone (v1 `thread.auto-settle`).
///
/// The card the sweep read says the thread is idle with nothing open or queued
/// ([rules::is_auto_settlement_candidate]); every input, run start or request is a log line,
/// so a write conditional on that same card (epoch and `appliedSeq`) commits only while that
/// is still true. Nothing is read before the write: no actor is started and no fold is loaded.
/// The write itself passes through lane A's readiness check on a thread's first touch.
fn settle_quiet(host: &Host, card: &ThreadCard, at: i64, now: i64) -> bool {
    let id = &card.id;
    let fenced = host
        .inner
        .runtime
        .lock()
        .expect("runtime")
        .get(id)
        .is_some_and(|rt| rt.fenced);
    if fenced {
        return false;
    }
    let snapshot = crate::store::card_cursor(card);
    let change = match super::decide_auto_settle(card, &snapshot, at, now) {
        Ok(change) => change,
        Err(refusal) => {
            tracing::debug!(thread = %id, reason = %refusal.message, "automatic thread settlement skipped");
            return false;
        }
    };
    if change == goat2_contracts::ThreadChanged::default() {
        return false;
    }
    match host.append_if(
        id,
        &snapshot,
        vec![LogEvent::ThreadChanged(Box::new(change))],
    ) {
        Ok(Some(_)) => {
            // A live engine session stops as on a manual settle. Only a thread whose actor is
            // already running can hold one; no actor is started for this.
            host.send_if_live(id, crate::core::actor::Msg::Settled);
            true
        }
        // v1 logs and skips (ThreadSettlementService.ts:515-525); the next sweep looks again.
        Ok(None) => {
            tracing::debug!(thread = %id, "automatic thread settlement skipped: the thread changed");
            false
        }
        Err(err) => {
            tracing::warn!(thread = %id, %err, "automatic thread settlement could not be written");
            false
        }
    }
}
