//! Plane ① on the hub (FLEET-WIRE-2): every bound machine's live heads, held without a card link.
//!
//! A machine announces its heads as `liveHeads` (a [LiveHeadPoke]) on the `/mesh/host_status` this hub already fetches
//! every 15 s from linked machines (status monitor) and unlinked ones (reachability probe). When the announced
//! `contentHash` is not the one held ([LiveHeadDirectory::observe_poke]), the hub pulls the machine's whole
//! [LiveHeadDigest] once: over its pooled `/mesh/mux` stream when one is open (the `live_heads` op), else one
//! `/mesh/live_heads` stream through the dial gate, which takes no link slot. So 60-100 busy machines stay visible
//! with only a few card links open, and token streaming pulls nothing.
//!
//! Over the mux stream the hub names the version it holds (`liveHeadsSince`): a machine that still keeps every
//! delta since then answers with them, so a 30 s activity bucket tick moves one head instead of resending all of
//! them. A delta that does not apply (a gap, a hash mismatch) makes the hub pull the whole digest at once.

use std::collections::BTreeSet;

use goat2_mesh::live_heads::{
    LiveHeadDelta, LiveHeadDigest, LiveHeadDirectory, LiveHeadError, LiveHeadPoke,
};

use super::*;
use crate::ws::peer::{MESH_CAP_LIVE_HEADS, PEER_LIVE_HEADS_PATH};

/// Machines whose heads one hub holds (the fleet scale cap).
pub(super) const MAX_LIVE_HEAD_MACHINES: usize = goat2_mesh::remote::MAX_FLEET_MACHINES;

/// The hub's live heads state.
pub(super) struct LiveHeadsHub {
    directory: Mutex<LiveHeadDirectory>,
    /// Device ids with a pull in flight (at most one per machine).
    pulling: Mutex<HashSet<String>>,
    pulls: AtomicU64,
    /// Pulls answered with deltas and applied (tests and `/debug/mesh`).
    delta_pulls: AtomicU64,
}

impl Default for LiveHeadsHub {
    fn default() -> Self {
        Self {
            directory: Mutex::new(LiveHeadDirectory::new(MAX_LIVE_HEAD_MACHINES)),
            pulling: Mutex::new(HashSet::new()),
            pulls: AtomicU64::new(0),
            delta_pulls: AtomicU64::new(0),
        }
    }
}

/// What a live heads pull brought back.
enum Pulled {
    Digest(LiveHeadDigest),
    /// Every delta after the version the hub named, oldest first.
    Deltas(Vec<LiveHeadDelta>),
}

