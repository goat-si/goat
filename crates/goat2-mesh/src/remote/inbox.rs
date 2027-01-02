//! Plane-1 unlinked/detached remote inbox (`needs_you`) fan-in for [`RemoteCards`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use goat2_contracts::{MachineRef, ThreadCard, ThreadId};

use super::{RemoteCards, RemoteInboxMachine};

pub(super) type UnlinkedInboxEntry = (Arc<MachineRef>, u64, u32, Vec<Arc<ThreadCard>>);

impl RemoteCards {
    pub(super) fn unlinked(
        &self,
    ) -> std::sync::MutexGuard<'_, BTreeMap<Arc<str>, UnlinkedInboxEntry>> {
        self.unlinked_inbox
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// Update Plane-1 `needs_you` summaries for an unlinked or detached peer.
    pub fn set_unlinked_inbox(
        &self,
        machine: MachineRef,
        cards: Vec<Arc<ThreadCard>>,
        overflow: u32,
    ) {
        let token = self.token();
        let mut machines = self.lock();
        let (detached, attached_synced, was_retained, detached_at) =
            match machines.get_mut(machine.node_id.as_str()) {
                Some(e) if e.owner == 0 => (
                    true,
                    false,
                    std::mem::replace(&mut e.inbox_retained, true),
                    e.detached_at,
                ),
                Some(e) => (false, e.synced, e.inbox_retained, e.detached_at),
                None => (false, false, false, 0),
            };
        let mut live = self.unlinked();
        let changed = if cards.is_empty() && !detached {
            live.remove(machine.node_id.as_str())
                .is_some_and(|(_, _, _, o)| !o.is_empty())
        } else if let Some((existing_machine, existing_at, existing_ov, existing_cards)) =
            live.get_mut(machine.node_id.as_str())
        {
            let same = existing_machine.as_ref() == &machine
                && *existing_ov == overflow
                && *existing_cards == cards;
            let first = detached && *existing_at <= detached_at;
            *existing_at = token;
            if !same {
                if existing_machine.as_ref() != &machine {
                    *existing_machine = Arc::new(machine);
                }
                *existing_ov = overflow;
                *existing_cards = cards;
            }
            !attached_synced && (!same || !was_retained || first)
        } else {
            let key: Arc<str> = Arc::from(machine.node_id.as_str());
            live.insert(key, (Arc::new(machine), token, overflow, cards));
            !attached_synced
        };
        drop((live, machines));
        if changed {
            self.bump_inbox();
        }
    }

    /// Clear Plane-1 unlinked inbox summaries and detached retained inbox for an offline/unreachable peer.
    pub fn clear_unlinked_inbox(&self, node_id: &str) {
        let (mut machines, mut live) = (self.lock(), self.unlinked());
        let live_had = live
            .remove(node_id)
            .is_some_and(|(_, _, _, c)| !c.is_empty());
        let detached_had = machines.get_mut(node_id).is_some_and(|e| {
            e.owner == 0
                && std::mem::replace(&mut e.inbox_retained, false)
                && e.cards.inbox_len() > 0
        });
        drop((live, machines));
        if live_had || detached_had {
            self.bump_inbox();
        }
    }

    /// Collects open `needs_you` cards across reachable, policy-detached, and unlinked peers.
    pub fn inbox_snapshot(&self) -> Vec<RemoteInboxMachine> {
        let (machines, live) = (self.lock(), self.unlinked());
        let mut out = Vec::new();
        for (node_id, entry) in machines
            .iter()
            .filter(|(_, e)| e.reachable || e.inbox_retained)
        {
            let mut cards = entry.cards.inbox_cards();
            if (entry.owner == 0 || entry.inbox_retained)
                && let Some((_, at, ov, lh)) = live.get(node_id.as_ref())
                && *at > entry.detached_at
            {
                if *ov == 0 {
                    let keep: HashSet<&ThreadId> = lh.iter().map(|c| &c.id).collect();
                    cards.retain(|c| keep.contains(&c.id));
                }
                let extra: Vec<Arc<ThreadCard>> = {
                    let held: HashSet<&ThreadId> = cards.iter().map(|c| &c.id).collect();
                    lh.iter()
                        .filter(|c| !held.contains(&c.id))
                        .map(Arc::clone)
                        .collect()
                };
                cards.extend(extra);
            } else if entry.reachable
                && !entry.synced
                && cards.is_empty()
                && let Some((_, _, _, lh)) = live.get(node_id.as_ref())
            {
                cards.extend(lh.iter().map(Arc::clone));
            }
            if cards.is_empty() {
                continue;
            }
            let parents = cards
                .iter()
                .filter_map(|c| c.parent.as_ref())
                .filter_map(|p| {
                    Some((
                        p.thread_id.clone(),
                        entry.cards.inbox_parent_meta(&p.thread_id)?,
                    ))
                })
                .collect();
            out.push(RemoteInboxMachine {
                machine: Arc::clone(&entry.machine),
                cards,
                parents,
            });
        }
        out.extend(
            live.iter()
                .filter(|(id, (_, _, _, c))| !machines.contains_key(id.as_ref()) && !c.is_empty())
                .map(|(_, (m, _, _, c))| RemoteInboxMachine {
                    machine: Arc::clone(m),
                    cards: c.clone(),
                    parents: HashMap::new(),
                }),
        );
        out.sort_by(|a, b| a.machine.node_id.cmp(&b.machine.node_id));
        out
    }
}
