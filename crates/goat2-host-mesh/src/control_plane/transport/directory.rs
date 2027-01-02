//! Thread-safe peer directory mapping Raft node ids, machine ids, Pen node ids, and live Pen
//! snapshot membership.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Arc, RwLock};

use goat2_control::NodeId;
use goat2_control::wire::LocalRefusal;
use goat2_mesh::pen::{ServiceTarget, SnapshotMember};

use crate::pen_links::Bindings;

/// Explicit addressing record associating a Raft node id, machine id, and Pen 2 node id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerEndpoint {
    pub node_id: NodeId,
    pub machine_id: String,
    pub pen_node_id: String,
    pub noise_pub: Option<String>,
}

/// What a new Pen snapshot changed.
#[derive(Debug, PartialEq, Eq)]
pub struct SnapshotChange {
    /// Members or their keys: routes made from the last snapshot no longer hold.
    pub routes: bool,
    /// Pen node ids that were offline or unknown. Their open lines, if any, stay good.
    pub came_online: Vec<String>,
}

/// Minimum interval between outbound Pen probes for a peer marked `online == false` in the live
/// Pen snapshot. As long as `LEARNER_WAIT` / `VOTER_WAIT` (15 s) so offline peers are not hammered
/// while cold starts, direct-only LANs, `add_learner`, and unannounced returning learners still
/// recover within the control-plane budget.
///
/// A dial refused inside the interval is a [`LocalRefusal`] and starts no wait in the gate. Were it
/// counted as a failed dial, the gate would wait up to 15 s again, and the next probe could come
/// almost two waits after the last one. A probe that does reach Pen and fails still starts that wait.
pub(crate) const OFFLINE_PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);

/// Result of resolving a Raft dial target against [`PeerDirectory`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialTarget {
    /// No active route exists (unmapped, departed from live Pen snapshot, or unauthorized).
    NoRoute,
    /// The live Pen snapshot marks the peer `online == false` and a bounded recovery probe was
    /// already attempted within [`OFFLINE_PROBE_INTERVAL`]; fast-fail without touching Pen.
    OfflineFastFail { pen_node_id: String },
    /// Route is ready to dial over Pen.
    Ready(ServiceTarget),
}

impl DialTarget {
    /// The service to dial, or why this machine does not dial now. Neither reason says anything
    /// about the peer, so neither makes the gate wait longer (see [`OFFLINE_PROBE_INTERVAL`]).
    pub(in crate::control_plane) fn ready(
        self,
        target: NodeId,
        addr: &str,
    ) -> io::Result<ServiceTarget> {
        let why = match self {
            Self::Ready(service_target) => return Ok(service_target),
            Self::NoRoute => format!("no active Pen peer route for raft node {target} ({addr})"),
            Self::OfflineFastFail { pen_node_id } => format!(
                "Pen snapshot marks peer {pen_node_id} offline for raft node {target} ({addr})"
            ),
        };
        Err(LocalRefusal::error(io::ErrorKind::NotConnected, why))
    }
}

#[derive(Debug)]
struct SnapshotPeer {
    noise_pub: Arc<str>,
    online: bool,
}

#[derive(Debug, Default)]
struct PeerDirectoryInner {
    by_node_id: HashMap<NodeId, PeerEndpoint>,
    by_pen_node_id: HashMap<String, NodeId>,
    by_machine_id: HashMap<String, NodeId>,
    snapshot_members: HashMap<String, SnapshotPeer>,
    offline_probed_at: HashMap<String, tokio::time::Instant>,
    snapshot_attached: bool,
    automatic: bool,
}

impl PeerDirectoryInner {
    fn remove_node_id(&mut self, node_id: NodeId) {
        if let Some(old) = self.by_node_id.remove(&node_id) {
            if self.by_pen_node_id.get(&old.pen_node_id) == Some(&node_id) {
                self.by_pen_node_id.remove(&old.pen_node_id);
            }
            if self.by_machine_id.get(&old.machine_id) == Some(&node_id) {
                self.by_machine_id.remove(&old.machine_id);
            }
        }
    }
}

