//! Work that can never go on though no run of it ended (#5893): a worker whose thread was
//! archived, or whose workspace preparation failed and cannot be retried (nothing reached the
//! agent, `core::child_preparation`). Its entry left the ledger only on a run end, so it held a
//! lane, stayed in the bot's Tasks list as working and made every new request for the same title
//! join it (JOINED_NOTE). The supervisor settles it when it sees the card
//! ([WorkLedger::dismissed]) and the admission checks the key's workers again first
//! ([dismissed_workers]).

use goat2_contracts::{LogEvent, ThreadCard, ThreadId, TurnItemBody, WorktreePreparation};

use super::work_ledger;
use crate::core::Host;

/// Whether `card`'s work is over for good with no run going: archived, or its workspace
/// preparation failed and its last failure offers no Retry. A retryable failure keeps its work
/// (the child waits for Retry and reports then).
pub fn work_dismissed(host: &Host, card: &ThreadCard) -> bool {
    if card.active_run_id.is_some() {
        return false;
    }
    if card.archived_at.is_some() {
        return true;
    }
    card.workspace
        .as_ref()
        .is_some_and(|w| w.preparation == Some(WorktreePreparation::Failed))
        && preparation_retry(host, &card.id) == Some(false)
}

/// Whether the thread's last workspace preparation failure can be retried (None: none found or
/// its log cannot be read, so nothing is decided).
fn preparation_retry(host: &Host, thread: &ThreadId) -> Option<bool> {
    let lines = host.store().read_after(thread, 0).ok()?;
    lines.iter().rev().find_map(|line| match &line.event {
        LogEvent::ItemCompleted(done) => match &done.item.body {
            TurnItemBody::WorkspacePreparation { can_retry, .. } => Some(*can_retry),
            _ => None,
        },
        _ => None,
    })
}

/// Settle a tracked worker whose work is over ([work_dismissed]): `Some(queued)` when it left
/// the ledger (`queued`: a lane it freed went to queued work, whose notice waits in the outbox),
/// None when it is not tracked or its work goes on.
pub(super) fn settle(host: &Host, card: &ThreadCard, now_ms: i64) -> Option<bool> {
    if !work_ledger::with(host, |l| l.entry_for_thread(&card.id).is_some()) {
        return None;
    }
    if !work_dismissed(host, card) {
        return None;
    }
    let queued = work_ledger::with(host, |l| match l.dismissed(&card.id, now_ms) {
        Some(p) => {
            super::enqueue_promotion(l, p, now_ms);
            true
        }
        None => false,
    });
    Some(queued)
}

/// The local workers of `bot`'s live work on `work_key` whose work is over
/// ([work_dismissed]), for an admission to settle before it decides: read outside the ledger's
/// lock (the check may read a log).
pub fn dismissed_workers(
    host: &Host,
    bot: &goat2_contracts::BotId,
    work_key: &str,
) -> Vec<ThreadId> {
    let workers = work_ledger::with(host, |l| l.live_workers(bot, work_key));
    workers
        .into_iter()
        .filter(|t| {
            host.store()
                .card(t)
                .is_some_and(|card| work_dismissed(host, &card))
        })
        .collect()
}
