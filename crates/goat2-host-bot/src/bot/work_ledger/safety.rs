//! The bot's delegation with the work ledger's switch off ([super::admission_on] false): the lanes
//! and the fan-out pause are not enforced, but two safety answers always are
//! ([goat2_host_ports::bot::dispatch_safety]):
//!
//! - a request for work the bot already runs, or that another call of this process is starting,
//!   starts nothing and gets that worker (JOINED_NOTE, `DispatchDedup::SharedInflightResult`);
//! - work the person stopped stays stopped for the cooldown (STOPPED_AGAIN,
//!   `DispatchGuard::UserStopCooldown`) unless the person resumed it.
//!
//! No supervisor runs with the switch off, so nothing here keeps ledger entries: the gate reads
//! the bot's workers from the store (their status and the person's stop of their latest run)
//! under the ledger's lock, and keeps only the starts under way in this process
//! ([super::Book::safety]). Stop records and resumes the ledger holds still count.

use goat2_contracts::{BotId, LatestRunOutcome, ThreadCard, ThreadId, ThreadStatus};
use goat2_host_ports::bot::dispatch_safety::{
    self, DispatchDedup, DispatchGuard, DispatchVerdict, KnownWorker, SafetyRequest, StopFacts,
};

use super::{Book, WorkOrigin, book_quiet, normalize_work_key};
use crate::core::Host;

/// The claim the gate holds on a work key for one start under way ([super::LaneHold],
/// [super::RemoteLaneHold]).
#[derive(Debug)]
pub(crate) struct SafetyClaim {
    bot: BotId,
    work_key: String,
    request_id: String,
}

impl SafetyClaim {
    /// The start made its worker: a duplicate from here names it.
    pub(super) fn bind(&self, book: &mut Book, child: &ThreadId) {
        book.safety
            .bind(&self.bot, &self.work_key, &self.request_id, child);
    }
}

/// The start settled: from here the store shows its worker (queued or running once it accepted
/// its task), so the claim goes.
pub(super) fn release(host: &Host, claim: Option<SafetyClaim>) {
    if let Some(c) = claim {
        book_quiet(host)
            .safety
            .release(&c.bot, &c.work_key, &c.request_id);
    }
}

/// Whether a worker card counts as running work a request for its key joins.
fn live(card: &ThreadCard) -> bool {
    card.active_run_id.is_some()
        || matches!(
            card.status,
            ThreadStatus::Queued | ThreadStatus::Running | ThreadStatus::NeedsYou
        )
}

/// When the person stopped the worker's latest run (None when they did not, or it runs again).
fn stopped_by_person_at_ms(card: &ThreadCard) -> Option<i64> {
    if card.active_run_id.is_some()
        || card.latest_run_outcome != Some(LatestRunOutcome::StoppedByPerson)
    {
        return None;
    }
    ended_at_ms(card)
}

