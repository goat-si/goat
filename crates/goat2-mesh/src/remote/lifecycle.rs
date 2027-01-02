//! Machine lifecycle management for [`RemoteCards`]: hydration, attach, detach, eviction, and
//! departure (`forget` / `forget_all`).

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::{Epoch, MachineRef, ThreadCard};

use super::feed::Feed;
use super::{AttachError, Entry, RemoteCards, RemoteEvent};
use crate::cards::{MachineCards, MirrorChange};

impl RemoteCards {
    fn evict_oldest_detached_locked(
        &self,
        machines: &mut BTreeMap<Arc<str>, Entry>,
    ) -> Result<(), AttachError> {
        if machines.len() < self.machine_cap {
            return Ok(());
        }
        let oldest = machines
            .iter()
            .filter(|(_, e)| e.owner == 0)
            .min_by_key(|(_, e)| e.detached_at)
            .map(|(node, _)| Arc::clone(node))
            .ok_or(AttachError::Full)?;
        if let Some(e) = machines.remove(&oldest) {
            if (e.reachable || e.inbox_retained) && e.cards.inbox_len() > 0 {
                self.bump_inbox();
            }
            self.finish_left(e.machine, e.cards.into_generation());
        }
        Ok(())
    }

    fn init_projection(&self, cards: &mut MachineCards) {
        if self.mirror.is_some() {
            cards.enable_mirror();
        }
        cards.share_labels(Arc::clone(&self.labels));
    }

    /// Restore a cached machine as detached until its link attaches.
    pub fn hydrate_detached(
        &self,
        machine: MachineRef,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
    ) -> Result<(), AttachError> {
        self.hydrate_detached_with_omitted(machine, epoch, seq, cards, 0)
    }

    /// Restore a cached machine plus persisted `omitted_count` as detached until its link attaches.
    pub fn hydrate_detached_with_omitted(
        &self,
        machine: MachineRef,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
        omitted_count: u64,
    ) -> Result<(), AttachError> {
        let mut machines = self.lock();
        if machines.contains_key(machine.node_id.as_str()) {
            return Err(AttachError::Attached);
        }
        self.evict_oldest_detached_locked(&mut machines)?;
        let key: Arc<str> = Arc::from(machine.node_id.as_str());
        let machine = Arc::new(machine);
        let mut projection = MachineCards::hydrated_arc_with_omitted(
            Arc::clone(&machine),
            self.cap,
            epoch,
            seq,
            cards,
            omitted_count,
        );
        self.init_projection(&mut projection);
        projection.relabel_all();
        let has_inbox = projection.inbox_len() > 0;
        machines.insert(
            key,
            Entry {
                machine,
                cards: projection,
                replay_wake: Arc::new(tokio::sync::Notify::new()),
                synced: true,
                reachable: false,
                inbox_retained: true,
                owner: 0,
                detached_at: self.token(),
                rollups: None,
            },
        );
        if has_inbox {
            self.bump_inbox();
        }
        Ok(())
    }

    /// Attach `machine`'s card stream (resumes a detached projection or evicts the oldest detached).
    pub fn attach(self: &Arc<Self>, machine: MachineRef) -> Result<Feed, AttachError> {
        let (machine, owner, mut machines) = (Arc::new(machine), self.token(), self.lock());
        if let Some(e) = machines.get_mut(machine.node_id.as_str()) {
            if e.owner != 0 {
                return Err(AttachError::Attached);
            }
            e.owner = owner;
            e.machine = Arc::clone(&machine);
            e.cards.set_machine_arc(Arc::clone(&machine));
            return Ok(Feed::new(
                Arc::clone(self),
                machine,
                Arc::clone(&e.replay_wake),
                owner,
            ));
        }
        self.evict_oldest_detached_locked(&mut machines)?;
        let mut cards = MachineCards::new_arc(Arc::clone(&machine), self.cap);
        self.init_projection(&mut cards);
        let replay_wake = Arc::new(tokio::sync::Notify::new());
        let key: Arc<str> = Arc::from(machine.node_id.as_str());
        machines.insert(
            key,
            Entry {
                cards,
                replay_wake: Arc::clone(&replay_wake),
                machine: Arc::clone(&machine),
                synced: false,
                reachable: true,
                inbox_retained: false,
                owner,
                detached_at: 0,
                rollups: None,
            },
        );
        Ok(Feed::new(Arc::clone(self), machine, replay_wake, owner))
    }

    /// Detached (non-destructive): policy closed the link; cards, cursor, and retained inbox stay.
    pub fn detach(&self, node_id: &str) -> bool {
        let at = self.token();
        let mut machines = self.lock();
        let Some(e) = machines.get_mut(node_id).filter(|e| e.owner != 0) else {
            return false;
        };
        e.owner = 0;
        e.detached_at = at;
        e.cards.disconnected();
        if let Some(mirror) = &self.mirror {
            let at_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(i64::MAX as u128) as i64;
            mirror.enqueue(MirrorChange::Detached {
                node_id: node_id.to_owned(),
                at_ms,
            });
        }
        if std::mem::replace(&mut e.reachable, false) {
            e.inbox_retained = true;
            if self.events.receiver_count() > 0 {
                self.publish(RemoteEvent::Reachable {
                    node_id: node_id.to_owned(),
                    reachable: false,
                });
            }
        }
        true
    }

    /// Left (purge): machine left the mesh; every subscription gets one scoped reset.
    pub fn forget(&self, node_id: &str) -> bool {
        let mut machines = self.lock();
        let gone = machines.remove(node_id);
        let live_had = self
            .unlinked()
            .remove(node_id)
            .is_some_and(|(_, _, _, c)| !c.is_empty());
        let had = live_had
            || gone
                .as_ref()
                .is_some_and(|e| (e.reachable || e.inbox_retained) && e.cards.inbox_len() > 0);
        if had {
            self.bump_inbox();
        }
        let Some(e) = gone else { return false };
        self.finish_left(e.machine, e.cards.into_generation());
        true
    }

    /// Left for every machine, attached or detached (host stop): each gets its one scoped reset.
    pub fn forget_all(&self) {
        let mut machines = self.lock();
        let mut live = self.unlinked();
        let mut had_inbox = live.values().any(|(_, _, _, c)| !c.is_empty());
        live.clear();
        drop(live);
        for (_, e) in std::mem::take(&mut *machines) {
            had_inbox |= (e.reachable || e.inbox_retained) && e.cards.inbox_len() > 0;
            self.finish_left(e.machine, e.cards.into_generation());
        }
        if had_inbox {
            self.bump_inbox();
        }
    }

    /// Explicitly forget persisted state, independently of whether this hub still holds it.
    pub fn purge_mirror(&self, node_id: &str) {
        if let Some(mirror) = &self.mirror {
            mirror.enqueue(MirrorChange::Purge {
                node_id: node_id.to_owned(),
            });
        }
    }

    /// Caller holds the machines lock (events go out in change order; lock order: machines, then left).
    pub(super) fn finish_left(&self, machine: Arc<MachineRef>, generation: Epoch) {
        {
            let mut left = self.left.lock().unwrap_or_else(|p| p.into_inner());
            left.record(Arc::clone(&machine));
        }
        if self.events.receiver_count() > 0 {
            self.publish(RemoteEvent::Left {
                machine,
                generation,
            });
        }
    }
}
