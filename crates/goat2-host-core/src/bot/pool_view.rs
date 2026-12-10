//! What clients are told about the Pool (W2-Pool, multi-desktop Bot home): where the Pool's main
//! bot lives when it is not on this machine (`host_status.poolMain`).
//!
//! A desktop that lost the Pool's main claim has no main bot of its own: start creates none
//! ([`super::pool::suppresses_local_main`]) and the join removes or archives the one it had. Its
//! Bot home therefore had nothing to show as the main bot, while the conversation went on on the
//! main's machine. With this view the Bot home opens that machine's main bot conversation (its
//! session thread from `list_bots` with that machine, its card from the remote cards feed).
//!
//! The join run ([`super::pool::reconcile`]) refreshes the view from its journal after every run,
//! finished or cut off, and wakes `subscribe_host_status` when it changed; host start refreshes it
//! once from the journal the last run left. Off (`GOAT2_POOL` unset) the view stays empty and no
//! file is read.

use std::sync::atomic::Ordering;

use goat2_contracts::PoolMainBot;

use super::pool::{JoinJournal, read_journal};
use crate::core::Host;

/// `host_status.poolMain`: the Pool's main bot while the switch is on and it is elsewhere.
pub(crate) fn for_clients(host: &Host) -> Option<PoolMainBot> {
    let state = host.inner.bot.state();
    if !state.pool_on.load(Ordering::Relaxed) {
        return None;
    }
    state.pool_main_view.lock().expect("pool main view").clone()
}

/// The main bot a journal names on another machine, in the form clients read. A main whose ids
/// could not be sent is left out (and logged) so the status frame itself still goes out.
pub(crate) fn main_elsewhere(journal: &JoinJournal) -> Option<PoolMainBot> {
    if !journal.main_elsewhere() {
        return None;
    }
    let main = journal.main.as_ref()?;
    let view = PoolMainBot::new(&main.bot_id, &main.machine);
    if view.is_none() {
        tracing::warn!(
            bot = %main.bot_id,
            "the Pool's main bot has an id clients cannot read; the Bot home is not told where it is"
        );
    }
    view
}

/// Reads the join journal again and wakes host-status subscribers when the view changed.
/// Answers whether it changed.
pub(crate) fn refresh(host: &Host) -> bool {
    let state = host.inner.bot.state();
    let next = if state.pool_on.load(Ordering::Relaxed) {
        match read_journal(&host.options().data_dir) {
            Ok(journal) => main_elsewhere(&journal),
            Err(err) => {
                tracing::warn!(%err, "pool/join.json cannot be read; clients are not told where the Pool's main bot is");
                None
            }
        }
    } else {
        None
    };
    let changed = {
        let mut view = state.pool_main_view.lock().expect("pool main view");
        let changed = *view != next;
        *view = next;
        changed
    };
    if changed {
        host.notify_host_status();
    }
    changed
}
