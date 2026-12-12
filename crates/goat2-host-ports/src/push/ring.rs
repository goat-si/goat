//! Which published log lines ring the phone doorbell (moved from goat2-host-core publish_inner
//! for host-core-src-lines).
//!
//! Anti-spam rules (owner 2026-12-12): a finished or failed turn rings only for a top-level thread a person started
//! ([ThreadKind::User], no parent, not launched by another thread or a bot) and only when a person's own message woke
//! that run ([Wake::Human]); a schedule, a pull request or remote report, a child's report, an agent's message or a
//! goal continuation ends quietly. A bot's answer rings when a person or a child's report on their work woke it, not
//! for its own scheduled or system wakes. An ask that needs the person (never a usage limit) still rings everywhere.

use super::{
    doorbell::{Doorbell, DoorbellEvent},
    preview::alert_preview,
    sign::PushKind,
    wake::Wake,
};
use goat2_contracts::{
    InputId, LogEvent, LogLine, NotifyKind, RequestKind, RequestOpened, RunOutcome, ThreadCard,
    ThreadId, ThreadKind,
};

/// A thread a person started and owns: no parent, not launched by another thread, not a bot's work.
pub fn is_top_level_user_thread(card: &ThreadCard) -> bool {
    card.kind == ThreadKind::User
        && card.parent.is_none()
        && card.launched_by.is_none()
        && card.bot_work_kind.is_none()
}

/// Rings for live lines of the card's thread: a bot's result notice (BotReply), a top-level
/// thread's finished or failed run (TurnCompleted / TurnFailed) and an open request (NeedsYou;
/// never a usage limit), under the rules above. quiet_or_archived silences replies and turns. A
/// child thread's request rings only when child_request_rings says the engine callback will not
/// route it. Each alert carries the first line of its reply, failure or ask as its preview.
/// recall gives the wake of a run's inputs this host did not see accepted (queued before it
/// restarted; [super::wake::recall_wake]).
pub fn ring_for_lines(
    doorbell: &Doorbell,
    id: &ThreadId,
    card: &ThreadCard,
    lines: &[LogLine],
    quiet_or_archived: bool,
    child_request_rings: impl Fn(&RequestOpened) -> bool,
    recall: impl Fn(&[InputId]) -> Wake,
) {
    let bot = card.kind == ThreadKind::Bot;
    let top_level = is_top_level_user_thread(card);
    let bot_id = card.bot_id.as_ref().map(|b| b.as_str().to_owned());
    for line in lines {
        match &line.event {
            LogEvent::InputAccepted(accepted) => doorbell.wakes().input_accepted(accepted),
            LogEvent::InputDelivered(delivered) => doorbell.wakes().input_delivered(delivered),
            LogEvent::ItemCompleted(done) => doorbell.wakes().item_completed(done),
            LogEvent::RunStarted(started) => {
                doorbell.note_run_started(id);
                let (mut wake, unseen) = doorbell.wakes().take_inputs(&started.input_ids);
                // Read outside the tracker's lock: only after a restart, for the inputs it lost.
                if !unseen.is_empty() {
                    wake = wake.max(recall(&unseen));
                }
                doorbell.wakes().run_started(&started.run_id, wake);
            }
            // A host notice outside any run (run_id absent) is the host's own word to the person.
            LogEvent::UserNotified(n)
                if bot
                    && !quiet_or_archived
                    && n.kind == NotifyKind::Result
                    && n.run_id
                        .as_ref()
                        .is_none_or(|run| doorbell.wakes().wake(run) >= Wake::Child) =>
            {
                let mut ev = DoorbellEvent::new(PushKind::BotReply, id.clone(), bot_id.clone());
                ev.preview = alert_preview(&n.text);
                doorbell.ring(ev);
            }
            LogEvent::RunFinished(done)
                if !bot && matches!(done.outcome, RunOutcome::Completed | RunOutcome::Failed) =>
            {
                let duration = doorbell.take_run_duration_ms(id);
                if !top_level
                    || quiet_or_archived
                    || doorbell.wakes().wake(&done.run_id) != Wake::Human
                {
                    continue;
                }
                let failed = done.outcome == RunOutcome::Failed;
                let kind = if failed {
                    PushKind::TurnFailed
                } else {
                    PushKind::TurnCompleted
                };
                let mut ev = DoorbellEvent::new(kind, id.clone(), bot_id.clone());
                ev.turn_duration_ms = duration;
                let reason = done
                    .reason
                    .as_deref()
                    .filter(|_| failed)
                    .and_then(alert_preview);
                ev.preview = reason.or_else(|| doorbell.wakes().reply(&done.run_id));
                doorbell.ring(ev);
            }
            // Only direct-child turn requests are routed by the engine callback.
            // Runless requests and launched threads have no such callback.
            // Usage limits are strip-only and never ring a needs-you push.
            LogEvent::RequestOpened(request)
                if request.kind != RequestKind::UsageLimit
                    && (card.parent.is_none() || child_request_rings(request)) =>
            {
                let mut ev = DoorbellEvent::new(PushKind::NeedsYou, id.clone(), bot_id.clone());
                ev.request_id = Some(request.request_id.as_str().to_owned());
                ev.preview = alert_preview(&request.summary);
                doorbell.ring(ev);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "ring_tests.rs"]
mod tests;
