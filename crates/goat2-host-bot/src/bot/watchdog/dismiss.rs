//! Work that can never go on though no run of it ended (#5893): a worker whose thread was
//! archived, or whose workspace preparation failed and cannot be retried (nothing reached the
//! agent, `core::child_preparation`). Its entry left the ledger only on a run end, so it held a
//! lane, stayed in the bot's Tasks list as working and made every new request for the same title
//! join it (JOINED_NOTE). The supervisor settles it when it sees the card
//! ([WorkLedger::dismissed]) and admission checks the key's workers again first.

use goat2_contracts::{BotId, LatestRunOutcome, LogEvent, ThreadCard, ThreadId};

use super::work_ledger::{WorkEntry, WorkState};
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
    dismiss_card(host, card, now_ms)
}

/// Dismiss only the exact local live entry and card inspected before reading the log.
pub(crate) fn dismiss_card(host: &Host, card: &ThreadCard, now: i64) -> Option<bool> {
    let entry = work_ledger::live_local_entry(host, &card.id)?;
    if !work_dismissed(host, card) {
        return None;
    }
    work_ledger::commit_dismiss_if_unchanged(host, &entry, card.applied_seq, now)
}

/// A terminal failure observed while a start held the lane must be reconsidered once the
/// last start settles. Scan without the ledger lock, then revalidate the card under it.
pub(crate) fn release_terminal_preparation(host: &Host, child: &ThreadId) {
    let Some(card) = host.store().card(child) else {
        return;
    };
    if dismiss_card(host, &card, super::now_ms()).is_some() {
        publish_rows(host);
    }
}

/// Snapshot live local entries matching `(bot, key)` (excluding `request_id`) and return those
/// whose cards are already dismissed, with the `applied_seq` seen before reading the log.
pub(crate) fn dismissed_candidates(
    host: &Host,
    bot: &BotId,
    key: &str,
    request_id: &str,
) -> Vec<(WorkEntry, u64)> {
    let candidates: Vec<WorkEntry> = work_ledger::with(host, |ledger| {
        ledger
            .entries
            .iter()
            .filter(|e| {
                &e.bot_id == bot
                    && e.work_key == key
                    && e.request_id.as_deref() != Some(request_id)
                    && matches!(e.state, WorkState::Running | WorkState::Queued)
                    && e.remote.is_none()
                    && e.thread_id.is_some()
            })
            .cloned()
            .collect()
    });
    candidates
        .into_iter()
        .filter_map(|entry| {
            let card = host.store().card(entry.thread_id.as_ref()?)?;
            work_dismissed(host, &card).then_some((entry, card.applied_seq))
        })
        .collect()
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
