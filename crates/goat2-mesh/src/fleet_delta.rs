//! Scale-safe incremental fleet state and delta distribution for 100-1,000+ machine meshes.
//!
//! Replaces O(N^2) full-fleet broadcasts with:
//! - O(log N) per-machine mutations that emit compact [`FleetDelta`] records
//! - Deterministic CRDT merge semantics (total-order tie-breaking on equal versions, versioned
//!   heartbeats, and bounded removal tombstones up to [`MAX_TOMBSTONES`])
//! - Bounded delta log retention ([`MAX_DELTA_LOG`]) with explicit `floor_seq` eviction
//! - O(K) incremental [`FleetDeltaHub::catch_up`] range reads and O(log N + page) paginated
//!   [`FleetDeltaHub::snapshot_page`] fallback when a peer falls behind `floor_seq`
//! - O(fanout) bounded-fanout peer selection ([`select_gossip_targets`], `ceil(log2(N))` capped
//!   at [`DEFAULT_GOSSIP_FANOUT`]), giving O(N log N) cluster-wide convergence instead of O(N^2).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ops::Bound;

use serde::{Deserialize, Serialize};

use crate::remote::MAX_FLEET_MACHINES;

/// Maximum incremental delta records retained in memory before raising `floor_seq`.
pub const MAX_DELTA_LOG: usize = 8_192;

/// Maximum removal tombstones tracked per hub to prevent late upserts from resurrecting removed
/// machines while keeping memory strictly bounded.
pub const MAX_TOMBSTONES: usize = 4_096;

/// Upper bound on per-round gossip fan-out (`ceil(log2(N))` capped here).
pub const DEFAULT_GOSSIP_FANOUT: usize = 16;

/// Default page size for paginated resync snapshots when a cursor falls behind `floor_seq`.
pub const DEFAULT_SNAPSHOT_PAGE_SIZE: usize = 128;

/// Compact fleet presence and capacity state for one remote machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetNodeState {
    pub node_id: String,
    pub name: String,
    pub reachable: bool,
    /// Monotonic per-node state version (higher wins during gossip convergence).
    pub version: u64,
    pub last_seen_ms: u64,
    pub held_cards: u32,
    pub omitted_cards: u32,
    pub relay_only: bool,
}

impl FleetNodeState {
    /// Total-order merge key used to break ties deterministically when two updates carry the same
    /// `version`, ensuring replicas converge identically in any delivery order without ping-pong.
    fn merge_key(&self) -> (u64, u64, bool, u32, u32, bool, &str) {
        (
            self.version,
            self.last_seen_ms,
            self.reachable,
            self.held_cards,
            self.omitted_cards,
            self.relay_only,
            self.name.as_str(),
        )
    }
}

/// One incremental fleet state change (never a full N-machine snapshot).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FleetDelta {
    Upsert(FleetNodeState),
    Heartbeat {
        node_id: String,
        version: u64,
        observed_at_ms: u64,
        reachable: bool,
    },
    Remove {
        node_id: String,
        version: u64,
    },
}

/// One sequenced entry in the incremental fleet delta log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetDeltaRecord {
    pub seq: u64,
    pub delta: FleetDelta,
}

/// Client or peer catch-up cursor into a [`FleetDeltaHub`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetCursor {
    pub epoch: u64,
    pub seq: u64,
}

/// Result of an O(K) incremental [`FleetDeltaHub::catch_up`] read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetDeltaBatch {
    pub epoch: u64,
    pub floor_seq: u64,
    pub head_seq: u64,
    pub records: Vec<FleetDeltaRecord>,
}

/// One sorted page of fleet state returned for bounded resync fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetSnapshotPage {
    pub epoch: u64,
    pub head_seq: u64,
    pub items: Vec<FleetNodeState>,
    pub next_after: Option<String>,
    pub total_nodes: usize,
}

/// Why an incremental catch-up could not be served from the bounded delta log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatchUpError {
    #[error(
        "cursor seq {requested_seq} is behind delta floor {floor_seq} (head {head_seq}); paginated resync required"
    )]
    ResyncRequired {
        requested_seq: u64,
        floor_seq: u64,
        head_seq: u64,
    },
    #[error("cursor seq {requested_seq} is ahead of head {head_seq}")]
    AheadOfHead { requested_seq: u64, head_seq: u64 },
    #[error("cursor epoch {requested_epoch} does not match hub epoch {current_epoch}")]
    EpochMismatch {
        requested_epoch: u64,
        current_epoch: u64,
    },
}

