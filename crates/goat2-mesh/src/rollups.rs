//! The group rows a linked machine reports beside its cards (mesh capability `group_rollups/1`).
//!
//! The owner counts all of its threads, so these rows stay exact where this hub's projection leaves cards out. Epoch
//! and sequences are the owner's: a group read names them and is answered by the owner.

use std::collections::{BTreeMap, HashMap, HashSet};

use goat2_contracts::{Epoch, GroupKind, GroupRollupCounts, GroupRollupSummary, ThreadId};

/// Threads one machine's projection watches for clients that paged them in.
pub const MAX_WATCHED: usize = 65_536;

/// One `group_rollups` frame of a linked machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollupFrame {
    pub epoch: Epoch,
    pub seq: u64,
    pub reset: bool,
    pub rows: Vec<GroupRollupSummary>,
    pub totals: GroupRollupCounts,
    pub group_count: u32,
    pub unread_pending: u32,
}

/// A linked machine's rows as this hub holds them, for a reader that last read at `at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineRows {
    pub epoch: Epoch,
    pub seq: u64,
    /// The rows start over: the reader read before the owner's epoch or its last reset.
    pub reset: bool,
    pub rows: Vec<GroupRollupSummary>,
    pub totals: GroupRollupCounts,
    pub group_count: u32,
    pub unread_pending: u32,
    /// The machine is not linked now.
    pub stale: bool,
    /// What the reader passes next time.
    pub at: u64,
}

/// The rows of one machine. `at` counts this hub's own changes to them.
#[derive(Debug)]
pub struct MachineRollups {
    epoch: Epoch,
    seq: u64,
    rows: HashMap<String, (GroupRollupSummary, u64)>,
    changed: BTreeMap<u64, String>,
    totals: GroupRollupCounts,
    group_count: u32,
    unread_pending: u32,
    at: u64,
    reset_at: u64,
}

impl MachineRollups {
    /// Take one frame. Rows of another epoch are never mixed: without `reset` they wait for the owner's reset.
    pub fn apply(held: &mut Option<Self>, frame: RollupFrame) -> bool {
        let at = held.as_ref().map_or(1, |h| h.at + 1);
        if frame.reset {
            *held = Some(Self {
                epoch: frame.epoch.clone(),
                seq: 0,
                rows: HashMap::new(),
                changed: BTreeMap::new(),
                totals: GroupRollupCounts::default(),
                group_count: 0,
                unread_pending: 0,
                at,
                reset_at: at,
            });
        }
        let Some(own) = held.as_mut().filter(|h| h.epoch == frame.epoch) else {
            return false;
        };
        own.at = at;
        own.seq = frame.seq;
        own.totals = frame.totals;
        own.group_count = frame.group_count;
        own.unread_pending = frame.unread_pending;
        for row in frame.rows {
            // each row gets its own place, so a bounded read can stop between two rows
            own.at += 1;
            let key = row.group_key.clone();
            if let Some((_, before)) = own.rows.insert(key.clone(), (row, own.at)) {
                own.changed.remove(&before);
            }
            own.changed.insert(own.at, key);
        }
        true
    }

    /// Up to `max` rows that changed after `at`, oldest change first.
    pub fn since(&self, at: u64, max: usize, stale: bool) -> MachineRows {
        let reset = at < self.reset_at;
        let mut rows = Vec::new();
        let mut next = self.at;
        for (changed, key) in self.changed.range(at.saturating_add(1)..) {
            if rows.len() >= max {
                break;
            }
            if let Some((row, _)) = self.rows.get(key) {
                // a reader that starts over holds nothing an empty row could remove
                if !reset || row.total > 0 {
                    rows.push(row.clone());
                }
            }
            next = *changed;
        }
        if rows.len() < max {
            next = self.at;
        }
        MachineRows {
            epoch: self.epoch.clone(),
            seq: self.seq,
            reset,
            rows,
            totals: self.totals,
            group_count: self.group_count,
            unread_pending: self.unread_pending,
            stale,
            at: next,
        }
    }

    /// The rows under `owners` that hold threads.
    pub fn under(&self, owners: &[ThreadId]) -> Vec<GroupRollupSummary> {
        let owners: HashSet<&ThreadId> = owners.iter().collect();
        self.rows
            .values()
            .map(|(row, _)| row)
            .filter(|row| row.total > 0)
            .filter(|row| {
                row.owner_thread_id
                    .as_ref()
                    .is_some_and(|owner| owners.contains(owner))
            })
            .cloned()
            .collect()
    }

    /// The first rows of a reader: the groups under `owners`, then those under no thread, then the last changed.
    pub fn first(&self, owners: &[ThreadId], max: usize, stale: bool) -> MachineRows {
        let owners: HashSet<&ThreadId> = owners.iter().collect();
        let row = |key: &String| self.rows.get(key).map(|(row, _)| row);
        let owned = self.changed.values().rev().filter(|key| {
            row(key)
                .and_then(|row| row.owner_thread_id.as_ref())
                .is_some_and(|owner| owners.contains(owner))
        });
        let top = self
            .changed
            .values()
            .rev()
            .filter(|key| row(key).is_some_and(|row| row.kind != GroupKind::Thread));
        let mut seen = HashSet::new();
        let rows = owned
            .chain(top)
            .chain(self.changed.values().rev())
            .filter(|key| seen.insert(*key))
            .filter_map(row)
            .filter(|row| row.total > 0)
            .take(max)
            .cloned()
            .collect();
        MachineRows {
            epoch: self.epoch.clone(),
            seq: self.seq,
            reset: true,
            rows,
            totals: self.totals,
            group_count: self.group_count,
            unread_pending: self.unread_pending,
            stale,
            at: self.at,
        }
    }
}

/// Threads clients paged in that the projection may not hold: the [MAX_WATCHED] paged in last.
#[derive(Debug, Default)]
pub struct Watched {
    /// When each was paged in last.
    ids: HashMap<ThreadId, u64>,
    order: BTreeMap<u64, ThreadId>,
    next: u64,
}

impl Watched {
    pub fn add(&mut self, id: ThreadId) {
        self.next += 1;
        if let Some(before) = self.ids.insert(id.clone(), self.next) {
            self.order.remove(&before);
        }
        self.order.insert(self.next, id);
        if self.order.len() > MAX_WATCHED
            && let Some((_, oldest)) = self.order.pop_first()
        {
            self.ids.remove(&oldest);
        }
    }

    pub fn contains(&self, id: &ThreadId) -> bool {
        self.ids.contains_key(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ThreadId> {
        self.ids.keys()
    }
}

#[cfg(test)]
#[path = "rollups_tests.rs"]
mod tests;
