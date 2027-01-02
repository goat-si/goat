//! Expiry of an agent's own asks (owner I-5; v1 `goatclaw/DecisionInbox.ts:220-233` expire):
//! an open ask whose `expiresAt` passed is closed with outcome `expired`, and the asker is told
//! (an expired item means no, v1 `RoleTemplates.ts:54`). Expiry never approves. A person's
//! computer use card that outlived its run (`cua::desk::person_card_due`) expires the same way.

use goat2_contracts::RequestOutcome;
use goat2_host_kit::armed_timer::{dir_has_extension, rearm, sleep_until_armed};
use tokio::sync::broadcast::error::RecvError::{Closed, Lagged};

use crate::api::CardUpdate::Reset;
use crate::core::Host;
use crate::core::actor::{Msg, Resolution};

/// Close every open agent ask whose expiry passed. Returns how many were sent to their thread.
pub async fn sweep(host: &Host) -> usize {
    let due: Vec<_> = host
        .store()
        // Only threads whose card shows an open ask can hold one: idle threads are never folded
        // (start time must not grow with them, core test host_start_reads_no_log_of_an_idle_thread).
        .cards_where(&mut |c| c.open_asks > 0)
        .into_iter()
        .filter_map(|c| host.store().fold(&c.id).map(|f| (c.id, f.open_requests)))
        .flat_map(|(thread, open)| {
            let active = host.runtime_of(&thread).and_then(|rt| rt.active_run);
            let now = goat2_engine_api::time::now_ms();
            let hold_for_coord = super::routing::coordinator_waits_on_human(host, &thread);
            open.into_iter()
                .filter(|r| {
                    (super::asks::is_agent_ask(r)
                        && !hold_for_coord
                        && super::asks::expired_with_clock_freeze(
                            &thread,
                            r,
                            &host.options().data_dir,
                            now,
                        ))
                        || crate::cua::desk::person_card_due(&thread, r, active.as_ref(), now)
                })
                .map(|r| {
                    let item_id = super::decisions::item_id(&thread, &r);
                    (thread.clone(), r.request_id, item_id)
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let mut sent = 0;
    for (thread, request_id, item_id) in due {
        let resolution = Resolution {
            request_id,
            outcome: RequestOutcome::Expired,
            option_id: None,
            text: Some("expired unanswered".to_owned()),
            answers: None,
            answered_by: None,
        };
        match crate::core::commands::ask(host, &thread, |tx| Msg::Resolve(resolution, tx)).await {
            Ok(()) => {
                let _ = goat2_host_kit::question_lifecycle::QuestionClockFreeze::shared(
                    &host.options().data_dir,
                )
                .on_resolved(&item_id);
                sent += 1;
            }
            Err(err) => tracing::warn!(%thread, err = %err.message, "expired ask not closed"),
        }
    }
    sent
}

/// The expiry timer (`GuardOptions::expiry_tick`), armed while proposals are on, a card shows an
/// ask or an escalation body waits (Perf-R8). Events only arm it; after a pass the store decides.
pub fn start(host: &Host) {
    let open_deadlines: Vec<(String, i64)> = host
        .store()
        .cards_where(&mut |c| c.open_asks > 0)
        .into_iter()
        .filter_map(|c| host.store().fold(&c.id).map(|f| (c.id, f.open_requests)))
        .flat_map(|(tid, open)| super::asks::open_question_deadlines(&tid, &open))
        .collect();
    let _ =
        goat2_host_kit::question_lifecycle::QuestionClockFreeze::shared(&host.options().data_dir)
            .reattach(goat2_engine_api::time::now_ms(), &open_deadlines);
    let (h, tick) = (host.clone(), host.options().bot_guards.expiry_tick);
    let mut cards = host.inner.cards_tx.subscribe(); // before the first look: no change is missed
    let task = tokio::spawn(async move {
        let timer = &h.inner.bot.state().expiry;
        let dir = h.options().data_dir.join("bot/pending_escalations");
        let work = || {
            h.options().bot_proposals_enabled
                || dir_has_extension(&dir, "json")
                || h.store().any_card(&mut |c| c.open_asks > 0)
        };
        let (mut armed, mut sweep_at) = (work(), None); // the first sweep waits one tick
        loop {
            sweep_at = rearm(sweep_at, armed, tick);
            tokio::select! {
                () = sleep_until_armed(sweep_at), if sweep_at.is_some() => sweep_at = None,
                () = timer.woken() => { armed = true; continue; } // an escalation body was written
                update = cards.recv() => match update {
                    Ok(Reset(_)) | Err(Lagged(_)) => { armed = work(); continue; }
                    Err(Closed) => return,
                    Ok(update) => { armed |= update.cards().iter().any(|c| c.open_asks > 0); continue; }
                },
            }
            timer.pass();
            sweep(&h).await;
            Box::pin(super::escalation::sweep(&h)).await;
            if h.options().bot_proposals_enabled
                && let Err(err) = super::proposals::expire(&h).await
            {
                tracing::warn!(%err, "bot proposal expiry failed");
            }
            armed = work();
        }
    });
    host.track(&task);
}
