//! What the host's Pen service reads from a snapshot (moved out of goat2-host's pen_service, PART_HOT): the phone
//! invites' node info, the relays that lost their uplink, and which deliveries wait while the member list is stale.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use goat2_mesh::pen::{PenChannel, PenNode, ServiceFrom, Snapshot, SnapshotRelay};
use goat2_mesh::relay_health::{RelayCandidate, RelayRole, RelaySelector};
use goat2_pen_proto::relay_roles::RelayRoles;
use goat2_pen_proto::wire::{ChannelTag, compiled_relay_roles};

/// Latest observed snapshot relay states keyed by `(channel, self_node_id)` so `phones_relays`
/// and `PenLinks` consume live snapshot uplink health without breaking `NodeInfo` literals or
/// `goat2-host`'s existing `node_info` / `lost_relays` signatures.
const MAX_OBSERVED_NODES: usize = 32;

fn channel_key(channel: PenChannel) -> u8 {
    match channel {
        PenChannel::Release => 0,
        PenChannel::Dev => 1,
    }
}

type ObservedRelayMap = HashMap<(u8, String), Vec<SnapshotRelay>>;

fn observed_relays() -> &'static Mutex<ObservedRelayMap> {
    static CACHE: OnceLock<Mutex<ObservedRelayMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn record_snapshot_relays(channel: PenChannel, self_id: &str, relays: &[SnapshotRelay]) {
    if self_id.is_empty() {
        return;
    }
    let mut map = observed_relays().lock().unwrap_or_else(|p| p.into_inner());
    let key = (channel_key(channel), self_id.to_owned());
    if map.len() >= MAX_OBSERVED_NODES && !map.contains_key(&key) {
        map.clear();
    }
    map.insert(key, relays.to_vec());
}

pub(crate) fn snapshot_relays_for(
    channel: Option<PenChannel>,
    self_id: &str,
) -> Option<Vec<SnapshotRelay>> {
    let map = observed_relays().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(ch) = channel {
        return map.get(&(channel_key(ch), self_id.to_owned())).cloned();
    }
    map.iter()
        .find(|((_, id), _)| id == self_id)
        .map(|(_, relays)| relays.clone())
}

pub(crate) fn channel_roles(channel: PenChannel) -> RelayRoles {
    let tag = match channel {
        PenChannel::Release => ChannelTag::Release,
        PenChannel::Dev => ChannelTag::Dev,
    };
    compiled_relay_roles(tag)
}

/// Rank `relays` using [`RelaySelector`] (uplink state, EWMA latency, circuit-breaker backoff,
/// and primary/standby role awareness so healthy standbys outrank down or open-circuit primaries).
pub fn rank_snapshot_relays(
    relays: &[SnapshotRelay],
    roles: &RelayRoles,
    selector: &RelaySelector,
    now_ms: u64,
) -> Vec<String> {
    let candidates: Vec<RelayCandidate> = relays
        .iter()
        .map(|r| {
            let role = if roles.is_standby(&r.url) {
                RelayRole::Standby
            } else {
                RelayRole::Primary
            };
            RelayCandidate::from_snapshot(r, role)
        })
        .collect();
    selector
        .rank_candidates(&candidates, now_ms)
        .into_iter()
        .map(|r| r.url)
        .collect()
}

/// Health-scored variant of [`node_info`] that orders relays with [`RelaySelector`].
pub fn node_info_ranked(
    node: &PenNode,
    snapshot: &Snapshot,
    selector: &RelaySelector,
    now_ms: u64,
) -> Option<crate::phones::NodeInfo> {
    record_snapshot_relays(node.channel, &snapshot.self_id, &snapshot.relays);
    let me = snapshot
        .members
        .iter()
        .find(|m| m.node_id == snapshot.self_id)?;
    let roles = channel_roles(node.channel);
    Some(crate::phones::NodeInfo {
        channel: node.channel,
        node_id: snapshot.self_id.clone(),
        noise_pub: goat2_mesh::pen::decode_key32(&me.noise_pub)?,
        relays: rank_snapshot_relays(&snapshot.relays, &roles, selector, now_ms),
    })
}

/// What the phone invites need from a snapshot: this node's id and Noise key and its relays,
/// ranked via [`rank_snapshot_relays`] so healthy `up` primaries come first, then healthy `up`
/// standbys ahead of down primaries, so an invite always offers reachable relays.
pub fn node_info(node: &PenNode, snapshot: &Snapshot) -> Option<crate::phones::NodeInfo> {
    node_info_ranked(node, snapshot, &RelaySelector::default(), 0)
}

/// While the member list is stale (its watch is being opened again), a member's new stream is refused: a node removed
/// meanwhile opens nothing. Phones and pairings do not depend on the snapshot and stay admitted.
pub fn refused_while_stale(stale: bool, from: &ServiceFrom) -> bool {
    stale && matches!(from, ServiceFrom::Member(_))
}

/// The relays that had an uplink in before and lost it in after (connecting, replaced, or gone from the list).
pub fn lost_relays(before: &Snapshot, after: &Snapshot) -> Vec<String> {
    before
        .relays
        .iter()
        .filter(|was| was.uplink == "up")
        .filter(|was| {
            !after
                .relays
                .iter()
                .any(|now| now.url == was.url && now.uplink == "up")
        })
        .map(|was| was.url.clone())
        .collect()
}

#[cfg(test)]
#[path = "pen_snapshot_tests.rs"]
mod tests;
