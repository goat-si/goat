//! Read/query, pin, cursor catch-up (`answer` / `answer_one`), and counter views on [`RemoteCards`].

use std::collections::HashSet;
use std::sync::Arc;

use goat2_contracts::{MachineRef, RemoteCardCursor, ResetReason, ThreadCard, ThreadId};

use super::{MachineAnswer, MachineCounters, RemoteAnswer, RemoteCards};
use crate::cards::{CardChange, MachineCards};

impl RemoteCards {
    /// Total cards omitted from held projections across one machine (`Some(node_id)`) or all
    /// held machines (`None`), so fleet listing/search can report partial coverage explicitly.
    pub fn omitted_count(&self, node_id: Option<&str>) -> u32 {
        let machines = self.lock();
        let total: u64 = if let Some(node) = node_id {
            machines.get(node).map_or(0, |entry| entry.cards.omitted())
        } else {
            machines
                .values()
                .map(|entry| entry.cards.omitted())
                .fold(0u64, u64::saturating_add)
        };
        u32::try_from(total).unwrap_or(u32::MAX)
    }

    /// Whether `node_id` is currently held by this hub (attached or detached).
    pub fn has_machine(&self, node_id: &str) -> bool {
        self.lock().contains_key(node_id)
    }

    /// Atomically validates machine existence (`node_id`), visits held cards, and returns omitted count.
    pub fn visit_cards_with_omitted(
        &self,
        node_id: Option<&str>,
        allowed_nodes: Option<&HashSet<&str>>,
        mut f: impl FnMut(&Arc<MachineRef>, &Arc<ThreadCard>),
    ) -> Option<u32> {
        let machines = self.lock();
        if let Some(node) = node_id {
            let entry = machines.get(node)?;
            entry.cards.iter_cards().for_each(|c| f(&entry.machine, c));
            return Some(u32::try_from(entry.cards.omitted()).unwrap_or(u32::MAX));
        }
        let mut total = 0u64;
        for (id, entry) in machines.iter() {
            if allowed_nodes.is_some_and(|a| !a.contains(id.as_ref())) {
                continue;
            }
            total = total.saturating_add(entry.cards.omitted());
            entry.cards.iter_cards().for_each(|c| f(&entry.machine, c));
        }
        Some(u32::try_from(total).unwrap_or(u32::MAX))
    }

    /// Visits held cards across one machine or all machines under a single lock.
    pub fn visit_cards(
        &self,
        node_id: Option<&str>,
        f: impl FnMut(&Arc<MachineRef>, &Arc<ThreadCard>),
    ) {
        let _ = self.visit_cards_with_omitted(node_id, None, f);
    }

    /// Pin a thread on an attached machine and wake its card link if replay is needed.
    pub fn pin_thread(&self, node_id: &str, id: ThreadId) -> bool {
        let mut machines = self.lock();
        let Some(entry) = machines.get_mut(node_id) else {
            return false;
        };
        entry.cards.pin(id);
        if entry.cards.needs_replay() {
            entry.replay_wake.notify_one();
        }
        true
    }

    /// One card this hub holds of a machine, by node id.
    pub fn card(&self, node_id: &str, id: &ThreadId) -> Option<Arc<ThreadCard>> {
        self.lock().get(node_id)?.cards.card(id)
    }

    /// Specific cards held for `node_id` in O(K), ordered by `cardSeq`.
    pub fn cards_by_ids(
        &self,
        node_id: &str,
        ids: &HashSet<ThreadId>,
    ) -> Option<(Arc<MachineRef>, Vec<Arc<ThreadCard>>)> {
        let machines = self.lock();
        let entry = machines.get(node_id)?;
        let mut cards: Vec<_> = ids.iter().filter_map(|id| entry.cards.card(id)).collect();
        cards.sort_by_key(|c| c.card_seq);
        Some((Arc::clone(&entry.machine), cards))
    }