/// Why a fleet mutation was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FleetError {
    #[error("fleet hub reached maximum capacity ({max_nodes} nodes)")]
    Full { max_nodes: usize },
    #[error("fleet node {0} not found")]
    UnknownNode(String),
}

/// Bounded O(1) tombstone table mapping removed `node_id`s to their highest removed version,
/// with FIFO eviction at `max_tombstones`.
#[derive(Debug, Clone)]
struct Tombstones {
    max_tombstones: usize,
    next_seq: u64,
    order: VecDeque<(u64, String)>,
    /// `node_id -> (insert_seq, removed_version)`
    by_id: HashMap<String, (u64, u64)>,
}

impl Tombstones {
    fn new(max_tombstones: usize) -> Self {
        Self {
            max_tombstones,
            next_seq: 0,
            order: VecDeque::new(),
            by_id: HashMap::new(),
        }
    }

    fn version(&self, node_id: &str) -> Option<u64> {
        self.by_id.get(node_id).map(|(_, v)| *v)
    }

    fn len(&self) -> usize {
        self.by_id.len()
    }

    /// Records `version` for `node_id` if strictly higher than any existing tombstone. Returns
    /// `true` if the tombstone table advanced.
    fn record(&mut self, node_id: &str, version: u64) -> bool {
        if self.max_tombstones == 0 {
            return false;
        }
        if let Some((_, existing_ver)) = self.by_id.get(node_id)
            && *existing_ver >= version
        {
            return false;
        }
        self.next_seq += 1;
        let seq = self.next_seq;
        let id = node_id.to_owned();
        self.by_id.insert(id.clone(), (seq, version));
        self.order.push_back((seq, id));
        while self.by_id.len() > self.max_tombstones {
            let Some((old_seq, old_id)) = self.order.pop_front() else {
                break;
            };
            if self.by_id.get(&old_id).is_some_and(|(s, _)| *s == old_seq) {
                self.by_id.remove(&old_id);
            }
        }
        if self.order.len() > self.max_tombstones.saturating_mul(2) {
            self.order
                .retain(|(s, id)| self.by_id.get(id).is_some_and(|(cur, _)| cur == s));
        }
        true
    }
}

/// Bounded incremental fleet state store and delta log with CRDT convergence semantics.
#[derive(Debug, Clone)]
pub struct FleetDeltaHub {
    epoch: u64,
    max_nodes: usize,
    max_delta_log: usize,
    seq: u64,
    floor_seq: u64,
    nodes: BTreeMap<String, FleetNodeState>,
    deltas: BTreeMap<u64, FleetDeltaRecord>,
    tombstones: Tombstones,
}

impl Default for FleetDeltaHub {
    fn default() -> Self {
        Self::new()
    }
}

impl FleetDeltaHub {
    /// Creates a hub with default scale limits ([`MAX_FLEET_MACHINES`] nodes, [`MAX_DELTA_LOG`]
    /// retained deltas, [`MAX_TOMBSTONES`] removal tombstones).
    pub fn new() -> Self {
        Self::with_limits(1, MAX_FLEET_MACHINES, MAX_DELTA_LOG)
    }

    /// Creates a hub with explicit epoch, capacity, and delta log bounds.
    pub fn with_limits(epoch: u64, max_nodes: usize, max_delta_log: usize) -> Self {
        Self::with_tombstone_limit(epoch, max_nodes, max_delta_log, MAX_TOMBSTONES)
    }

