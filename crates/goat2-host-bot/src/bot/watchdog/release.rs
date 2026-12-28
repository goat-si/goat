//! Which bots' work an earlier version left queued may start on this host ([release_queued]).

use std::collections::BTreeSet;

use super::*;

/// The bots whose queued work may start now ([release_queued]): a notice can reach them
/// ([deliver]: registered, not archived) and no unfinished Hub transfer installs them, which
/// compares the ledger with what it wrote when it is resumed. Empty without queued work.
pub(super) fn releasable_bots(host: &Host) -> BTreeSet<BotId> {
    if !work_ledger::with(host, |l| {
        l.entries.iter().any(|e| e.state == WorkState::Queued)
    }) {
        return BTreeSet::new();
    }
    // The registry first: a transfer records its mapping before it registers a bot, so a bot seen
    // here has its mapping on disk by the time the unfinished transfers are read.
    let mut bots: BTreeSet<BotId> = host
        .bots_snapshot()
        .into_iter()
        .filter(|b| b.archived_at.is_none())
        .map(|b| b.bot_id)
        .collect();
    for bot in crate::bot::auto_hub::archive::unfinished_bots(host) {
        bots.remove(&bot);
    }
    bots
}