enum ResolvedMember<'a> {
    Ready {
        pen_node_id: Cow<'a, str>,
        noise_pub: &'a str,
    },
    Offline {
        pen_node_id: Cow<'a, str>,
        noise_pub: &'a str,
    },
}

/// Thread-safe directory mapping Raft node ids, machine ids, Pen node ids, and live Pen
/// snapshot membership.
#[derive(Debug, Default)]
pub struct PeerDirectory {
    inner: RwLock<PeerDirectoryInner>,
}

impl PeerDirectory {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Inserts or replaces an explicit peer endpoint, removing any stale secondary index
    /// mappings for its `node_id`, `pen_node_id`, or `machine_id`.
    pub fn upsert_peer(&self, endpoint: PeerEndpoint) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.remove_node_id(endpoint.node_id);
        if let Some(prev) = inner.by_pen_node_id.get(&endpoint.pen_node_id).copied() {
            inner.remove_node_id(prev);
        }
        if let Some(prev) = inner.by_machine_id.get(&endpoint.machine_id).copied() {
            inner.remove_node_id(prev);
        }
        if !endpoint.pen_node_id.is_empty() {
            inner
                .by_pen_node_id
                .insert(endpoint.pen_node_id.clone(), endpoint.node_id);
        }
        if !endpoint.machine_id.is_empty() {
            inner
                .by_machine_id
                .insert(endpoint.machine_id.clone(), endpoint.node_id);
        }
        inner.by_node_id.insert(endpoint.node_id, endpoint);
    }

    pub(in crate::control_plane) fn enable_auto(&self) {
        self.inner
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .automatic = true;
    }

    pub(in crate::control_plane) fn live_member(&self, pen_id: &str) -> bool {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner.snapshot_attached
            && inner
                .snapshot_members
                .get(pen_id)
                .is_some_and(|m| !m.noise_pub.is_empty())
    }

    /// Marks an attached snapshot member online when an inbound verified Raft stream proves it is
    /// reachable ahead of the async Pen snapshot update, and clears any offline probe gate so even
    /// an out-of-order stale snapshot cannot stall the next dial.
    pub(in crate::control_plane) fn mark_member_online(&self, pen_id: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.offline_probed_at.remove(pen_id);
        if let Some(member) = inner.snapshot_members.get_mut(pen_id) {
            member.online = true;
        }
    }

    /// Forget the retired record's static routes while retaining the live Pen snapshot.
    pub(in crate::control_plane) fn clear_endpoints(&self) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.by_node_id.clear();
        inner.by_machine_id.clear();
        inner.by_pen_node_id.clear();
    }

    /// Removes any explicit peer endpoint indexed by `pen_node_id`.
    pub fn remove_pen_node(&self, pen_node_id: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.offline_probed_at.remove(pen_node_id);
        if let Some(node_id) = inner.by_pen_node_id.get(pen_node_id).copied() {
            inner.remove_node_id(node_id);
        }
    }

    /// Replaces the live Pen snapshot member set so target resolution always uses fresh Noise
    /// keys and fails closed for departed members.
    pub fn sync_snapshot_members(
        &self,
        members: &[SnapshotMember],
        bindings: &Bindings,
    ) -> SnapshotChange {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let came_online = members
            .iter()
            .filter(|m| {
                m.online
                    && !inner
                        .snapshot_members
                        .get(&m.node_id)
                        .is_some_and(|old| old.online)
            })
            .map(|m| m.node_id.clone())
            .collect();
        let seen_ids: HashSet<&str> = members.iter().map(|m| m.node_id.as_str()).collect();
        let routes = !inner.snapshot_attached
            || inner.snapshot_members.len() != seen_ids.len()
            || members.iter().any(|m| {
                inner
                    .snapshot_members
                    .get(&m.node_id)
                    .is_none_or(|old| old.noise_pub.as_ref() != m.noise_pub.as_str())
            });

        // Update snapshot_members in place: zero allocations for unchanged members.
        inner
            .snapshot_members
            .retain(|id, _| seen_ids.contains(id.as_str()));
        for member in members {
            if member.online {
                inner.offline_probed_at.remove(&member.node_id);
            }
            if let Some(existing) = inner.snapshot_members.get_mut(&member.node_id) {
                if existing.noise_pub.as_ref() != member.noise_pub.as_str() {
                    existing.noise_pub = Arc::from(member.noise_pub.as_str());
                }
                existing.online = member.online;
            } else {
                inner.snapshot_members.insert(
                    member.node_id.clone(),
                    SnapshotPeer {
                        noise_pub: Arc::from(member.noise_pub.as_str()),
                        online: member.online,
                    },
                );
            }
        }
        let PeerDirectoryInner {
            by_node_id,
            by_pen_node_id,
            snapshot_members,
            offline_probed_at,
            snapshot_attached,
            ..
        } = &mut *inner;
        offline_probed_at.retain(|id, _| snapshot_members.contains_key(id));
        *snapshot_attached = true;

        // Refresh cached Noise keys on matching explicit endpoints in place without intermediate Vecs.
        for (&node_id, endpoint) in by_node_id.iter_mut() {
            if !endpoint.pen_node_id.is_empty() {
                if let Some(member) = snapshot_members.get(&endpoint.pen_node_id)
                    && endpoint.noise_pub.as_deref() != Some(member.noise_pub.as_ref())
                {
                    endpoint.noise_pub = Some(member.noise_pub.to_string());
                }
            } else if let Some(pen_id) = bindings.node_of(&endpoint.machine_id)
                && let Some(member) = snapshot_members.get(&pen_id)
            {
                by_pen_node_id.insert(pen_id.clone(), node_id);
                endpoint.pen_node_id = pen_id;
                endpoint.noise_pub = Some(member.noise_pub.to_string());
            }
        }
        SnapshotChange {
            routes,
            came_online,
        }
    }

    /// Clears the live Pen snapshot member set and detaches snapshot enforcement.
    pub fn clear_snapshot_members(&self) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.snapshot_members.clear();
        inner.offline_probed_at.clear();
        inner.snapshot_attached = false;
    }

    fn resolve_member_locked<'a>(
        inner: &'a PeerDirectoryInner,
        target: NodeId,
        addr: &str,
        bindings: Option<&Bindings>,
    ) -> Option<ResolvedMember<'a>> {
        let endpoint = inner
            .by_node_id
            .get(&target)
            .or_else(|| {
                inner
                    .by_machine_id
                    .get(addr)
                    .and_then(|id| inner.by_node_id.get(id))
            })
            .or_else(|| {
                inner
                    .by_pen_node_id
                    .get(addr)
                    .and_then(|id| inner.by_node_id.get(id))
            });

        let pen_node_id: Cow<'a, str> = match endpoint
            .map(|e| e.pen_node_id.as_str())
            .filter(|s| !s.is_empty())
        {
            Some(id) => Cow::Borrowed(id),
            None => Cow::Owned(bindings.and_then(|b| b.node_of(addr))?),
        };

        if inner.automatic
            && (!inner.snapshot_attached
                || endpoint.is_some_and(|e| e.node_id != target || e.machine_id != addr)
                || !bindings.is_some_and(|b| {
                    b.node_of(addr).as_deref() == Some(pen_node_id.as_ref())
                        && b.device_of(pen_node_id.as_ref()).as_deref() == Some(addr)
                }))
        {
            return None;
        }
        if inner.snapshot_attached {
            let member = inner.snapshot_members.get(pen_node_id.as_ref())?;
            let noise_pub = member.noise_pub.as_ref();
            if member.online {
                Some(ResolvedMember::Ready {
                    pen_node_id,
                    noise_pub,
                })
            } else {
                Some(ResolvedMember::Offline {
                    pen_node_id,
                    noise_pub,
                })
            }
        } else {
            let noise_pub = endpoint.and_then(|e| e.noise_pub.as_deref())?;
            Some(ResolvedMember::Ready {
                pen_node_id,
                noise_pub,
            })
        }
    }

    /// Resolves a Raft target `(target, addr)` into a dialable Pen 2 [`ServiceTarget`].
    ///
    /// When a live Pen snapshot is attached, the resolved Pen node MUST be present in the active
    /// snapshot (fail closed if departed) and its current `noise_pub` from the snapshot is used.
    /// When no snapshot is attached, falls back to `PeerEndpoint.noise_pub`.
    pub fn resolve_target(
        &self,
        target: NodeId,
        addr: &str,
        bindings: Option<&Bindings>,
    ) -> Option<ServiceTarget> {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        let (pen_node_id, noise_pub) =
            match Self::resolve_member_locked(&inner, target, addr, bindings)? {
                ResolvedMember::Ready {
                    pen_node_id,
                    noise_pub,
                }
                | ResolvedMember::Offline {
                    pen_node_id,
                    noise_pub,
                } => (pen_node_id, noise_pub),
            };
        Some(ServiceTarget {
            node_id: pen_node_id.into_owned(),
            noise_pub: noise_pub.to_owned(),
        })
    }

    /// Resolves a Raft dial target while applying the bounded offline-probe gate when the live
    /// Pen snapshot currently marks the peer `online == false`.
    ///
    /// The first dial while offline (e.g. cold start, `add_learner`, direct-only LAN, or missed
    /// `onUplink` push) and one bounded probe per [`OFFLINE_PROBE_INTERVAL`] are allowed through
    /// so peers can recover without announcing; intermediate dials fast-fail without touching Pen.
    pub fn resolve_dial_target(
        &self,
        target: NodeId,
        addr: &str,
        bindings: Option<&Bindings>,
    ) -> DialTarget {
        {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            match Self::resolve_member_locked(&inner, target, addr, bindings) {
                None => return DialTarget::NoRoute,
                Some(ResolvedMember::Ready {
                    pen_node_id,
                    noise_pub,
                }) => {
                    return DialTarget::Ready(ServiceTarget {
                        node_id: pen_node_id.into_owned(),
                        noise_pub: noise_pub.to_owned(),
                    });
                }
                Some(ResolvedMember::Offline { .. }) => {}
            }
        }
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let (pen_node_id, noise_pub) =
            match Self::resolve_member_locked(&inner, target, addr, bindings) {
                None => return DialTarget::NoRoute,
                Some(ResolvedMember::Ready {
                    pen_node_id,
                    noise_pub,
                }) => {
                    return DialTarget::Ready(ServiceTarget {
                        node_id: pen_node_id.into_owned(),
                        noise_pub: noise_pub.to_owned(),
                    });
                }
                Some(ResolvedMember::Offline {
                    pen_node_id,
                    noise_pub,
                }) => (pen_node_id.into_owned(), noise_pub.to_owned()),
            };
        let now = tokio::time::Instant::now();
        if let Some(last) = inner.offline_probed_at.get_mut(&pen_node_id) {
            if now.saturating_duration_since(*last) < OFFLINE_PROBE_INTERVAL {
                return DialTarget::OfflineFastFail { pen_node_id };
            }
            *last = now;
        } else {
            inner.offline_probed_at.insert(pen_node_id.clone(), now);
        }
        DialTarget::Ready(ServiceTarget {
            node_id: pen_node_id,
            noise_pub,
        })
    }

    /// Look up the Pen 2 node id associated with a Raft [`NodeId`], if known.
    pub fn pen_node_id_for(&self, node_id: NodeId) -> Option<String> {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner
            .by_node_id
            .get(&node_id)
            .filter(|e| !e.pen_node_id.is_empty())
            .map(|e| e.pen_node_id.clone())
    }

    /// Look up the machine id associated with a Raft [`NodeId`], if known.
    pub fn machine_id_for(&self, node_id: NodeId) -> Option<String> {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner
            .by_node_id
            .get(&node_id)
            .filter(|e| !e.machine_id.is_empty())
            .map(|e| e.machine_id.clone())
    }

    /// Resolves a verified incoming Pen node id to its Raft [`NodeId`], failing closed (`None`)
    /// when no authoritative mapping exists.
    pub fn resolve_sender_node_id<F>(
        &self,
        pen_node_id: &str,
        bindings: Option<&Bindings>,
        membership_lookup: F,
    ) -> Option<NodeId>
    where
        F: FnOnce(&str) -> Option<NodeId>,
    {
        {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            if let Some(&node_id) = inner.by_pen_node_id.get(pen_node_id) {
                return Some(node_id);
            }
        }
        let device_id = bindings.and_then(|b| b.device_of(pen_node_id))?;
        membership_lookup(&device_id)
    }
}