    /// Creates a hub with explicit tombstone bound as well (useful for deterministic testing).
    pub fn with_tombstone_limit(
        epoch: u64,
        max_nodes: usize,
        max_delta_log: usize,
        max_tombstones: usize,
    ) -> Self {
        Self {
            epoch,
            max_nodes,
            max_delta_log,
            seq: 0,
            floor_seq: 0,
            nodes: BTreeMap::new(),
            deltas: BTreeMap::new(),
            tombstones: Tombstones::new(max_tombstones),
        }
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn head_seq(&self) -> u64 {
        self.seq
    }

    pub fn floor_seq(&self) -> u64 {
        self.floor_seq
    }

    pub fn cursor(&self) -> FleetCursor {
        FleetCursor {
            epoch: self.epoch,
            seq: self.seq,
        }
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn delta_log_len(&self) -> usize {
        self.deltas.len()
    }

    pub fn tombstone_len(&self) -> usize {
        self.tombstones.len()
    }

    pub fn get(&self, node_id: &str) -> Option<&FleetNodeState> {
        self.nodes.get(node_id)
    }

    /// Inserts or replaces a machine's fleet state in O(log N) and records one compact delta.
    pub fn upsert(&mut self, state: FleetNodeState) -> Result<FleetDeltaRecord, FleetError> {
        if !self.nodes.contains_key(&state.node_id) && self.nodes.len() >= self.max_nodes {
            return Err(FleetError::Full {
                max_nodes: self.max_nodes,
            });
        }
        self.nodes.insert(state.node_id.clone(), state.clone());
        Ok(self.push_delta(FleetDelta::Upsert(state)))
    }

    /// Updates a machine's liveness timestamp and reachability in O(log N) without resending its
    /// full metadata.
    pub fn heartbeat(
        &mut self,
        node_id: &str,
        observed_at_ms: u64,
        reachable: bool,
    ) -> Result<FleetDeltaRecord, FleetError> {
        let Some(entry) = self.nodes.get_mut(node_id) else {
            return Err(FleetError::UnknownNode(node_id.to_owned()));
        };
        entry.last_seen_ms = entry.last_seen_ms.max(observed_at_ms);
        entry.reachable = reachable;
        let version = entry.version;
        let updated_seen_ms = entry.last_seen_ms;
        Ok(self.push_delta(FleetDelta::Heartbeat {
            node_id: node_id.to_owned(),
            version,
            observed_at_ms: updated_seen_ms,
            reachable,
        }))
    }

    /// Removes a machine in O(log N), records a removal tombstone at its current version, and
    /// emits a compact versioned removal delta.
    pub fn remove(&mut self, node_id: &str) -> Option<FleetDeltaRecord> {
        let removed = self.nodes.remove(node_id)?;
        let version = self
            .tombstones
            .version(node_id)
            .map_or(removed.version, |prev| prev.max(removed.version));
        self.tombstones.record(node_id, version);
        Some(self.push_delta(FleetDelta::Remove {
            node_id: node_id.to_owned(),
            version,
        }))
    }

    /// Applies an incoming CRDT delta idempotently:
    /// - `Upsert`: ignored if suppressed by a removal tombstone (`version <= tombstone_version`)
    ///   or if its total-order [`FleetNodeState::merge_key`] is `<=` the local state.
    /// - `Heartbeat`: ignored if suppressed by a tombstone, missing locally, older `version`, or
    ///   same `version` with `observed_at_ms <= current.last_seen_ms`.
    /// - `Remove`: ignored if `version < current.version` (cannot delete a newer re-joined node);
    ///   otherwise removes any live entry and records a bounded tombstone at `version` so late
    ///   upserts cannot resurrect the node.
    pub fn apply_delta(
        &mut self,
        delta: FleetDelta,
    ) -> Result<Option<FleetDeltaRecord>, FleetError> {
        match delta {
            FleetDelta::Upsert(state) => {
                if self
                    .tombstones
                    .version(&state.node_id)
                    .is_some_and(|tv| state.version <= tv)
                {
                    return Ok(None);
                }
                if let Some(existing) = self.nodes.get(&state.node_id)
                    && state.merge_key() <= existing.merge_key()
                {
                    return Ok(None);
                }
                self.upsert(state).map(Some)
            }
            FleetDelta::Heartbeat {
                node_id,
                version,
                observed_at_ms,
                reachable,
            } => {
                if self
                    .tombstones
                    .version(&node_id)
                    .is_some_and(|tv| version <= tv)
                {
                    return Ok(None);
                }
                let Some(existing) = self.nodes.get_mut(&node_id) else {
                    return Ok(None);
                };
                if version < existing.version
                    || (version == existing.version && observed_at_ms <= existing.last_seen_ms)
                {
                    return Ok(None);
                }
                existing.version = existing.version.max(version);
                existing.last_seen_ms = observed_at_ms;
                existing.reachable = reachable;
                let applied_version = existing.version;
                Ok(Some(self.push_delta(FleetDelta::Heartbeat {
                    node_id,
                    version: applied_version,
                    observed_at_ms,
                    reachable,
                })))
            }
            FleetDelta::Remove { node_id, version } => {
                if let Some(existing) = self.nodes.get(&node_id) {
                    if version < existing.version {
                        return Ok(None);
                    }
                    self.nodes.remove(&node_id);
                    self.tombstones.record(&node_id, version);
                    return Ok(Some(
                        self.push_delta(FleetDelta::Remove { node_id, version }),
                    ));
                }
                if self.tombstones.record(&node_id, version) {
                    Ok(Some(
                        self.push_delta(FleetDelta::Remove { node_id, version }),
                    ))
                } else {
                    Ok(None)
                }
            }
        }
    }

    /// Performs an O(K) range read for all deltas strictly after `after_seq`.
    /// Returns [`CatchUpError::ResyncRequired`] if `after_seq < floor_seq`.
    pub fn catch_up(&self, after_seq: u64) -> Result<FleetDeltaBatch, CatchUpError> {
        self.catch_up_limited(after_seq, usize::MAX)
    }

    /// Like [`Self::catch_up`], validating [`FleetCursor::epoch`] as well.
    pub fn catch_up_cursor(&self, cursor: FleetCursor) -> Result<FleetDeltaBatch, CatchUpError> {
        if cursor.epoch != self.epoch {
            return Err(CatchUpError::EpochMismatch {
                requested_epoch: cursor.epoch,
                current_epoch: self.epoch,
            });
        }
        self.catch_up(cursor.seq)
    }

    /// Bounded O(K) range read returning at most `max_records` deltas strictly after `after_seq`.
    pub fn catch_up_limited(
        &self,
        after_seq: u64,
        max_records: usize,
    ) -> Result<FleetDeltaBatch, CatchUpError> {
        if after_seq > self.seq {
            return Err(CatchUpError::AheadOfHead {
                requested_seq: after_seq,
                head_seq: self.seq,
            });
        }
        if after_seq < self.floor_seq {
            return Err(CatchUpError::ResyncRequired {
                requested_seq: after_seq,
                floor_seq: self.floor_seq,
                head_seq: self.seq,
            });
        }
        let records = self
            .deltas
            .range((Bound::Excluded(after_seq), Bound::Unbounded))
            .take(max_records)
            .map(|(_, record)| record.clone())
            .collect();
        Ok(FleetDeltaBatch {
            epoch: self.epoch,
            floor_seq: self.floor_seq,
            head_seq: self.seq,
            records,
        })
    }

    /// Returns one sorted page of fleet state in O(log N + page_size) for resync fallback when a
    /// peer fell behind `floor_seq` or changed epoch.
    pub fn snapshot_page(&self, after_node_id: Option<&str>, limit: usize) -> FleetSnapshotPage {
        let limit = limit.max(1);
        let range = match after_node_id {
            Some(after) => self
                .nodes
                .range::<str, _>((Bound::Excluded(after), Bound::Unbounded)),
            None => self
                .nodes
                .range::<str, _>((Bound::Unbounded, Bound::Unbounded)),
        };
        let mut items = Vec::with_capacity(limit.min(self.nodes.len()));
        let mut iter = range;
        for (_, node) in (&mut iter).take(limit) {
            items.push(node.clone());
        }
        let has_more = iter.next().is_some();
        let next_after = if has_more {
            items.last().map(|n| n.node_id.clone())
        } else {
            None
        };
        FleetSnapshotPage {
            epoch: self.epoch,
            head_seq: self.seq,
            items,
            next_after,
            total_nodes: self.nodes.len(),
        }
    }

    fn push_delta(&mut self, delta: FleetDelta) -> FleetDeltaRecord {
        self.seq += 1;
        let record = FleetDeltaRecord {
            seq: self.seq,
            delta,
        };
        if self.max_delta_log == 0 {
            self.floor_seq = self.seq;
            return record;
        }
        self.deltas.insert(record.seq, record.clone());
        while self.deltas.len() > self.max_delta_log {
            let Some((evicted_seq, _)) = self.deltas.pop_first() else {
                break;
            };
            self.floor_seq = self.floor_seq.max(evicted_seq);
        }
        record
    }
}

/// Bounded-fanout gossip sizing policy: `ceil(log2(N))` capped at `max_fanout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GossipFanout {
    max_fanout: usize,
}

impl Default for GossipFanout {
    fn default() -> Self {
        Self {
            max_fanout: DEFAULT_GOSSIP_FANOUT,
        }
    }
}

impl GossipFanout {
    pub const fn new(max_fanout: usize) -> Self {
        Self { max_fanout }
    }

