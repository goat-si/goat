// Parity-Pair: packages/goat2-client/src/fleet.ts
//! Project complete machine records; absence in a full summary means removal.
//! A separate FIFO of dirty keys makes small drains independent of fleet size.

use std::collections::{BTreeMap, VecDeque};

pub const MEMBERSHIP: u8 = 1;
pub const STATE: u8 = 2;
pub const COUNTERS: u8 = 4;
pub const LIVE_HEADS: u8 = 8;
pub const METADATA: u8 = 16;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FleetProjectorStats {
    pub frames_in: u64,
    pub frames_suppressed: u64,
    pub machines_tracked: u64,
    pub dirty_emitted: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FleetCounts {
    pub running: Option<u32>,
    pub waiting: Option<u32>,
    pub threads: Option<u32>,
    pub agents: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetMachineEntry {
    pub node_id: String,
    pub state: String,
    pub counts: FleetCounts,
    /// Stable content digest supplied by the live-heads decoder.
    pub live_heads_hash: u64,
    /// Stable digest of all presentation fields, including future extensions.
    pub metadata_hash: u64,
    pub hidden: bool,
    pub enabled: bool,
    pub cached: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct FleetChange {
    pub node_id: String,
    /// None is a tombstone for a machine removed from the summary.
    pub entry: Option<FleetMachineEntry>,
    pub mask: u8,
    pub revision: u64,
}

#[derive(Debug, Default)]
pub struct FleetDeltaProjector {
    machines: BTreeMap<String, FleetMachineEntry>,
    dirty: BTreeMap<String, u8>,
    order: VecDeque<String>,
    frames_in: u64,
    frames_suppressed: u64,
    revision: u64,
}

impl FleetDeltaProjector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn machine_count(&self) -> usize {
        self.machines.len()
    }

    pub fn stats(&self) -> FleetProjectorStats {
        FleetProjectorStats {
            frames_in: self.frames_in,
            frames_suppressed: self.frames_suppressed,
            machines_tracked: self.machine_count() as u64,
            dirty_emitted: self.revision,
        }
    }

    /// Reconcile authoritative membership. Last record wins for duplicate keys.
    pub fn apply_summary(&mut self, entries: impl IntoIterator<Item = FleetMachineEntry>) {
        self.frames_in += 1;
        let summary: BTreeMap<_, _> = entries
            .into_iter()
            .map(|entry| (entry.node_id.clone(), entry))
            .collect();
        let removed: Vec<_> = self
            .machines
            .keys()
            .filter(|id| !summary.contains_key(*id))
            .cloned()
            .collect();
        for id in removed {
            self.remove_entry(&id);
        }
        for entry in summary.into_values() {
            self.upsert(entry);
        }
    }

    /// Upsert one machine in O(log N), retaining all reasons since its last drain.
    pub fn apply_delta(&mut self, entry: FleetMachineEntry) -> bool {
        !self.apply_delta_frame([entry], [], true)
    }

    /// Apply updates before removals. Count a whole wire delta once, regardless
    /// of how many machines it contains. Returns true only for a suppressed frame.
    pub fn apply_delta_frame<'a>(
        &mut self,
        entries: impl IntoIterator<Item = FleetMachineEntry>,
        removed: impl IntoIterator<Item = &'a str>,
        allow_suppression: bool,
    ) -> bool {
        self.frames_in += 1;
        let mut has_updates = false;
        let mut publish = !allow_suppression;
        for entry in entries {
            has_updates = true;
            publish |= self.upsert(entry);
        }
        for id in removed {
            publish = true;
            self.remove_entry(id);
        }
        let suppressed = has_updates && !publish;
        self.frames_suppressed += u64::from(suppressed);
        suppressed
    }

    fn upsert(&mut self, entry: FleetMachineEntry) -> bool {
        let mut mask = 0;
        if let Some(old) = self.machines.get(&entry.node_id) {
            if old.hidden != entry.hidden || old.enabled != entry.enabled {
                mask |= MEMBERSHIP;
            }
            if old.state != entry.state || old.cached != entry.cached {
                mask |= STATE;
            }
            if old.counts != entry.counts {
                mask |= COUNTERS;
            }
            if old.metadata_hash != entry.metadata_hash {
                mask |= METADATA;
            }
            if old.live_heads_hash != entry.live_heads_hash {
                mask |= LIVE_HEADS;
            }
        } else {
            mask = MEMBERSHIP | STATE | COUNTERS | LIVE_HEADS;
        }
        if mask == 0 {
            return false;
        }
        self.mark(&entry.node_id, mask);
        self.machines.insert(entry.node_id.clone(), entry);
        true
    }

    pub fn remove(&mut self, node_id: &str) -> bool {
        self.frames_in += 1;
        self.remove_entry(node_id)
    }

    fn remove_entry(&mut self, node_id: &str) -> bool {
        if self.machines.remove(node_id).is_none() {
            return false;
        }
        self.mark(node_id, MEMBERSHIP);
        true
    }

    fn mark(&mut self, node_id: &str, mask: u8) {
        if let Some(bits) = self.dirty.get_mut(node_id) {
            *bits |= mask;
        } else {
            self.order.push_back(node_id.to_owned());
            self.dirty.insert(node_id.to_owned(), mask);
        }
    }

    /// Revisions number emitted records in order across all drains.
    pub fn drain_dirty(&mut self, max_entries: usize) -> Vec<FleetChange> {
        let count = max_entries.min(self.order.len());
        let mut out = Vec::with_capacity(count);
        for node_id in self.order.drain(..count) {
            let mask = self.dirty.remove(&node_id).unwrap_or_default();
            self.revision += 1;
            out.push(FleetChange {
                entry: self.machines.get(&node_id).cloned(),
                node_id,
                mask,
                revision: self.revision,
            });
        }
        out
    }
}
