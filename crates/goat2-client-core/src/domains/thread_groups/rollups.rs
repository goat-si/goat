//! The counts of every group, as the hosts report them. They do not depend on which cards the phone holds.

use std::collections::BTreeMap;

use super::wire::{GroupRollupsFrame, RollupRow};

/// What the person saw of a group when they asked to mark it read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenGroup {
    /// None for the paired host itself.
    pub node_id: Option<String>,
    pub group_key: String,
    pub until_seq: u64,
    pub epoch: String,
}

#[derive(Clone, Debug)]
struct MachineRollups {
    epoch: String,
    seq: u64,
    stale: bool,
    group_count: u64,
    rows: BTreeMap<String, RollupRow>,
}

/// Rows of one paired host and the machines linked to it.
#[derive(Clone, Debug, Default)]
pub struct GroupRollups {
    machines: BTreeMap<Option<String>, MachineRollups>,
}

impl GroupRollups {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes a frame. Returns false, and changes nothing, for an older frame and for a change of an epoch whose
    /// reset has not arrived.
    pub fn apply(&mut self, frame: GroupRollupsFrame) -> bool {
        let GroupRollupsFrame {
            node_id,
            epoch,
            seq,
            reset,
            rows,
            group_count,
            stale,
            ..
        } = frame;
        if reset {
            self.machines.remove(&node_id);
        } else if self
            .machines
            .get(&node_id)
            .is_none_or(|held| held.epoch != epoch || held.seq > seq)
        {
            return false;
        }
        let held = self.machines.entry(node_id).or_insert(MachineRollups {
            epoch,
            seq,
            stale,
            group_count,
            rows: BTreeMap::new(),
        });
        held.seq = seq;
        held.stale = stale;
        held.group_count = group_count;
        for row in rows {
            if row.total == 0 {
                held.rows.remove(&row.group_key);
            } else {
                held.rows.insert(row.group_key.clone(), row);
            }
        }
        true
    }

    /// Drops one machine's rows, for a `cards_reset` that names it or a machine that was removed.
    pub fn clear_machine(&mut self, node_id: Option<&str>) {
        self.machines.remove(&node_id.map(str::to_owned));
    }

    /// Drops everything, for a `cards_reset` without a machine.
    pub fn clear(&mut self) {
        self.machines.clear();
    }

    pub fn row(&self, node_id: Option<&str>, group_key: &str) -> Option<&RollupRow> {
        self.machine(node_id)?.rows.get(group_key)
    }

    pub fn rows(&self, node_id: Option<&str>) -> impl Iterator<Item = &RollupRow> {
        self.machine(node_id)
            .into_iter()
            .flat_map(|m| m.rows.values())
    }

    /// Groups the machine has, also those without a row here.
    pub fn group_count(&self, node_id: Option<&str>) -> u64 {
        self.machine(node_id).map_or(0, |m| m.group_count)
    }

    /// Whether the machine has reported its counts.
    pub fn is_known(&self, node_id: Option<&str>) -> bool {
        self.machine(node_id).is_some()
    }

    /// Whether the counts are the last known ones of a machine that is offline.
    pub fn is_stale(&self, node_id: Option<&str>) -> bool {
        self.machine(node_id).is_some_and(|m| m.stale)
    }

    /// Notes the row on screen. Take this at the tap, so news that arrives later stays unread.
    pub fn seen(&self, node_id: Option<&str>, group_key: &str) -> Option<SeenGroup> {
        let machine = self.machine(node_id)?;
        let row = machine.rows.get(group_key)?;
        Some(SeenGroup {
            node_id: node_id.map(str::to_owned),
            group_key: row.group_key.clone(),
            until_seq: row.latest_seq,
            epoch: machine.epoch.clone(),
        })
    }

    fn machine(&self, node_id: Option<&str>) -> Option<&MachineRollups> {
        self.machines.get(&node_id.map(str::to_owned))
    }
}
