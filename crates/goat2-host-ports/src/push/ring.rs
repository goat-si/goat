//! Which published log lines ring the phone doorbell (moved from goat2-host-core publish_inner
//! for host-core-src-lines, behavior unchanged).

use super::{
    doorbell::{Doorbell, DoorbellEvent},
    sign::PushKind,
};
use goat2_contracts::{
    LogEvent, LogLine, NotifyKind, RequestKind, RequestOpened, RunOutcome, ThreadCard, ThreadId,
    ThreadKind,
};

/// Rings for live lines of the card's thread: a bot's result notice (BotReply), a top-level
/// thread's finished or failed run (TurnCompleted / TurnFailed) and an open request (NeedsYou;
/// never a usage limit). quiet_or_archived silences replies and turns. A child thread's request
/// rings only when child_request_rings says the engine callback will not route it.
pub fn ring_for_lines(
    doorbell: &Doorbell,
    id: &ThreadId,
    card: &ThreadCard,
    lines: &[LogLine],
    quiet_or_archived: bool,
    child_request_rings: impl Fn(&RequestOpened) -> bool,
) {
    let bot = card.kind == ThreadKind::Bot;
    let bot_id = card.bot_id.as_ref().map(|b| b.as_str().to_owned());
    for line in lines {
        match &line.event {
            LogEvent::RunStarted(_) => doorbell.note_run_started(id),
            LogEvent::UserNotified(n)
                if bot && !quiet_or_archived && n.kind == NotifyKind::Result =>
            {
                doorbell.ring(DoorbellEvent::new(
                    PushKind::BotReply,
                    id.clone(),
                    bot_id.clone(),
                ));
            }
            LogEvent::RunFinished(done)
                if !bot
                    && card.parent.is_none()
                    && !quiet_or_archived
                    && matches!(done.outcome, RunOutcome::Completed | RunOutcome::Failed) =>
            {
                let kind = if done.outcome == RunOutcome::Failed {
                    PushKind::TurnFailed
                } else {
                    PushKind::TurnCompleted
                };
                let mut ev = DoorbellEvent::new(kind, id.clone(), bot_id.clone());
                ev.turn_duration_ms = doorbell.take_run_duration_ms(id);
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
                doorbell.ring(ev);
            }
            _ => {}
        }
    }
}
