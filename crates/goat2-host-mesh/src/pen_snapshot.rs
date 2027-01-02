//! What the host's Pen service reads from a snapshot (moved out of goat2-host's pen_service, PART_HOT): the phone
//! invites' node info, the relays that lost their uplink, and which deliveries wait while the member list is stale.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, Weak};
use std::time::Instant;

use goat2_mesh::pen::{PenChannel, PenNode, ServiceFrom, Snapshot, SnapshotRelay};
use goat2_mesh::relay_health::{RelayCandidate, RelayRole, RelaySelector, canonical_relay_key};
use goat2_pen_proto::relay_roles::RelayRoles;
use goat2_pen_proto::wire::{ChannelTag, compiled_relay_roles};

/// Filename Pen uses for local relay-role overrides beside `config.json` (`goat2-pen-node/src/standby.rs`).
const RELAY_ROLES_FILE: &str = "relay-roles.json";

/// Latest observed snapshot relay states, live health scores, and recovery wakeups keyed by
/// `(channel, self_node_id)` so `phones_relays` and `PenLinks` consume live snapshot uplink and
/// EWMA/circuit-breaker health without breaking `NodeInfo` literals or `goat2-host`'s signatures.
const MAX_OBSERVED_NODES: usize = 32;

fn channel_key(channel: PenChannel) -> u8 {
    match channel {
        PenChannel::Release => 0,
        PenChannel::Dev => 1,
    }
}

#[derive(Default)]
struct ObservedNodeState {
    relays: Vec<SnapshotRelay>,
    observed_standby: HashSet<String>,
    selector: Option<(RelaySelector, Instant)>,
    wake: Option<Weak<tokio::sync::Notify>>,
    pen_home: Option<PathBuf>,
}

type ObservedRelayMap = HashMap<(u8, String), ObservedNodeState>;

fn observed_relays() -> &'static Mutex<ObservedRelayMap> {
    static CACHE: OnceLock<Mutex<ObservedRelayMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn register_relay_wake(
    channel: PenChannel,
    self_id: &str,
    pen_home: Option<PathBuf>,
    wake: Weak<tokio::sync::Notify>,
) {
    if self_id.is_empty() {
        return;
    }
    let mut map = observed_relays().lock().unwrap_or_else(|p| p.into_inner());
    let key = (channel_key(channel), self_id.to_owned());
    if map.len() >= MAX_OBSERVED_NODES && !map.contains_key(&key) {
        map.clear();
    }
    let entry = map.entry(key).or_default();
    entry.wake = Some(wake);
    if pen_home.is_some() {
        entry.pen_home = pen_home;
    }
}

pub(crate) fn record_relay_health(
    channel: PenChannel,
    self_id: &str,
    selector: RelaySelector,
    epoch: Instant,
) {
    if self_id.is_empty() {
        return;
    }
    let mut map = observed_relays().lock().unwrap_or_else(|p| p.into_inner());
    let key = (channel_key(channel), self_id.to_owned());
    if map.len() >= MAX_OBSERVED_NODES && !map.contains_key(&key) {
        map.clear();
    }
    map.entry(key).or_default().selector = Some((selector, epoch));
}

pub(crate) fn observed_relay_health_for(
    channel: Option<PenChannel>,
    self_id: &str,
) -> Option<(RelaySelector, u64)> {
    let map = observed_relays().lock().unwrap_or_else(|p| p.into_inner());
    let state = if let Some(ch) = channel {
        map.get(&(channel_key(ch), self_id.to_owned()))
    } else {
        map.iter()
            .find(|((_, id), _)| id == self_id)
            .map(|(_, state)| state)
    }?;
    let (selector, epoch) = state.selector.as_ref()?;
    let now_ms = u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
    Some((selector.clone(), now_ms))
}

pub(crate) fn record_snapshot_relays(channel: PenChannel, self_id: &str, relays: &[SnapshotRelay]) {
    if self_id.is_empty() {
        return;
    }
    let wake_to_notify = {
        let mut map = observed_relays().lock().unwrap_or_else(|p| p.into_inner());
        let key = (channel_key(channel), self_id.to_owned());
        if map.len() >= MAX_OBSERVED_NODES && !map.contains_key(&key) {
            map.clear();
        }
        let entry = map.entry(key).or_default();
        let had_previous = !entry.relays.is_empty();
        let prev_up: HashSet<String> = entry
            .relays
            .iter()
            .filter(|r| r.uplink == "up")
            .map(|r| canonical_relay_key(&r.url))
            .collect();
        let recovered = had_previous
            && relays
                .iter()
                .any(|r| r.uplink == "up" && !prev_up.contains(&canonical_relay_key(&r.url)));
        let present: HashSet<String> = relays.iter().map(|r| canonical_relay_key(&r.url)).collect();
        entry.observed_standby.retain(|k| present.contains(k));
        for r in relays {
            if r.uplink.trim().eq_ignore_ascii_case("standby") {
                entry.observed_standby.insert(canonical_relay_key(&r.url));
            }
        }
        entry.relays = relays.to_vec();
        if recovered {
            entry.wake.as_ref().and_then(Weak::upgrade)
        } else {
            None
        }
    };
    if let Some(wake) = wake_to_notify {
        wake.notify_waiters();
    }
}