    /// Computes `ceil(log2(cluster_size))` clamped to `[1, max_fanout]` (0 for `<= 1` node).
    pub fn for_cluster_size(&self, cluster_size: usize) -> usize {
        if cluster_size <= 1 || self.max_fanout == 0 {
            return 0;
        }
        let log2_ceil = (usize::BITS - (cluster_size - 1).leading_zeros()) as usize;
        log2_ceil.clamp(1, self.max_fanout)
    }

    /// Selects up to `for_cluster_size(peers.len())` distinct peers excluding `self_id`.
    pub fn select<'a>(&self, self_id: &str, peers: &'a [String], round: u64) -> Vec<&'a str> {
        let fanout = self.for_cluster_size(peers.len());
        select_gossip_targets(self_id, peers, round, fanout)
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Deterministically selects up to `fanout` distinct peers from `peers` (excluding `self_id`) in
/// O(fanout) time and O(fanout) space, without scanning or cloning the full peer list.
pub fn select_gossip_targets<'a>(
    self_id: &str,
    peers: &'a [String],
    round: u64,
    fanout: usize,
) -> Vec<&'a str> {
    if fanout == 0 || peers.is_empty() {
        return Vec::new();
    }
    if peers.len() <= fanout + 1 {
        return peers
            .iter()
            .map(String::as_str)
            .filter(|id| *id != self_id)
            .take(fanout)
            .collect();
    }

    let mut seed = fnv1a_64(self_id.as_bytes()) ^ round.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut picked = HashSet::with_capacity(fanout);
    let mut out = Vec::with_capacity(fanout);
    let n = peers.len();

    // O(fanout) randomized probes with deterministic fallback stride if collisions occur.
    let probe_budget = fanout.saturating_mul(4);
    for _ in 0..probe_budget {
        if out.len() == fanout {
            break;
        }
        let idx = (splitmix64(&mut seed) as usize) % n;
        let candidate = peers[idx].as_str();
        if candidate != self_id && picked.insert(idx) {
            out.push(candidate);
        }
    }
    if out.len() < fanout {
        let start = (splitmix64(&mut seed) as usize) % n;
        for offset in 0..n {
            if out.len() == fanout {
                break;
            }
            let idx = (start + offset) % n;
            let candidate = peers[idx].as_str();
            if candidate != self_id && picked.insert(idx) {
                out.push(candidate);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, version: u64, seen: u64) -> FleetNodeState {
        FleetNodeState {
            node_id: id.to_owned(),
            name: format!("machine-{id}"),
            reachable: true,
            version,
            last_seen_ms: seen,
            held_cards: 10,
            omitted_cards: 0,
            relay_only: false,
        }
    }

    #[test]
    fn incremental_catch_up_eviction_and_paginated_resync() {
        let mut hub = FleetDeltaHub::with_limits(7, 1_024, 4);
        for i in 0..6u64 {
            hub.upsert(node(&format!("n{i:02}"), 1, 100 + i))
                .expect("upsert");
        }
        assert_eq!(hub.head_seq(), 6);
        assert_eq!(hub.floor_seq(), 2);
        assert_eq!(hub.delta_log_len(), 4);

        assert_eq!(
            hub.catch_up(1),
            Err(CatchUpError::ResyncRequired {
                requested_seq: 1,
                floor_seq: 2,
                head_seq: 6,
            })
        );
        assert_eq!(
            hub.catch_up(99),
            Err(CatchUpError::AheadOfHead {
                requested_seq: 99,
                head_seq: 6,
            })
        );
        let batch = hub.catch_up(2).expect("catch up from floor");
        let seqs: Vec<u64> = batch.records.iter().map(|r| r.seq).collect();
        assert_eq!(seqs, vec![3, 4, 5, 6]);

        assert_eq!(
            hub.catch_up_cursor(FleetCursor { epoch: 1, seq: 6 }),
            Err(CatchUpError::EpochMismatch {
                requested_epoch: 1,
                current_epoch: 7,
            })
        );

        let hb = hub.heartbeat("n03", 500, false).expect("heartbeat");
        assert!(matches!(
            hb.delta,
            FleetDelta::Heartbeat {
                version: 1,
                observed_at_ms: 500,
                reachable: false,
                ..
            }
        ));
        let rm = hub.remove("n00").expect("remove");
        assert!(matches!(rm.delta, FleetDelta::Remove { version: 1, .. }));
        assert_eq!(hub.len(), 5);

        let mut collected = Vec::new();
        let mut cursor = None;
        loop {
            let page = hub.snapshot_page(cursor.as_deref(), 2);
            assert_eq!(page.total_nodes, 5);
            assert_eq!(page.epoch, 7);
            collected.extend(page.items.into_iter().map(|n| n.node_id));
            cursor = page.next_after;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(collected, vec!["n01", "n02", "n03", "n04", "n05"]);
    }

    #[test]
    fn crdt_equal_version_tie_break_stale_heartbeat_and_tombstone_convergence() {
        // 1. Equal-version Upsert tie-breaking converges identically regardless of delivery order
        //    and never ping-pongs.
        let mut a = node("m1", 5, 1_000);
        a.name = "alpha".into();
        let mut b = node("m1", 5, 1_000);
        b.name = "beta".into();

        let mut replica1 = FleetDeltaHub::new();
        let mut replica2 = FleetDeltaHub::new();
        assert!(
            replica1
                .apply_delta(FleetDelta::Upsert(a.clone()))
                .unwrap()
                .is_some()
        );
        assert!(
            replica1
                .apply_delta(FleetDelta::Upsert(b.clone()))
                .unwrap()
                .is_some()
        );
        // Re-applying `a` after `b` won must be a no-op (no ping-pong).
        assert!(
            replica1
                .apply_delta(FleetDelta::Upsert(a.clone()))
                .unwrap()
                .is_none()
        );

        assert!(
            replica2
                .apply_delta(FleetDelta::Upsert(b.clone()))
                .unwrap()
                .is_some()
        );
        assert!(
            replica2
                .apply_delta(FleetDelta::Upsert(a.clone()))
                .unwrap()
                .is_none()
        );
        assert_eq!(replica1.get("m1"), replica2.get("m1"));
        assert_eq!(replica1.get("m1").unwrap().name, "beta");

        // 2. Stale heartbeats (older version OR same version with observed_at_ms <= current) are rejected.
        assert!(
            replica1
                .apply_delta(FleetDelta::Heartbeat {
                    node_id: "m1".into(),
                    version: 4,
                    observed_at_ms: 9_999,
                    reachable: false,
                })
                .unwrap()
                .is_none()
        );
        assert!(
            replica1
                .apply_delta(FleetDelta::Heartbeat {
                    node_id: "m1".into(),
                    version: 5,
                    observed_at_ms: 1_000,
                    reachable: false,
                })
                .unwrap()
                .is_none()
        );
        assert!(replica1.get("m1").unwrap().reachable);

        // Fresh heartbeat at version 5 with strictly newer timestamp applies.
        assert!(
            replica1
                .apply_delta(FleetDelta::Heartbeat {
                    node_id: "m1".into(),
                    version: 5,
                    observed_at_ms: 1_500,
                    reachable: false,
                })
                .unwrap()
                .is_some()
        );
        assert!(!replica1.get("m1").unwrap().reachable);
        assert_eq!(replica1.get("m1").unwrap().last_seen_ms, 1_500);

        // 3. Remove records tombstone; late Upsert with version <= tombstone cannot resurrect.
        assert!(
            replica1
                .apply_delta(FleetDelta::Remove {
                    node_id: "m1".into(),
                    version: 5,
                })
                .unwrap()
                .is_some()
        );
        assert!(replica1.get("m1").is_none());
        assert!(
            replica1
                .apply_delta(FleetDelta::Upsert(node("m1", 5, 9_999)))
                .unwrap()
                .is_none(),
            "late upsert at version <= tombstone must not resurrect"
        );
        assert!(replica1.get("m1").is_none());

        // Re-join at strictly newer version (6 > 5) succeeds, and a late Remove at version 5
        // cannot delete the newly re-joined node!
        assert!(
            replica1
                .apply_delta(FleetDelta::Upsert(node("m1", 6, 2_000)))
                .unwrap()
                .is_some()
        );
        assert_eq!(replica1.get("m1").unwrap().version, 6);
        assert!(
            replica1
                .apply_delta(FleetDelta::Remove {
                    node_id: "m1".into(),
                    version: 5,
                })
                .unwrap()
                .is_none(),
            "stale remove at version < current must not delete re-joined node"
        );
        assert_eq!(replica1.get("m1").unwrap().version, 6);

        // 4. Tombstones stay bounded at max_tombstones via FIFO eviction.
        let mut bounded = FleetDeltaHub::with_tombstone_limit(1, 100, 100, 3);
        for i in 0..5u64 {
            let id = format!("t{i}");
            bounded.upsert(node(&id, 1, 10)).unwrap();
            bounded.remove(&id).unwrap();
        }
        assert_eq!(bounded.tombstone_len(), 3);
    }

    #[test]
    fn enforces_max_nodes_and_handles_1000_node_incremental_updates_fast() {
        let mut hub = FleetDeltaHub::new();
        for i in 0..1_000u64 {
            hub.upsert(node(&format!("m{i:04}"), 1, 1_000 + i))
                .expect("upsert 1000");
        }
        assert_eq!(hub.len(), 1_000);
        for i in 1_000..MAX_FLEET_MACHINES as u64 {
            hub.upsert(node(&format!("m{i:04}"), 1, 1_000 + i))
                .expect("upsert to cap");
        }
        assert_eq!(
            hub.upsert(node("overflow", 1, 9_999)),
            Err(FleetError::Full {
                max_nodes: MAX_FLEET_MACHINES
            })
        );

        let before = hub.head_seq();
        for i in 0..500u64 {
            hub.heartbeat(&format!("m{i:04}"), 5_000 + i, true)
                .expect("hb");
        }
        let batch = hub.catch_up(before).expect("catch up 500");
        assert_eq!(batch.records.len(), 500);
    }

    #[test]
    fn bounded_gossip_fanout_converges_across_1000_nodes_in_log_rounds() {
        let n = 1_000usize;
        let peers: Vec<String> = (0..n).map(|i| format!("node-{i:04}")).collect();
        let policy = GossipFanout::default();
        let fanout = policy.for_cluster_size(n);
        assert_eq!(
            fanout, 10,
            "ceil(log2(1000)) == 10 <= DEFAULT_GOSSIP_FANOUT"
        );
        assert_eq!(policy.for_cluster_size(1), 0);
        assert_eq!(policy.for_cluster_size(2), 1);
        assert_eq!(policy.for_cluster_size(100), 7);
        assert_eq!(policy.for_cluster_size(1_000_000), DEFAULT_GOSSIP_FANOUT);

        let mut infected = vec![false; n];
        infected[0] = true;
        let mut total_infected = 1usize;
        let mut total_messages = 0usize;
        let mut rounds = 0u64;

        while total_infected < n && rounds < 12 {
            let mut newly_infected = Vec::new();
            for (idx, id) in peers.iter().enumerate() {
                if !infected[idx] {
                    continue;
                }
                let targets = policy.select(id, &peers, rounds);
                assert_eq!(targets.len(), fanout);
                assert!(!targets.contains(&id.as_str()));
                total_messages += targets.len();
                for target in targets {
                    let target_idx: usize = target
                        .strip_prefix("node-")
                        .expect("prefix")
                        .parse()
                        .expect("idx");
                    if !infected[target_idx] {
                        newly_infected.push(target_idx);
                    }
                }
            }
            for idx in newly_infected {
                if !infected[idx] {
                    infected[idx] = true;
                    total_infected += 1;
                }
            }
            rounds += 1;
        }

        assert_eq!(
            total_infected, n,
            "all 1,000 nodes must receive delta via bounded fan-out gossip"
        );
        assert!(
            rounds <= 8,
            "expected O(log N) convergence rounds, took {rounds}"
        );
        assert!(
            total_messages < 100_000,
            "expected O(N log N) message count, sent {total_messages}"
        );
    }
}
