//! Expiry of an agent's own asks (owner I-5; v1 `goatclaw/DecisionInbox.ts:220-233` expire):
//! an open ask whose `expiresAt` passed is closed with outcome `expired`, and the asker is told
//! (an expired item means no, v1 `RoleTemplates.ts:54`). Expiry never approves. A person's
//! computer use card that outlived its run (`cua::desk::person_card_due`) expires the same way.
//!
//! The tick is armed only while some thread has an open ask or a pending escalation body is on
//! disk (Perf-R8): every ask this sweeps shows in its card's `open_asks`, and a body without one
//! (a crash between writing it and opening its request, or between resolving and deleting it) is
//! still swept. With bot proposals on it ticks as before (they expire on their own clock).

use std::collections::HashSet;

use goat2_contracts::{RequestOutcome, ThreadId};
use tokio::sync::broadcast::error::RecvError;

use crate::api::CardUpdate;
use crate::core::Host;
use crate::core::actor::{Msg, Resolution};

/// Close every open agent ask whose expiry passed. Returns how many were sent to their thread.
pub async fn sweep(host: &Host) -> usize {
    let due: Vec<_> = host
        .store()
        .cards()
        .into_iter()
        // Only threads whose card shows an open ask can hold one: idle threads are never folded
        // (start time must not grow with them, core test host_start_reads_no_log_of_an_idle_thread).
        .filter(|c| c.open_asks > 0)
        .filter_map(|c| host.store().fold(&c.id).map(|f| (c.id, f.open_requests)))
        .flat_map(|(thread, open)| {
            let active = host.runtime_of(&thread).and_then(|rt| rt.active_run);
            let now = goat2_engine_api::time::now_ms();
            open.into_iter()
                .filter(|r| {
                    (super::asks::is_agent_ask(r) && super::asks::expired(r))
                        || crate::cua::desk::person_card_due(&thread, r, active.as_ref(), now)
                })
                .map(|r| (thread.clone(), r.request_id))
                .collect::<Vec<_>>()
        })
        .collect();
    let mut sent = 0;
    for (thread, request_id) in due {
        let resolution = Resolution {
            request_id,
            outcome: RequestOutcome::Expired,
            option_id: None,
            text: Some("expired unanswered".to_owned()),
            answers: None,
            answered_by: None,
        };
        match crate::core::commands::ask(host, &thread, |tx| Msg::Resolve(resolution, tx)).await {
            Ok(()) => sent += 1,
            Err(err) => tracing::warn!(%thread, err = %err.message, "expired ask not closed"),
        }
    }
    sent
}

/// Threads whose card shows an open ask.
fn open_ask_threads(host: &Host) -> HashSet<ThreadId> {
    host.store()
        .cards()
        .into_iter()
        .filter(|c| c.open_asks > 0)
        .map(|c| c.id)
        .collect()
}

/// A pending escalation body is on disk ([super::escalation::sweep] expires and removes them).
fn escalations_pending(host: &Host) -> bool {
    std::fs::read_dir(host.options().data_dir.join("bot/pending_escalations")).is_ok_and(|dir| {
        dir.flatten()
            .any(|e| e.path().extension().is_some_and(|x| x == "json"))
    })
}

/// The expiry timer (`GuardOptions::expiry_tick`), armed while a thread has an open ask.
pub fn start(host: &Host) {
    let h = host.clone();
    let tick = host.options().bot_guards.expiry_tick;
    // Subscribed before the first look, so no change between the two is missed.
    let mut cards = host.inner.cards_tx.subscribe();
    let task = tokio::spawn(async move {
        let always = h.options().bot_proposals_enabled;
        let mut asking = open_ask_threads(&h);
        let mut escalations = escalations_pending(&h);
        // The first sweep waits one tick, so host start folds nothing for it.
        let mut sweep_at: Option<tokio::time::Instant> = None;
        loop {
            let armed = always || escalations || !asking.is_empty();
            sweep_at =
                armed.then(|| sweep_at.unwrap_or_else(|| tokio::time::Instant::now() + tick));
            tokio::select! {
                () = sleep_until_armed(sweep_at), if sweep_at.is_some() => sweep_at = None,
                () = h.inner.expiry_wake.notified() => {
                    escalations = escalations_pending(&h);
                    continue;
                }
                update = cards.recv() => {
                    match update {
                        // Changed comes in cardSeq order and says whether asks are open.
                        Ok(CardUpdate::Changed(card)) => {
                            if card.open_asks > 0 {
                                asking.insert(card.id.clone());
                            } else {
                                asking.remove(&card.id);
                            }
                        }
                        // A refresh can be older than a Changed sent meanwhile: it may only add.
                        Ok(CardUpdate::Refreshed(card)) => {
                            if card.open_asks > 0 {
                                asking.insert(card.id.clone());
                            }
                        }
                        Ok(CardUpdate::Removed { thread_id, .. }) => {
                            asking.remove(&thread_id);
                        }
                        Ok(CardUpdate::Reset(_)) | Err(RecvError::Lagged(_)) => {
                            asking = open_ask_threads(&h);
                        }
                        Ok(_) => {}
                        Err(RecvError::Closed) => return,
                    }
                    continue;
                }
            }
            h.inner
                .expiry_passes
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            sweep(&h).await;
            Box::pin(super::escalation::sweep(&h)).await;
            escalations = escalations_pending(&h);
            // A stale refresh may have added a thread whose last ask closed since: keep only the
            // threads whose card in the store still shows an open ask.
            asking.retain(|id| h.store().card(id).is_some_and(|c| c.open_asks > 0));
            if h.options().bot_proposals_enabled
                && let Err(err) = super::proposals::expire(&h).await
            {
                tracing::warn!(%err, "bot proposal expiry failed");
            }
        }
    });
    host.track(&task);
}

/// Sleeps until an armed deadline; an unarmed one never fires (its select arm is also disabled).
async fn sleep_until_armed(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}