pub(crate) fn observed_standby_for(channel: Option<PenChannel>, self_id: &str) -> HashSet<String> {
    let map = observed_relays().lock().unwrap_or_else(|p| p.into_inner());
    let state = if let Some(ch) = channel {
        map.get(&(channel_key(ch), self_id.to_owned()))
    } else {
        map.iter()
            .find(|((_, id), _)| id == self_id)
            .map(|(_, state)| state)
    };
    state
        .map(|s| s.observed_standby.clone())
        .unwrap_or_default()
}

pub(crate) fn clear_observed_standby_for(
    channel: Option<PenChannel>,
    self_id: &str,
    keys: &[String],
) {
    if keys.is_empty() {
        return;
    }
    let mut map = observed_relays().lock().unwrap_or_else(|p| p.into_inner());
    let state = if let Some(ch) = channel {
        map.get_mut(&(channel_key(ch), self_id.to_owned()))
    } else {
        map.iter_mut()
            .find(|((_, id), _)| id == self_id)
            .map(|(_, state)| state)
    };
    if let Some(state) = state {
        for key in keys {
            state.observed_standby.remove(key);
        }
    }
}

pub(crate) fn snapshot_relays_for(
    channel: Option<PenChannel>,
    self_id: &str,
) -> Option<Vec<SnapshotRelay>> {
    let map = observed_relays().lock().unwrap_or_else(|p| p.into_inner());
    let state = if let Some(ch) = channel {
        map.get(&(channel_key(ch), self_id.to_owned()))
    } else {
        map.iter()
            .find(|((_, id), _)| id == self_id)
            .map(|(_, state)| state)
    }?;
    (!state.relays.is_empty()).then(|| state.relays.clone())
}

pub(crate) fn channel_roles(channel: PenChannel) -> RelayRoles {
    let tag = match channel {
        PenChannel::Release => ChannelTag::Release,
        PenChannel::Dev => ChannelTag::Dev,
    };
    compiled_relay_roles(tag)
}

/// Effective relay roles for `channel` overlaid with local `relay-roles.json` overrides in
/// `pen_home` (identical to `goat2_pen_node::standby::relay_roles`), independent of transient
/// relay uplink state.
pub(crate) fn effective_roles(channel: PenChannel, pen_home: Option<&Path>) -> RelayRoles {
    let base = channel_roles(channel);
    let Some(dir) = pen_home else {
        return base;
    };
    let Ok(bytes) = std::fs::read(dir.join(RELAY_ROLES_FILE)) else {
        return base;
    };
    let Ok(val) = goat2_pen_proto::strictjson::parse(&bytes) else {
        return base;
    };
    match RelayRoles::from_value(&val) {
        Ok(own) => base.overlaid(&own),
        Err(_) => base,
    }
}

pub(crate) fn effective_roles_for(
    channel: Option<PenChannel>,
    self_id: &str,
    pen_home: Option<&Path>,
) -> (RelayRoles, bool) {
    let Some(ch) = channel else {
        return (RelayRoles::new(), false);
    };
    if let Some(dir) = pen_home {
        return (effective_roles(ch, Some(dir)), true);
    }
    let cached_home = observed_relays()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&(channel_key(ch), self_id.to_owned()))
        .and_then(|s| s.pen_home.clone());
    let has_home = cached_home.is_some();
    (effective_roles(ch, cached_home.as_deref()), has_home)
}

fn record_pen_home(channel: PenChannel, self_id: &str, dir: &Path) {
    if self_id.is_empty() {
        return;
    }
    let mut map = observed_relays().lock().unwrap_or_else(|p| p.into_inner());
    let key = (channel_key(channel), self_id.to_owned());
    if map.len() >= MAX_OBSERVED_NODES && !map.contains_key(&key) {
        map.clear();
    }
    map.entry(key).or_default().pen_home = Some(dir.to_path_buf());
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
    record_pen_home(node.channel, &snapshot.self_id, &node.dir);
    record_snapshot_relays(node.channel, &snapshot.self_id, &snapshot.relays);
    let me = snapshot
        .members
        .iter()
        .find(|m| m.node_id == snapshot.self_id)?;
    let roles = effective_roles(node.channel, Some(&node.dir));
    Some(crate::phones::NodeInfo {
        channel: node.channel,
        node_id: snapshot.self_id.clone(),
        noise_pub: goat2_mesh::pen::decode_key32(&me.noise_pub)?,
        relays: rank_snapshot_relays(&snapshot.relays, &roles, selector, now_ms),
    })
}

/// What the phone invites need from a snapshot: this node's id and Noise key and its relays,
/// ranked via [`rank_snapshot_relays`] using live [`RelaySelector`] health (when available) so
/// healthy `up` primaries come first, then healthy `up` standbys ahead of down or open-circuit
/// primaries, so an invite always offers reachable relays.
pub fn node_info(node: &PenNode, snapshot: &Snapshot) -> Option<crate::phones::NodeInfo> {
    let (selector, now_ms) = observed_relay_health_for(Some(node.channel), &snapshot.self_id)
        .unwrap_or_else(|| (RelaySelector::default(), 0));
    node_info_ranked(node, snapshot, &selector, now_ms)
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
