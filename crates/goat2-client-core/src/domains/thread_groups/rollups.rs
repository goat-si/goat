//! The counts of every group, as the hosts report them. They do not depend on which cards the phone holds.

use std::collections::BTreeMap;

use super::wire::{GroupRollupsFrame, RollupKind, RollupRow};

/// A linked machine tells the paired host only of this many groups, those that changed last (`PEER_ROWS_MAX` in
/// `goat2-host-ws`).
const LINKED_MACHINE_GROUPS_MAX: u64 = 5_000;

/// A group as it is on screen. Whoever draws its counts keeps this with them, and a tap marks read up to here, so news that
/// arrived after the counts were drawn stays unread.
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
    omitted_count: u64,
    /// The first rows went past the last top-level group ([has_rows_after_top_level]).
    first_rows_had_top_level: bool,
    rows: BTreeMap<String, RollupRow>,
}

impl MachineRollups {
    fn has_every_group(&self) -> bool {
        self.omitted_count == 0 && self.rows.len() as u64 == self.group_count
    }

    fn has_all_top_level(&self, is_linked: bool) -> bool {
        let host_knew_every_group = !is_linked || self.group_count <= LINKED_MACHINE_GROUPS_MAX;
        self.has_every_group()
            || (self.omitted_count == 0 && self.first_rows_had_top_level && host_knew_every_group)
    }
}

/// A host cuts its first rows off at a limit. It sends the groups under active threads, then every top-level group, then
/// other groups under threads, so one of the last kind shows that no top-level group was cut off.
fn has_rows_after_top_level(rows: &[RollupRow]) -> bool {
    rows.iter()
        .skip_while(|row| !row.is_top_level())
        .any(|row| row.kind == RollupKind::Thread)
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
            omitted_count,
            stale,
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
            omitted_count,
            first_rows_had_top_level: reset && has_rows_after_top_level(&rows),
            rows: BTreeMap::new(),
        });
        held.seq = seq;
        held.stale = stale;
        held.group_count = group_count;
        held.omitted_count = omitted_count;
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

    /// The machines that have reported their counts, None for the paired host.
    pub fn machines(&self) -> impl Iterator<Item = Option<&str>> {
        self.machines.keys().map(Option::as_deref)
    }

    /// The groups whose threads can have a row in the main list.
    pub fn main_list(&self, node_id: Option<&str>) -> impl Iterator<Item = &RollupRow> {
        self.rows(node_id).filter(|row| row.is_in_main_list())
    }

    /// Whether every group of the machine has a row here. A host leaves some out of a long first answer.
    pub fn has_every_group(&self, node_id: Option<&str>) -> bool {
        self.machine(node_id)
            .is_some_and(MachineRollups::has_every_group)
    }

    /// The groups under no thread.
    pub fn top_level(&self, node_id: Option<&str>) -> impl Iterator<Item = &RollupRow> {
        self.rows(node_id).filter(|row| row.is_top_level())
    }

    /// Whether [Self::top_level] is known to hold every such group of the machine.
    pub fn has_all_top_level(&self, node_id: Option<&str>) -> bool {
        self.machine(node_id)
            .is_some_and(|m| m.has_all_top_level(node_id.is_some()))
    }

    /// The store epoch the machine's rows belong to.
    pub fn epoch(&self, node_id: Option<&str>) -> Option<&str> {
        self.machine(node_id).map(|m| m.epoch.as_str())
    }

    /// Whether the machine has reported its counts.
    pub fn is_known(&self, node_id: Option<&str>) -> bool {
        self.machine(node_id).is_some()
    }

    /// Whether the counts are the last known ones of a machine that is offline.
    pub fn is_stale(&self, node_id: Option<&str>) -> bool {
        self.machine(node_id).is_some_and(|m| m.stale)
    }

    /// The place of a row, to keep with its counts when they are drawn.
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