/// When the worker's latest run ended (its card's time when the run end has none).
fn ended_at_ms(card: &ThreadCard) -> Option<i64> {
    if card.active_run_id.is_some() || card.latest_run_outcome.is_none() {
        return None;
    }
    let at = card
        .latest_run_completed_at
        .as_deref()
        .unwrap_or(&card.updated_at);
    chrono::DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// The bot's workers (children of its thread, not archived) on `work_key`, as the store shows
/// them now.
fn known_workers(host: &Host, bot_thread: &ThreadId, work_key: &str) -> Vec<KnownWorker> {
    host.store()
        .cards()
        .into_iter()
        .filter(|c| {
            c.archived_at.is_none()
                && c.parent
                    .as_ref()
                    .is_some_and(|p| &p.thread_id == bot_thread)
                && normalize_work_key(&c.title) == work_key
        })
        .map(|c| {
            let (live, stopped) = (live(&c), stopped_by_person_at_ms(&c));
            KnownWorker::new(c.id, &c.title, live, stopped)
        })
        .collect()
}

/// Decide one delegation of `bot` (from its thread `bot_thread`, request `request_id`) with the
/// switch off: `Ok(claim)` starts it holding the work's claim, `Err(answer)` starts nothing.
pub(super) fn admit(
    host: &Host,
    bot: &BotId,
    bot_thread: &ThreadId,
    request_id: &str,
    title: &str,
) -> Result<SafetyClaim, Box<crate::api::SurfaceResult>> {
    let key = normalize_work_key(title);
    let now = super::super::watchdog::now_ms();
    let verdict = {
        // The store is read under the ledger's lock, as the claims are, so two calls never both
        // see the key free.
        let mut book = book_quiet(host);
        let workers = known_workers(host, bot_thread, &key);
        let stops = StopFacts {
            recorded_until_ms: book.ledger.stopped_until(bot, &key, now),
            resumed_at_ms: book.ledger.resumed_at(bot, &key),
        };
        let cooldown = book.ledger.config.stop_cooldown_ms;
        let req = SafetyRequest {
            bot_id: bot,
            work_key: &key,
            origin: WorkOrigin::Bot,
            resume: false,
            request_id,
        };
        dispatch_safety::decide(&req, &workers, stops, &mut book.safety, cooldown, now)
    };
    match verdict {
        DispatchVerdict::Proceed => Ok(SafetyClaim {
            bot: bot.clone(),
            work_key: key,
            request_id: request_id.to_owned(),
        }),
        DispatchVerdict::Dedup(dedup) => Err(Box::new(joined(&key, dedup))),
        DispatchVerdict::Guard(DispatchGuard::UserStopCooldown { until_ms }) => {
            Err(Box::new(stopped_again(&key, until_ms)))
        }
    }
}

/// The JOINED_NOTE answer, as the ledger gives it ([super::decide]).
fn joined(key: &str, dedup: DispatchDedup) -> crate::api::SurfaceResult {
    let DispatchDedup::SharedInflightResult { existing_thread_id } = dedup;
    let value = match existing_thread_id {
        Some(existing) => serde_json::json!({
            "admission": "JOINED_NOTE",
            "workKey": key,
            "existingThreadId": existing,
            "next": format!(
                "Thread {existing} already runs this work: nothing new started. Send what this request adds to {existing} with thread.send."
            ),
        }),
        None => serde_json::json!({
            "admission": "JOINED_NOTE",
            "workKey": key,
            "next": "Another call is starting this work right now: nothing new started. Wait for its worker, then send what this request adds to it with thread.send.",
        }),
    };
    crate::api::SurfaceResult::ok(value)
}

/// The STOPPED_AGAIN refusal, as the ledger gives it ([super::decide]).
fn stopped_again(key: &str, until_ms: i64) -> crate::api::SurfaceResult {
    let quoted = serde_json::to_string(key).unwrap_or_default();
    crate::api::SurfaceResult::err(
        crate::api::ErrorCode::FailedPrecondition,
        "stopped_again",
        format!(
            "STOPPED_AGAIN: the person stopped the work {quoted} less than a day ago; it stays stopped until {} unless the person resumes it. Nothing started.",
            super::super::watchdog::clock_text(until_ms)
        ),
        false,
    )
}

/// Hook (lines appended to a thread): a person's message to a bot's worker that the person
/// stopped is the person resuming that work, so its key is no longer blocked
/// ([super::resume], recorded in the ledger with the switch on or off).
pub(crate) fn observe_person_resume(
    host: &Host,
    thread: &ThreadId,
    lines: &[goat2_contracts::LogLine],
) {
    if !lines.iter().any(
        |l| matches!(&l.event, goat2_contracts::LogEvent::InputAccepted(i) if i.from.is_human()),
    ) {
        return;
    }
    let Some(card) = host.store().card(thread) else {
        return;
    };
    if card.latest_run_outcome != Some(LatestRunOutcome::StoppedByPerson) {
        return;
    }
    let Some(bot) = card
        .parent
        .as_ref()
        .and_then(|p| crate::bot::registry::bot_of_thread(host, &p.thread_id))
        .filter(|b| b.archived_at.is_none())
    else {
        return;
    };
    if let Err(err) = super::resume(host, &bot.bot_id, &card.title) {
        tracing::warn!(target: "goat2_host_core::bot::work_ledger", %thread, %err, "the person's resume of stopped work not recorded");
    }
}

#[cfg(test)]
#[path = "safety_tests.rs"]
mod tests;
