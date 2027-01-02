//! Bounded O(1) lookup table for recently departed machines.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use goat2_contracts::MachineRef;

pub(super) struct LeftHistory {
    max_entries: usize,
    next_seq: u64,
    order: VecDeque<(u64, Arc<str>)>,
    by_id: HashMap<Arc<str>, (u64, Arc<MachineRef>)>,
}

impl LeftHistory {
    pub(super) fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            next_seq: 0,
            order: VecDeque::new(),
            by_id: HashMap::new(),
        }
    }

    pub(super) fn record(&mut self, machine: Arc<MachineRef>) {
        self.next_seq += 1;
        let seq = self.next_seq;
        let id: Arc<str> = Arc::from(machine.node_id.as_str());
        self.by_id.insert(Arc::clone(&id), (seq, machine));
        self.order.push_back((seq, id));
        while self.by_id.len() > self.max_entries {
            let Some((old_seq, old_id)) = self.order.pop_front() else {
                break;
            };
            if self.by_id.get(&old_id).is_some_and(|(s, _)| *s == old_seq) {
                self.by_id.remove(&old_id);
            }
        }
        if self.order.len() > self.max_entries * 2 {
            self.order
                .retain(|(s, id)| self.by_id.get(id).is_some_and(|(cur, _)| cur == s));
        }
    }

    pub(super) fn get(&self, node_id: &str) -> Option<Arc<MachineRef>> {
        self.by_id.get(node_id).map(|(_, m)| Arc::clone(m))
    }
}
