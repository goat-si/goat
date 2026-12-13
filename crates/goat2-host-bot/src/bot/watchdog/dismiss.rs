//! Work that can never go on though no run of it ended (#5893): a worker whose thread was
//! archived, or whose workspace preparation failed and cannot be retried (nothing reached the
//! agent, `core::child_preparation`). Its entry left the ledger only on a run end, so it held a
//! lane, stayed in the bot's Tasks list as working and made every new request for the same title
//! join it (JOINED_NOTE). The supervisor settles it when it sees the card
//! ([WorkLedger::dismissed]) and admission checks the key's workers again first.

use goat2_contracts::{LatestRunOutcome, LogEvent, ThreadCard, ThreadId};

use super::{enqueue_promotion, persist, publish_rows, work_ledger};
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
    super::terminal_preparation(host, card)
}

/// Settle a tracked worker whose work is over ([work_dismissed]): `Some(queued)` when it left
/// the ledger (`queued`: a lane it freed went to queued work, whose notice waits in the outbox),
/// None when it is not tracked or its work goes on.
pub(super) fn settle(host: &Host, card: &ThreadCard, now_ms: i64) -> Option<bool> {
    work_ledger::dismiss_card(host, card, now_ms)
}

/// Find the most recent preparation failure and its matching workspace update.
pub(crate) fn terminal_preparation(host: &Host, card: &ThreadCard) -> bool {
    use goat2_contracts::{TurnItemBody, WorktreePreparation};
    let Some(workspace) = card
        .workspace
        .as_ref()
        .filter(|w| w.preparation == Some(WorktreePreparation::Failed))
    else {
        return false;
    };
    if card.active_run_id.is_some()
        || card.latest_run_outcome == Some(LatestRunOutcome::StoppedByPerson)
    {
        return false;
    }
    let mut changed = None;
    let mut before = u64::MAX;
    loop {
        let Ok((lines, older)) = host.store().read_page(&card.id, before, 64) else {
            return false;
        };
        if lines.is_empty() {
            return false;
        }
        before = lines[0].seq;
        for line in lines.iter().rev() {
            match &line.event {
                LogEvent::ThreadChanged(c) if c.workspace.is_some() => {
                    if changed.is_some() {
                        return false;
                    }
                    changed = Some(c.workspace.as_ref() == Some(&Some(workspace.clone())));
                }
                LogEvent::ItemCompleted(done) => {
                    if let TurnItemBody::WorkspacePreparation { can_retry, .. } = &done.item.body {
                        return !can_retry && changed == Some(true);
                    }
                }
                LogEvent::RunStarted(_) => return false,
                _ => {}
            }
        }
        if !older {
            break;
        }
    }
    false
}

/// A thread was deleted.
pub fn removed(host: &Host, thread: &ThreadId, now_ms: i64) {
    let changed = work_ledger::with(host, |l| {
        if l.entry_for_thread(thread).is_none() {
            return false;
        }
        if let Some(p) = l.removed(thread, now_ms) {
            enqueue_promotion(l, p, now_ms);
        }
        true
    });
    if changed {
        persist(host, true);
    }
    publish_rows(host);
}