impl LiveHeadsHub {
    fn directory(&self) -> std::sync::MutexGuard<'_, LiveHeadDirectory> {
        self.directory.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl PenLinks {
    /// The machine's live heads as this hub verified them, for its fleet row.
    pub(super) fn live_heads_of(&self, device_id: &str) -> Option<goat2_contracts::FleetLiveHeads> {
        self.live_heads
            .directory()
            .machine(device_id)
            .map(|m| m.to_fleet())
    }

    /// Pulls applied so far, whole digests and deltas alike (tests and `/debug/mesh`).
    pub fn live_heads_pulls(&self) -> u64 {
        self.live_heads.pulls.load(Ordering::Relaxed)
    }

    /// Pulls answered with deltas and applied so far (tests and `/debug/mesh`).
    pub fn live_heads_delta_pulls(&self) -> u64 {
        self.live_heads.delta_pulls.load(Ordering::Relaxed)
    }

    /// Drops a machine's heads (forget).
    pub(super) fn forget_live_heads(&self, device_id: &str) {
        self.live_heads.directory().remove_machine(device_id);
    }

    /// A status was recorded for `device_id`: take its live heads announcement and pull its digest when the hub does
    /// not hold the announced hash. An announcement naming another machine is ignored.
    pub(super) fn observe_live_heads(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        status: &PeerHostStatus,
    ) {
        let Some(poke) = status.live_heads.as_ref() else {
            return;
        };
        if poke.node_id != device_id
            || !status.capabilities.iter().any(|c| c == MESH_CAP_LIVE_HEADS)
        {
            return;
        }
        if !self.live_heads.directory().observe_poke(poke) {
            return;
        }
        if !self
            .live_heads
            .pulling
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(device_id.to_owned())
        {
            return;
        }
        let links = self.clone();
        let (node, device, poke) = (pen_node_id.to_owned(), device_id.to_owned(), poke.clone());
        let since = self
            .live_heads
            .directory()
            .machine(device_id)
            .map(|m| LiveHeadsSince {
                store_epoch: m.store_epoch,
                digest_seq: m.digest_seq,
            });
        tokio::spawn(async move {
            let pull = async {
                match links
                    .pull_live_heads(&node, &device, member_gen, since)
                    .await?
                {
                    Pulled::Deltas(deltas)
                        if links.apply_live_head_deltas(&device, member_gen, &node, &deltas) =>
                    {
                        Ok(None)
                    }
                    // Deltas that do not apply: the whole digest instead.
                    Pulled::Deltas(_) => {
                        match links
                            .pull_live_heads(&node, &device, member_gen, None)
                            .await?
                        {
                            Pulled::Digest(digest) => Ok(Some(digest)),
                            Pulled::Deltas(_) => {
                                Err("remote host answered deltas to a full pull".into())
                            }
                        }
                    }
                    Pulled::Digest(digest) => Ok(Some(digest)),
                }
            };
            let pulled: Result<Option<LiveHeadDigest>, String> =
                tokio::time::timeout(HOST_STATUS_DIAL_TIMEOUT + HOST_STATUS_RPC_TIMEOUT, pull)
                    .await
                    .unwrap_or_else(|_| Err("live heads pull timed out".into()));
            links
                .live_heads
                .pulling
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&device);
            match pulled {
                Ok(Some(digest)) => {
                    links.apply_live_heads(&device, member_gen, &node, digest, &poke)
                }
                Ok(None) => {}
                Err(reason) => {
                    tracing::debug!(device = %device, %reason, "live heads pull failed: the next status retries");
                }
            }
        });
    }

