//! Which published log lines ring the phone doorbell (moved from goat2-host-core publish_inner
//! for host-core-src-lines).
//!
//! Anti-spam rules (owner 2026-12-12): a finished or failed turn rings only for a top-level thread a person started
//! ([ThreadKind::User], no parent, not launched by another thread or a bot) and only when a person's own message woke
//! that run ([Wake::Human]); a schedule, a pull request or remote report, a child's report, an agent's message or a
//! goal continuation ends quietly. A bot's answer rings when a person or a child's report on their work woke it, not
//! for its own scheduled or system wakes. A routine rings when it fails, and when it succeeds only under the important
//! updates policy ([ring_for_routine]). A stalled worker rings once per notice of the watchdog. An ask that needs the person (never a usage limit) still rings everywhere.

use super::{
    content::AlertContent,
    doorbell::{Doorbell, DoorbellEvent},
    sign::PushKind,
    wake::Wake,
};
use goat2_contracts::{
    LogEvent, LogLine, NotifyKind, PhoneAlertDetail, RequestKind, RequestOpened, RunId, RunOutcome,
    ThreadCard, ThreadId, ThreadKind,
};
use goat2_host_kit::push::silence::visible_bot_reply;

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
/// route it. Each alert carries the words of its reply, failure or ask ([super::content]).
pub fn ring_for_lines(
    doorbell: &Doorbell,
    id: &ThreadId,
    card: &ThreadCard,
    lines: &[LogLine],
    quiet_or_archived: bool,
    child_request_rings: impl Fn(&RequestOpened) -> bool,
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
                doorbell.wakes().run_started(started);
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
                let Some(reply) = visible_bot_reply(&n.text) else {
                    continue;
                };
                let mut ev = DoorbellEvent::new(PushKind::BotReply, id.clone(), bot_id.clone());
                ev.seq = line.seq;
                ev.content = AlertContent::summary(&reply);
                if let Some(run) = &n.run_id {
                    doorbell.wakes().rings_first(run);
                }
                doorbell.ring(ev);
            }
            LogEvent::UserNotified(n) if bot && !quiet_or_archived && n.stall.is_some() => {
                let mut ev = DoorbellEvent::new(PushKind::TurnFailed, id.clone(), bot_id.clone());
                ev.seq = line.seq;
                ev.content.detail = Some(PhoneAlertDetail::Stalled);
                doorbell.ring(ev);
            }
            LogEvent::RunFinished(done)
                if !bot && matches!(done.outcome, RunOutcome::Completed | RunOutcome::Failed) =>
            {
                let duration = doorbell.take_run_duration_ms(id);
                if !top_level
                    || quiet_or_archived
                    || doorbell.wakes().wake(&done.run_id) != Wake::Human
                    || !doorbell.wakes().rings_first(&done.run_id)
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
                ev.seq = line.seq;
                ev.turn_duration_ms = duration;
                if failed {
                    ev.content = AlertContent::failure(done.reason.as_deref());
                }
                if ev.content.body.is_none() {
                    ev.content.body = doorbell.wakes().reply(&done.run_id);
                }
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
                ev.seq = line.seq;
                ev.request_id = Some(request.request_id.as_str().to_owned());
                ev.content = AlertContent::request(request, lines);
                doorbell.ring(ev);
            }
            _ => {}
        }
    }
}

/// A thread the person put away for now: only its asks ring.
pub fn is_quiet(card: &ThreadCard) -> bool {
    card.archived_at.is_some()
        || card
            .snoozed_until
            .as_deref()
            .and_then(crate::thread_rules::parse_ms)
            .is_some_and(|ms| ms > crate::thread_rules::now_ms())
}

/// A request that was first given to a parent agent and is now the person's.
pub fn ring_for_request(doorbell: &Doorbell, card: &ThreadCard, request: &RequestOpened, seq: u64) {
    let bot = card.bot_id.as_ref().map(|b| b.as_str().to_owned());
    let mut ev = DoorbellEvent::new(PushKind::NeedsYou, card.id.clone(), bot);
    ev.seq = seq;
    ev.request_id = Some(request.request_id.as_str().to_owned());
    ev.content = AlertContent::request(request, &[]);
    doorbell.ring(ev);
}

/// How a routine's firing ended.
pub struct RoutineEnd<'a> {
    pub title: &'a str,
    /// None when it never started one.
    pub run_id: Option<&'a RunId>,
    /// Its last answer, or why it failed.
    pub result: Result<Option<&'a str>, &'a str>,
    /// The person chose important updates only, so a success it reports is one.
    pub important_updates: bool,
}

/// Rings for a routine that failed, or that succeeded under the important updates policy. The caller leaves out what
/// was stopped, cancelled or withheld. Any other success is quiet: "all runs" is what a routine has when nobody chose.
pub fn ring_for_routine(doorbell: &Doorbell, card: &ThreadCard, end: RoutineEnd<'_>, seq: u64) {
    let cleaned;
    let result = match end.result {
        Ok(Some(text)) if card.kind == ThreadKind::Bot => {
            let Some(reply) = visible_bot_reply(text) else {
                return;
            };
            cleaned = reply;
            Ok(Some(cleaned.as_ref()))
        }
        other => other,
    };
    if (result.is_ok() && !end.important_updates)
        || is_quiet(card)
        || card.parent.is_some()
        || end
            .run_id
            .is_some_and(|run| !doorbell.wakes().rings_first(run))
    {
        return;
    }
    let bot = card.bot_id.as_ref().map(|b| b.as_str().to_owned());
    let (kind, content) = match result {
        Err(reason) => (PushKind::TurnFailed, AlertContent::failure(Some(reason))),
        Ok(reply) => (
            if bot.is_some() {
                PushKind::BotReply
            } else {
                PushKind::TurnCompleted
            },
            reply.map(AlertContent::summary).unwrap_or_default(),
        ),
    };
    let mut ev = DoorbellEvent::new(kind, card.id.clone(), bot);
    ev.seq = seq;
    // The person asked for this one by its policy, however short the run was.
    ev.turn_duration_ms = Some(u64::MAX);
    ev.content = AlertContent {
        subtitle: Some(end.title.to_owned()),
        ..content
    };
    doorbell.ring(ev);
}

#[cfg(test)]
#[path = "ring_tests.rs"]
mod tests;
