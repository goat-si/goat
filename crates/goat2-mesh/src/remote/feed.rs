//! Exclusive writer handle ([`Feed`]) for one remote machine's card projection.

use std::sync::Arc;

use goat2_contracts::MachineRef;

use super::{RemoteCards, RemoteEvent};
use crate::cards::{CardChange, MachineCards};

/// The only writer of one machine's projection (its link task holds it across reconnects).
pub struct Feed {
    pub(super) hub: Arc<RemoteCards>,
    pub(super) machine: Arc<MachineRef>,
    replay_wake: Arc<tokio::sync::Notify>,
    /// This feed's token: it writes its machine only while the hub entry names it as owner.
    pub(super) owner: u64,
}

impl Feed {
    pub(super) fn new(
        hub: Arc<RemoteCards>,
        machine: Arc<MachineRef>,
        replay_wake: Arc<tokio::sync::Notify>,
        owner: u64,
    ) -> Self {
        Self {
            hub,
            machine,
            replay_wake,
            owner,
        }
    }

    pub(crate) fn bots_changed(&self) {
        if self.hub.bots.receiver_count() > 0
            && self
                .hub
                .lock()
                .get(self.machine.node_id.as_str())
                .is_some_and(|e| e.owner == self.owner)
        {
            let _ = self.hub.bots.send(Arc::clone(&self.machine));
        }
    }

    pub(crate) fn replay_wake(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.replay_wake)
    }

    pub fn machine(&self) -> &MachineRef {
        &self.machine
    }

    /// Apply a batch of the machine's frames (everything ready on its socket) under one lock and publish the changes
    /// as one event before releasing it. `f` returns the changes and anything else the caller wants back (e.g.
    /// `resume_from`).
    pub fn apply<R>(&mut self, f: impl FnOnce(&mut MachineCards) -> (Vec<CardChange>, R)) -> R {
        let mut machines = self.hub.lock();
        let Some(e) = machines
            .get_mut(self.machine.node_id.as_str())
            .filter(|e| e.owner == self.owner)
        else {
            drop(machines);
            // a feed that no longer owns its machine (detached or gone) writes into a throwaway projection
            let mut detached = MachineCards::new_arc(Arc::clone(&self.machine), self.hub.cap);
            let (_, r) = f(&mut detached);
            return r;
        };
        let omitted_before = e.cards.omitted();
        let inbox_rev_before = e.cards.inbox_revision();
        let (changes, r) = f(&mut e.cards);
        if (e.reachable || e.inbox_retained) && e.cards.inbox_revision() != inbox_rev_before {
            self.hub.bump_inbox();
        }
        if let Some(mirror) = &self.hub.mirror {
            for op in e.cards.take_mirror() {
                mirror.enqueue(op);
            }
        }
        let was_synced = e.synced;
        e.synced |= e.cards.resume_from().is_some();
        // a change in how many cards are left out alone is news too: remotesTruncated (review of 25fac5f8ee1, P2 3)
        let news =
            !changes.is_empty() || e.synced != was_synced || e.cards.omitted() != omitted_before;
        let has_listeners = self.hub.events.receiver_count() > 0;
        if news && has_listeners {
            self.hub.publish(RemoteEvent::Changes {
                machine: Arc::clone(&self.machine),
                generation: e.cards.generation().clone(),
                seq: e.cards.seq(),
                changes: changes.into(),
                synced: e.synced,
                omitted: e.cards.omitted(),
            });
        }
        let watched = e.cards.take_watched();
        if !watched.is_empty() && has_listeners {
            self.hub.publish(RemoteEvent::Watched {
                machine: Arc::clone(&self.machine),
                generation: e.cards.generation().clone(),
                changes: watched.into(),
            });
        }
        r
    }

    /// The machine's link went up or down.
    pub fn set_reachable(&mut self, reachable: bool) {
        let mut machines = self.hub.lock();
        let Some(e) = machines
            .get_mut(self.machine.node_id.as_str())
            .filter(|e| e.owner == self.owner)
        else {
            return;
        };
        let was_visible = e.reachable || e.inbox_retained;
        let was_reachable = std::mem::replace(&mut e.reachable, reachable);
        e.inbox_retained = false;
        e.detached_at = 0;
        if was_visible != e.reachable && e.cards.inbox_len() > 0 {
            self.hub.bump_inbox();
        }
        if was_reachable != reachable {
            self.hub.rollup_seq.send_modify(|n| *n = n.wrapping_add(1));
            if self.hub.events.receiver_count() > 0 {
                self.hub.publish(RemoteEvent::Reachable {
                    node_id: self.machine.node_id.clone(),
                    reachable,
                });
            }
        }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let mut machines = self.hub.lock();
        if machines
            .get(self.machine.node_id.as_str())
            .is_some_and(|e| e.owner == self.owner)
            && let Some(e) = machines.remove(self.machine.node_id.as_str())
        {
            if (e.reachable || e.inbox_retained) && e.cards.inbox_len() > 0 {
                self.hub.bump_inbox();
            }
            self.hub.finish_left(e.machine, e.cards.into_generation());
        }
    }
}