    /// Applies deltas that follow what the hub holds for `device_id`, oldest first; false when one names another
    /// machine or does not apply (the hub then pulls the whole digest). Deltas the hub already has are skipped.
    fn apply_live_head_deltas(
        &self,
        device_id: &str,
        member_gen: u64,
        pen_node_id: &str,
        deltas: &[LiveHeadDelta],
    ) -> bool {
        if deltas.iter().any(|d| d.node_id != device_id)
            || !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen)
        {
            return false;
        }
        let applied = {
            let mut dir = self.live_heads.directory();
            deltas
                .iter()
                .try_for_each(|delta| match dir.apply_delta(delta) {
                    Ok(()) | Err(LiveHeadError::Stale) => Ok(()),
                    Err(e) => Err(e),
                })
        };
        match applied {
            Ok(()) => {
                self.live_heads.pulls.fetch_add(1, Ordering::Relaxed);
                self.live_heads.delta_pulls.fetch_add(1, Ordering::Relaxed);
                self.notify_change();
                true
            }
            Err(e) => {
                tracing::debug!(device = %device_id, error = %e, "live heads deltas refused: pulling the digest");
                false
            }
        }
    }

    fn apply_live_heads(
        &self,
        device_id: &str,
        member_gen: u64,
        pen_node_id: &str,
        digest: LiveHeadDigest,
        poke: &LiveHeadPoke,
    ) {
        if digest.node_id != device_id
            || !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen)
        {
            return;
        }
        let mut applied = self.live_heads.directory().apply_digest(digest.clone());
        if applied == Err(LiveHeadError::Full) {
            // Machines that left keep their heads (never shown: rows come from current members) until room is
            // needed. Read the current members first (lock order: members, then the directory, as fleet rows take
            // them), then drop every held machine, heads or none, that is not one of them, and try once more.
            let current: BTreeSet<String> = {
                let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                held.keys()
                    .filter_map(|node| self.bindings.device_of(node))
                    .collect()
            };
            let mut dir = self.live_heads.directory();
            reclaim_departed(&mut dir, &current);
            applied = dir.apply_digest(digest);
        }
        match applied {
            Ok(()) => {
                self.live_heads.pulls.fetch_add(1, Ordering::Relaxed);
                self.notify_change();
            }
            // Another pull or a matching poke got there first.
            Err(LiveHeadError::Stale) => {}
            Err(e) => {
                tracing::warn!(device = %device_id, digest_seq = poke.digest_seq, error = %e, "live heads digest refused");
            }
        }
    }

    async fn pull_live_heads(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        since: Option<LiveHeadsSince>,
    ) -> Result<Pulled, String> {
        if self.stopped.load(Ordering::SeqCst)
            || !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen)
        {
            return Err("machine changed before the pull".into());
        }
        // A pooled mux stream (a linked or recently used machine) carries the pull with no new dial.
        let pooled = {
            let pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            pool.conns
                .get(pen_node_id)
                .filter(|c| !c.is_closed())
                .cloned()
        };
        if let Some(conn) = pooled {
            let reply = conn
                .request_with(
                    PeerMuxRequest {
                        live_heads_since: since,
                        ..PeerMuxRequest::new(String::new(), PeerMuxOp::LiveHeads)
                    },
                    self.next_activity_seq(),
                )
                .await
                .map_err(|e| format!("{e:?}"))?;
            self.record_relay_traffic(pen_node_id, reply.bytes_in, reply.bytes_out, None);
            return match (reply.resp.ok, reply.resp.live_heads) {
                (true, _) if !reply.resp.live_head_deltas.is_empty() => {
                    Ok(Pulled::Deltas(reply.resp.live_head_deltas))
                }
                (true, Some(digest)) => Ok(Pulled::Digest(digest)),
                _ => Err(reply
                    .resp
                    .error
                    .unwrap_or_else(|| "remote host returned no live heads".into())),
            };
        }
        let target = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let m = held.get(pen_node_id).ok_or("machine left the mesh")?;
            ServiceTarget {
                node_id: m.info.node_id.clone(),
                noise_pub: m.info.noise_pub.clone(),
            }
        };
        let _slot = self
            .links
            .gate()
            .admit(self.dial_rank_for_node(pen_node_id))
            .await;
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return Err("machine changed before the pull".into());
        }
        let mut socket = dial_path(&self.transport, &target, PEER_LIVE_HEADS_PATH)
            .await
            .map_err(|e| e.to_string())?;
        let check = HelloCheck {
            expect_device: Some(device_id.to_owned()),
        };
        read_hello(&mut socket, &check)
            .await
            .map_err(|e| e.to_string())?;
        loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => {
                    self.record_relay_traffic(pen_node_id, text.len() as u64, 0, None);
                    return serde_json::from_str(&text)
                        .map(Pulled::Digest)
                        .map_err(|_| "remote host returned unreadable live heads".to_owned());
                }
                Some(Ok(Message::Close(_))) | None => {
                    return Err("remote host closed before returning live heads".into());
                }
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(e.to_string()),
            }
        }
    }
}

/// Drops every held machine (heads or none) whose device id is not in `current`.
fn reclaim_departed(dir: &mut LiveHeadDirectory, current: &BTreeSet<String>) {
    let gone: Vec<String> = dir
        .node_ids()
        .filter(|d| !current.contains(*d))
        .map(str::to_owned)
        .collect();
    for d in gone {
        dir.remove_machine(&d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_mesh::live_heads::LiveHeadTracker;

    #[test]
    fn a_full_directory_reclaims_departed_machines_with_or_without_heads() {
        let mut dir = LiveHeadDirectory::new(2);
        // a departed machine with no live threads holds a place too
        dir.apply_digest(LiveHeadTracker::new("gone", 1, 64).digest())
            .unwrap();
        dir.apply_digest(LiveHeadTracker::new("kept", 1, 64).digest())
            .unwrap();
        let newcomer = LiveHeadTracker::new("new", 1, 64).digest();
        assert_eq!(dir.apply_digest(newcomer.clone()), Err(LiveHeadError::Full));
        let current = BTreeSet::from(["kept".to_owned(), "new".to_owned()]);
        reclaim_departed(&mut dir, &current);
        dir.apply_digest(newcomer).unwrap();
        assert_eq!(dir.node_ids().collect::<Vec<_>>(), vec!["kept", "new"]);
    }
}
