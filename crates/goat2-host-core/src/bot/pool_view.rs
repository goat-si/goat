//! `host_status.poolMain` (W2-Pool, multi-desktop Bot home): where the Pool's main bot lives when
//! this machine lost the main claim and so has none of its own ([`super::pool::suppresses_local_main`]).
//! The join run refreshes it from its journal after every run, finished or cut off, and host start
//! once; a change wakes `subscribe_host_status`. Off (`GOAT2_POOL` unset) it stays empty.

use std::sync::atomic::Ordering;

use goat2_contracts::PoolMainBot;

use super::pool::{JoinJournal, read_journal};
use crate::core::Host;

/// The view while the switch is on.
pub(crate) fn for_clients(host: &Host) -> Option<PoolMainBot> {
    let state = host.inner.bot.state();
    let on = state.pool_on.load(Ordering::Relaxed);
    on.then(|| state.pool_main_view.lock().expect("pool main view").clone())
        .flatten()
}

/// The main a journal names on another machine. Ids a client could not read are left out (and
/// logged), so the status frame itself still goes out.
pub(crate) fn main_elsewhere(journal: &JoinJournal) -> Option<PoolMainBot> {
    let main = journal.main.as_ref().filter(|_| journal.main_elsewhere())?;
    let view = PoolMainBot::new(&main.bot_id, &main.machine);
    if view.is_none() {
        tracing::warn!(bot = %main.bot_id, "the Pool's main bot has ids clients cannot read");
    }
    view
}

/// Reads the journal again; wakes host-status subscribers and answers true when the view changed.
pub(crate) fn refresh(host: &Host) -> bool {
    let state = host.inner.bot.state();
    let next = match state
        .pool_on
        .load(Ordering::Relaxed)
        .then(|| read_journal(&host.options().data_dir))
    {
        Some(Ok(journal)) => main_elsewhere(&journal),
        Some(Err(err)) => {
            tracing::warn!(%err, "pool/join.json cannot be read; the Pool main is not shown");
            None
        }
        None => None,
    };
    let previous = std::mem::replace(
        &mut *state.pool_main_view.lock().expect("pool main view"),
        next.clone(),
    );
    let changed = previous != next;
    if changed {
        host.notify_host_status();
    }
    changed
}