    /// Machines in this hub and whether each holds `id`.
    pub fn thread_machines(&self, id: &ThreadId) -> Vec<(Arc<MachineRef>, bool)> {
        self.lock()
            .values()
            .map(|e| (Arc::clone(&e.machine), e.cards.contains_thread(id)))
            .collect()
    }

    /// What a subscription gets for its remote cursor entries (`None`: a subscription without a cursor; the
    /// entries must be sorted by node id, as the contract reads them). Copied under the lock; the caller sends it.
    pub fn answer(&self, after: Option<&[RemoteCardCursor]>) -> RemoteAnswer {
        let machines = self.lock();
        let entry_of = |node: &str| {
            after.and_then(|list| {
                list.binary_search_by(|c| c.node_id.as_str().cmp(node))
                    .ok()
                    .map(|i| &list[i])
            })
        };
        let mut answer = RemoteAnswer::default();
        for (node, e) in machines.iter() {
            let generation = e.cards.generation();
            let (reset, changes) = match entry_of(node.as_ref()) {
                Some(c) => match e.cards.catch_up(&c.epoch, c.card_seq) {
                    Ok(changes) => (None, changes),
                    Err(_) => {
                        let reason = if c.epoch != *generation {
                            ResetReason::EpochChanged
                        } else if c.card_seq > e.cards.seq() {
                            ResetReason::InvalidCursor
                        } else {
                            ResetReason::TooFarBehind
                        };
                        (Some(reason), every(&e.cards))
                    }
                },
                // a cursor without an entry for this machine: reset, then every card (lane C (b), 2026-11-30)
                None if after.is_some() => (Some(ResetReason::EpochChanged), every(&e.cards)),
                None => (None, every(&e.cards)),
            };
            answer.machines.push(MachineAnswer {
                machine: Arc::clone(&e.machine),
                cursor: RemoteCardCursor {
                    node_id: node.to_string(),
                    epoch: generation.clone(),
                    card_seq: e.cards.seq(),
                },
                reset,
                changes,
                synced: e.synced,
                reachable: e.reachable,
                omitted: e.cards.omitted(),
            });
        }
        if let Some(list) = after {
            let left = self.left.lock().unwrap_or_else(|p| p.into_inner());
            answer.gone = list
                .iter()
                .filter(|c| !machines.contains_key(c.node_id.as_str()))
                .map(|c| {
                    let machine = left.get(&c.node_id).unwrap_or_else(|| {
                        Arc::new(MachineRef {
                            node_id: c.node_id.clone(),
                            name: c.node_id.clone(),
                        })
                    });
                    (machine, c.epoch.clone())
                })
                .collect();
        }
        answer
    }

    /// Every card the host holds of one machine and where that leaves a subscription (no reset decided here): for a
    /// subscription that must start that machine over. None when the machine is not held.
    pub fn answer_one(&self, node_id: &str) -> Option<MachineAnswer> {
        let machines = self.lock();
        let e = machines.get(node_id)?;
        Some(MachineAnswer {
            machine: Arc::clone(&e.machine),
            cursor: RemoteCardCursor {
                node_id: node_id.to_owned(),
                epoch: e.cards.generation().clone(),
                card_seq: e.cards.seq(),
            },
            reset: None,
            changes: every(&e.cards),
            synced: e.synced,
            reachable: e.reachable,
            omitted: e.cards.omitted(),
        })
    }

    /// Per machine counters, sorted by node id.
    pub fn counters(&self) -> Vec<MachineCounters> {
        self.lock()
            .iter()
            .map(|(node, e)| MachineCounters {
                node_id: node.to_string(),
                held: e.cards.len(),
                omitted: e.cards.omitted(),
                replays: e.cards.replays(),
                seq: e.cards.seq(),
                synced: e.synced,
                reachable: e.reachable,
                attached: e.owner != 0,
            })
            .collect()
    }
}

fn every(cards: &MachineCards) -> Vec<CardChange> {
    cards.cards().into_iter().map(CardChange::Changed).collect()
}
