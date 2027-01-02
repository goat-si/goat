//! What a hub knows of the groups of its linked machines, and of threads clients paged in from their owner.

use super::*;
use crate::rollups::{MachineRows, RollupFrame};
use goat2_contracts::GroupRollupSummary;

impl RemoteCards {
    /// Bumped whenever [RemoteCards::rollups] may answer something new for a machine.
    pub fn watch_rollups(&self) -> watch::Receiver<u64> {
        self.rollup_seq.subscribe()
    }

    /// The group rows of `node_id` that changed after `at`, at most `max`; none when the machine reported none.
    pub fn rollups(&self, node_id: &str, at: u64, max: usize) -> Option<MachineRows> {
        let machines = self.lock();
        let entry = machines.get(node_id)?;
        Some(entry.rollups.as_ref()?.since(at, max, !entry.reachable))
    }

    /// The first rows of a reader ([MachineRollups::first]); none when the machine reported none.
    pub fn first_rollups(
        &self,
        node_id: &str,
        owners: &[ThreadId],
        max: usize,
    ) -> Option<MachineRows> {
        let machines = self.lock();
        let entry = machines.get(node_id)?;
        Some(entry.rollups.as_ref()?.first(owners, max, !entry.reachable))
    }

    /// The rows a machine reported for the groups under `owners`.
    pub fn owner_rollups(&self, node_id: &str, owners: &[ThreadId]) -> Vec<GroupRollupSummary> {
        self.lock()
            .get(node_id)
            .and_then(|entry| entry.rollups.as_ref())
            .map(|rollups| rollups.under(owners))
            .unwrap_or_default()
    }

    /// A linked machine by its id.
    pub fn machine(&self, node_id: &str) -> Option<Arc<MachineRef>> {
        self.lock().get(node_id).map(|entry| entry.machine.clone())
    }

    /// Report later changes of these threads also while the projection leaves them out.
    pub fn watch_threads(&self, node_id: &str, ids: impl IntoIterator<Item = ThreadId>) {
        if let Some(entry) = self.lock().get_mut(node_id) {
            entry.cards.watch(ids);
        }
    }

    /// Whether the machine has this thread and its projection leaves it out: a removal told for it is only the
    /// projection staying under its cap.
    pub fn leaves_out(&self, node_id: &str, id: &ThreadId) -> bool {
        self.lock()
            .get(node_id)
            .is_some_and(|entry| entry.cards.leaves_out(id))
    }

    /// The held card of a thread. None when the machine is not linked.
    pub fn held_card(&self, node_id: &str, id: &ThreadId) -> Option<Option<Arc<ThreadCard>>> {
        Some(self.lock().get(node_id)?.cards.card(id))
    }

    /// Whether the machine told of a later change than its own `remote_seq` to a thread that is left out.
    pub fn is_behind(&self, node_id: &str, id: &ThreadId, remote_seq: u64) -> bool {
        self.lock()
            .get(node_id)
            .is_some_and(|entry| entry.cards.is_behind(id, remote_seq))
    }

    /// The number of the last change of a machine's cards here: a held card above it changed later.
    pub fn card_seq(&self, node_id: &str) -> u64 {
        self.lock()
            .get(node_id)
            .map_or(0, |entry| entry.cards.seq())
    }

    /// Put this host's labels on a card a client paged in from its owner. It never enters the projection, where every
    /// other card of a machine gets them, and what the machine sent in those fields is dropped here as well.
    pub fn label_card(&self, node_id: &str, card: &mut ThreadCard) {
        crate::cards::label(&self.labels, node_id, card);
    }
}

impl Feed {
    /// The machine runs a build that reports no rows: the ones it sent before would stay as they are for good.
    pub(crate) fn forget_rollups(&self) {
        let mut machines = self.hub.lock();
        if let Some(e) = machines
            .get_mut(self.machine.node_id.as_str())
            .filter(|e| e.owner == self.owner)
            && e.rollups.take().is_some()
        {
            self.hub.rollup_seq.send_modify(|n| *n = n.wrapping_add(1));
        }
    }

    /// Take the machine's own counts per group.
    pub fn rollups(&self, frames: Vec<RollupFrame>) {
        if frames.is_empty() {
            return;
        }
        let mut machines = self.hub.lock();
        let Some(e) = machines
            .get_mut(self.machine.node_id.as_str())
            .filter(|e| e.owner == self.owner)
        else {
            return;
        };
        let mut moved = false;
        for frame in frames {
            moved |= MachineRollups::apply(&mut e.rollups, frame);
        }
        if moved {
            self.hub.rollup_seq.send_modify(|n| *n = n.wrapping_add(1));
        }
    }
}
