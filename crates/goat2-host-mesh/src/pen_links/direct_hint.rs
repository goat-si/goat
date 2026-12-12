//! The direct-path hint of each member's card link (P15-9): a relayed remote thread view follows it to open a
//! direct candidate beside its relayed stream. Published only where the card link's path is recorded (`relay.rs`,
//! under `relay_counters`), so a watcher created under that lock starts from the current state. Lock order:
//! `relay_counters` before `direct_hints`; nothing else is taken while `direct_hints` is held.

use super::*;
pub use goat2_host_peer::rpc::DirectPathHint;

impl PenLinks {
    /// A watch of whether `pen_node_id`'s card link runs on a direct path now; `epoch` grows each time it moves
    /// onto one. The hint authorizes nothing (the view checks its candidate itself).
    pub fn direct_path_hint(&self, pen_node_id: &str) -> watch::Receiver<DirectPathHint> {
        let counters = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let direct = counters
            .get(pen_node_id)
            .is_some_and(|e| e.active_path == Some(MachinePath::Direct));
        let mut hints = self.direct_hints.lock().unwrap_or_else(|p| p.into_inner());
        // Hints nobody watches any more (their views ended) go, so the map stays as small as the open views.
        hints.retain(|_, tx| tx.receiver_count() > 0);
        hints
            .entry(pen_node_id.to_owned())
            .or_insert_with(|| {
                watch::channel(DirectPathHint {
                    epoch: u64::from(direct),
                    direct,
                })
                .0
            })
            .subscribe()
    }

    /// Publishes the card link's recorded path for `pen_node_id`; the caller holds `relay_counters` (the
    /// recorded path is the source of truth). A move onto a direct path starts a new epoch.
    pub(super) fn publish_direct_hint(&self, pen_node_id: &str, direct: bool) {
        let hints = self.direct_hints.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(tx) = hints.get(pen_node_id) {
            tx.send_if_modified(|hint| {
                if hint.direct == direct {
                    return false;
                }
                hint.direct = direct;
                if direct {
                    hint.epoch = hint.epoch.wrapping_add(1);
                }
                true
            });
        }
    }
}
