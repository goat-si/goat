//! Expiry of an agent's own asks (owner I-5; v1 `goatclaw/DecisionInbox.ts:220-233` expire):
//! an open ask whose `expiresAt` passed is closed with outcome `expired`, and the asker is told
//! (an expired item means no, v1 `RoleTemplates.ts:54`). Expiry never approves. A person's
//! computer use card that outlived its run (`cua::desk::person_card_due`) expires the same way.

use goat2_contracts::RequestOutcome;

use crate::core::Host;
use crate::core::actor::{Msg, Resolution};

/// Close every open agent ask whose expiry passed. Returns how many were sent to their thread.
pub(crate) async fn sweep(host: &Host) -> usize {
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
            let now = chrono::Utc::now();
            let due: Vec<_> = open
                .into_iter()
                .filter(|r| {
                    (super::asks::is_agent_ask(r) && super::asks::expired(r))
                        || crate::cua::desk::person_card_due(&thread, r, active.as_ref(), now)
                })
                .map(|r| r.request_id)
                .collect();
            due.into_iter().map(move |id| (thread.clone(), id))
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

/// The expiry timer (`GuardOptions::expiry_tick`).
pub(crate) fn start(host: &Host) {
    let h = host.clone();
    let tick = host.options().bot_guards.expiry_tick;
    let task = tokio::spawn(async move {
        // The first sweep waits one tick, so host start reads nothing for it.
        let mut every = tokio::time::interval_at(tokio::time::Instant::now() + tick, tick);
        loop {
            every.tick().await;
            sweep(&h).await;
            Box::pin(super::escalation::sweep(&h)).await;
            if h.options().bot_proposals_enabled
                && let Err(err) = super::proposals::expire(&h).await
            {
                tracing::warn!(%err, "bot proposal expiry failed");
            }
        }
    });
    host.track(&task);
}
