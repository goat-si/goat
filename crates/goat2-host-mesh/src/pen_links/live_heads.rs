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
    ACTIVITY_BUCKET_SECS, LiveHead, LiveHeadDelta, LiveHeadDigest, LiveHeadDirectory,
    LiveHeadError, LiveHeadPoke, LiveHeadStatus,
};

use super::*;
use crate::ws::peer::{MESH_CAP_LIVE_HEADS, PEER_LIVE_HEADS_PATH};

/// Machines whose heads one hub holds (the fleet scale cap).
pub(super) const MAX_LIVE_HEAD_MACHINES: usize = goat2_mesh::remote::MAX_FLEET_MACHINES;

/// Max chained follow-up pulls per spawned pull task when pokes keep arriving back-to-back.
const MAX_CHAINED_PULLS: usize = 8;

#[derive(Clone)]
struct PendingPoke {
    pen_node_id: String,
    member_gen: u64,
    poke: LiveHeadPoke,
}

impl PendingPoke {
    fn is_newer_than(&self, other: &Self) -> bool {
        (self.member_gen, self.poke.store_epoch, self.poke.digest_seq)
            > (
                other.member_gen,
                other.poke.store_epoch,
                other.poke.digest_seq,
            )
    }
}

struct InFlightGuard {
    links: Arc<PenLinks>,
    device: String,
    armed: bool,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.armed {
            self.links
                .live_heads
                .in_flight
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&self.device);
        }
    }
}

/// The hub's live heads state.
pub(super) struct LiveHeadsHub {
    directory: Mutex<LiveHeadDirectory>,
    /// Device ids with a pull in flight, storing the newest queued poke that arrived mid-pull.
    in_flight: Mutex<HashMap<String, Option<PendingPoke>>>,
    pulls: AtomicU64,
    /// Pulls answered with deltas and applied (tests and `/debug/mesh`).
    delta_pulls: AtomicU64,
}

impl Default for LiveHeadsHub {
    fn default() -> Self {
        Self {
            directory: Mutex::new(LiveHeadDirectory::new(MAX_LIVE_HEAD_MACHINES)),
            in_flight: Mutex::new(HashMap::new()),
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
        self.links.hub().clear_unlinked_inbox(device_id);
    }

    fn sync_live_heads_inbox(&self, pen_node_id: &str, device_id: &str) {
        let online_name = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            held.get(pen_node_id)
                .filter(|m| m.info.online && !m.host_unreachable)
                .map(|m| {
                    if !m.info.name.trim().is_empty() {
                        m.info.name.clone()
                    } else if let Some(h) = m.last_hello.as_ref() {
                        h.machine.name.clone()
                    } else {
                        device_id.to_owned()
                    }
                })
        };
        let Some(name) = online_name else {
            self.links.hub().clear_unlinked_inbox(device_id);
            return;
        };
        let Some(machine) = goat2_fleet::machine_ref(device_id, &name) else {
            return;
        };
        let snapshot = self.live_heads.directory().machine(device_id).map(|m| {
            let cards: Vec<Arc<goat2_contracts::ThreadCard>> = m
                .heads
                .values()
                .filter(|h| h.status == LiveHeadStatus::NeedsYou)
                .filter_map(live_head_to_card)
                .map(Arc::new)
                .collect();
            (cards, m.overflow)
        });
        match snapshot {
            Some((cards, overflow)) => {
                self.links
                    .hub()
                    .set_unlinked_inbox(machine, cards, overflow);
            }
            None => self.links.hub().clear_unlinked_inbox(device_id),
        }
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
        {
            let mut in_flight = self
                .live_heads
                .in_flight
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(pending) = in_flight.get_mut(device_id) {
                let candidate = PendingPoke {
                    pen_node_id: pen_node_id.to_owned(),
                    member_gen,
                    poke: poke.clone(),
                };
                if pending
                    .as_ref()
                    .is_none_or(|cur| candidate.is_newer_than(cur))
                {
                    *pending = Some(candidate);
                }
                return;
            }
            in_flight.insert(device_id.to_owned(), None);
        }
        let links = self.clone();
        let (mut node, device, mut current_gen, mut current_poke) = (
            pen_node_id.to_owned(),
            device_id.to_owned(),
            member_gen,
            poke.clone(),
        );
        tokio::spawn(async move {
            let mut guard = InFlightGuard {
                links: links.clone(),
                device: device.clone(),
                armed: true,
            };
            for _ in 0..MAX_CHAINED_PULLS {
                let since = links
                    .live_heads
                    .directory()
                    .machine(&device)
                    .map(|m| LiveHeadsSince {
                        store_epoch: m.store_epoch,
                        digest_seq: m.digest_seq,
                    });
                let pull = async {
                    match links
                        .pull_live_heads(&node, &device, current_gen, since)
                        .await?
                    {
                        Pulled::Deltas(deltas)
                            if links.apply_live_head_deltas(
                                &device,
                                current_gen,
                                &node,
                                &deltas,
                            ) =>
                        {
                            Ok(None)
                        }
                        // Deltas that do not apply: the whole digest instead.
                        Pulled::Deltas(_) => {
                            match links
                                .pull_live_heads(&node, &device, current_gen, None)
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
                match pulled {
                    Ok(Some(digest)) => {
                        links.apply_live_heads(&device, current_gen, &node, digest, &current_poke)
                    }
                    Ok(None) => {}
                    Err(reason) => {
                        tracing::debug!(device = %device, %reason, "live heads pull failed: the next status retries");
                    }
                }
                let next = {
                    let mut in_flight = links
                        .live_heads
                        .in_flight
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    let pending = in_flight.get_mut(&device).and_then(Option::take);
                    match pending {
                        Some(next)
                            if !links.stopped.load(Ordering::SeqCst)
                                && links.live_heads.directory().observe_poke(&next.poke) =>
                        {
                            Some(next)
                        }
                        _ => {
                            in_flight.remove(&device);
                            guard.armed = false;
                            None
                        }
                    }
                };
                let Some(next) = next else {
                    break;
                };
                node = next.pen_node_id;
                current_gen = next.member_gen;
                current_poke = next.poke;
            }
        });
    }

    /// Applies deltas that follow what the hub holds for `device_id`, oldest first, as one change; false when one
    /// names another machine or does not apply (nothing changes and the hub pulls the whole digest). Deltas the hub
    /// already has are skipped; a batch it already held entirely counts as no pull.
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
        let applied = self.live_heads.directory().apply_deltas(deltas);
        match applied {
            Ok(false) => true,
            Ok(true) => {
                self.live_heads.pulls.fetch_add(1, Ordering::Relaxed);
                self.live_heads.delta_pulls.fetch_add(1, Ordering::Relaxed);
                self.sync_live_heads_inbox(pen_node_id, device_id);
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
                self.sync_live_heads_inbox(pen_node_id, device_id);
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
        // If it times out or fails with Unreachable, evict the dead stream and fall back to one-shot.
        let pooled = {
            let pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            pool.conns
                .get(pen_node_id)
                .filter(|c| !c.is_closed())
                .cloned()
        };
        if let Some(conn) = pooled {
            let mux_reply = tokio::time::timeout(
                HOST_STATUS_RPC_TIMEOUT,
                conn.request_with(
                    PeerMuxRequest {
                        live_heads_since: since,
                        ..PeerMuxRequest::new(String::new(), PeerMuxOp::LiveHeads)
                    },
                    self.next_activity_seq(),
                ),
            )
            .await
            .unwrap_or_else(|_| {
                Err(PeerStatusError::Unreachable(
                    "live heads mux request timed out".into(),
                ))
            });
            match mux_reply {
                Ok(reply) => {
                    self.record_relay_traffic(pen_node_id, reply.bytes_in, reply.bytes_out, None);
                    if reply.resp.ok {
                        if !reply.resp.live_head_deltas.is_empty() {
                            return Ok(Pulled::Deltas(reply.resp.live_head_deltas));
                        }
                        if let Some(digest) = reply.resp.live_heads {
                            return Ok(Pulled::Digest(digest));
                        }
                    }
                    return Err(reply
                        .resp
                        .error
                        .unwrap_or_else(|| "remote host returned no live heads".into()));
                }
                Err(PeerStatusError::Unreachable(_)) => {
                    let removed = {
                        let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                        if pool
                            .conns
                            .get(pen_node_id)
                            .is_some_and(|cur| Arc::ptr_eq(cur, &conn))
                        {
                            pool.conns.remove(pen_node_id)
                        } else {
                            None
                        }
                    };
                    drop(removed);
                }
                Err(other) => return Err(format!("{other:?}")),
            }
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

/// Projects a Plane-1 `NeedsYou` [LiveHead] into a minimal placeholder [ThreadCard] for Remote Inbox.
fn live_head_to_card(head: &LiveHead) -> Option<goat2_contracts::ThreadCard> {
    let secs = i64::try_from(
        head.activity_bucket_30s
            .saturating_mul(ACTIVITY_BUCKET_SECS),
    )
    .unwrap_or(0);
    let at = chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_owned());
    let kind = head.needs_you_kind.as_deref().unwrap_or("question");
    serde_json::from_value(serde_json::json!({
        "appliedSeq": 0,
        "botId": null,
        "cardSeq": 0,
        "children": { "running": 0, "total": 0 },
        "engine": {
            "providerInstanceId": head.provider_instance_id,
            "modelSelection": { "instanceId": head.provider_instance_id, "model": "unknown" },
            "runtimeMode": "auto",
            "cwd": ""
        },
        "engineRef": null,
        "epoch": "live-head",
        "followUpMode": "steer",
        "id": head.thread_id,
        "kind": "bot",
        "parent": null,
        "projectId": null,
        "status": "needs_you",
        "title": head.title_short,
        "updatedAt": at,
        "needsYouAt": at,
        "needsYou": { "kind": kind, "summary": "" },
        "latestAnswerExcerpt": "",
        "archivedAt": null,
        "openAsks": 1,
        "unread": head.unread_attention
    }))
    .ok()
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

    const NODE_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const TS: &str = "2026-12-29T00:00:00Z";

    fn needs_you_card(id: &str) -> goat2_contracts::ThreadCard {
        let mut c: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        c.id = goat2_contracts::ThreadId::new(id);
        c.title = format!("Ask {id}");
        c.updated_at = TS.into();
        c.status = goat2_contracts::ThreadStatus::NeedsYou;
        c.needs_you = Some(goat2_contracts::NeedsYou {
            kind: goat2_contracts::RequestKind::Approval,
            summary: format!("Approve {id}"),
            request_id: None,
        });
        c.needs_you_at = Some(TS.into());
        c.open_asks = 1;
        c
    }

    fn peer_hello(device: &str) -> PeerHello {
        PeerHello {
            hello: goat2_contracts::MeshHello {
                protocol_version: 1,
                min_protocol_version: 1,
                capabilities: vec![MESH_CAP_LIVE_HEADS.into(), MESH_CAP_MUX.into()],
                host_version: "1".into(),
            },
            machine: MachineRef {
                node_id: device.into(),
                name: "Peer A".into(),
            },
        }
    }

    fn status_with_poke(device: &str, poke: LiveHeadPoke) -> PeerHostStatus {
        let mut s: PeerHostStatus = serde_json::from_value(serde_json::json!({
            "machine": { "nodeId": device, "name": "Peer A" },
            "serverVersion": "1",
            "platform": "macos",
            "arch": "aarch64",
            "collectedAt": TS,
            "protocolVersion": 1,
            "minProtocolVersion": 1,
            "capabilities": ["cards", "host_status", MESH_CAP_LIVE_HEADS],
            "threads": { "running": 0, "waiting": 0, "queued": 0, "subagentsRunning": 0 },
            "providers": []
        }))
        .unwrap();
        s.live_heads = Some(poke);
        s
    }

    async fn serve_live_heads_ws(
        server: tokio::io::DuplexStream,
        device: String,
        digest: LiveHeadDigest,
        gate: Option<Arc<tokio::sync::Notify>>,
    ) {
        let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
        let hello = serde_json::to_string(&HostFrame::MeshHello {
            hello: peer_hello(&device).hello,
            machine: MachineRef {
                node_id: device,
                name: "Peer A".into(),
            },
        })
        .unwrap();
        ws.send(Message::Text(hello.into())).await.unwrap();
        if let Some(g) = gate {
            g.notified().await;
        }
        let body = serde_json::to_string(&digest).unwrap();
        ws.send(Message::Text(body.into())).await.unwrap();
        let _ = ws.close(None).await;
    }

    #[tokio::test]
    async fn poke_arriving_while_pull_in_flight_is_not_dropped() {
        let mut tracker = LiveHeadTracker::new("device-a", 1, 64);
        tracker.card_changed(&needs_you_card("thr-1"));
        let digest1 = tracker.digest();
        let poke1 = tracker.poke();
        tracker.card_changed(&needs_you_card("thr-2"));
        let digest2 = tracker.digest();
        let poke2 = tracker.poke();

        let entered1 = Arc::new(tokio::sync::Notify::new());
        let release1 = Arc::new(tokio::sync::Notify::new());
        struct ScriptedPullTransport {
            digests: Mutex<
                std::collections::VecDeque<(LiveHeadDigest, Option<Arc<tokio::sync::Notify>>)>,
            >,
            entered1: Arc<tokio::sync::Notify>,
            opens: AtomicU64,
        }
        impl PeerTransport for ScriptedPullTransport {
            fn open(&self, _target: ServiceTarget) -> TransportFuture {
                let n = self.opens.fetch_add(1, Ordering::SeqCst);
                let next = self.digests.lock().unwrap().pop_front();
                let entered1 = self.entered1.clone();
                Box::pin(async move {
                    let Some((digest, gate)) = next else {
                        return Err(LinkError::Refused);
                    };
                    let (client, server) = tokio::io::duplex(64 * 1024);
                    if n == 0 {
                        entered1.notify_one();
                    }
                    tokio::spawn(serve_live_heads_ws(server, "device-a".into(), digest, gate));
                    Ok(Box::pin(client) as PeerIo)
                })
            }
        }
        let transport = Arc::new(ScriptedPullTransport {
            digests: Mutex::new(std::collections::VecDeque::from([
                (digest1, Some(release1.clone())),
                (digest2, None),
            ])),
            entered1: entered1.clone(),
            opens: AtomicU64::new(0),
        });
        let bindings = Arc::new(Bindings::in_memory());
        bindings.check_and_bind("device-a", NODE_A, TS).unwrap();
        let pen = PenLinks::with_transport(
            transport.clone(),
            "self".into(),
            RemoteLinks::new(),
            bindings,
            Arc::new(IdentityAlerts::default()),
            None,
        );
        pen.sync(&[SnapshotMember {
            node_id: NODE_A.into(),
            noise_pub: "x".into(),
            name: "Peer A".into(),
            online: true,
        }]);
        let mgen = pen.members.lock().unwrap().get(NODE_A).unwrap().member_gen;

        // Start pull #1 and wait until it is actively in flight.
        pen.observe_live_heads(
            NODE_A,
            "device-a",
            mgen,
            &status_with_poke("device-a", poke1),
        );
        tokio::time::timeout(Duration::from_secs(2), entered1.notified())
            .await
            .expect("pull 1 started");

        // Poke #2 arrives while pull #1 is still in flight -> must NOT be dropped!
        pen.observe_live_heads(
            NODE_A,
            "device-a",
            mgen,
            &status_with_poke("device-a", poke2),
        );
        release1.notify_one();

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if pen
                    .live_heads_of("device-a")
                    .is_some_and(|h| h.digest_seq == 2 && h.heads.len() == 2)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("poke #2 arriving during pull #1 must be pulled and applied");
        assert_eq!(transport.opens.load(Ordering::SeqCst), 2);
        pen.stop();
    }

    #[tokio::test]
    async fn dead_pooled_mux_is_evicted_and_falls_back_to_one_shot_live_heads() {
        let mut tracker = LiveHeadTracker::new("device-a", 1, 64);
        tracker.card_changed(&needs_you_card("thr-1"));
        let digest = tracker.digest();
        let poke = tracker.poke();

        struct FallbackTransport {
            digest: LiveHeadDigest,
            opens: AtomicU64,
        }
        impl PeerTransport for FallbackTransport {
            fn open(&self, _target: ServiceTarget) -> TransportFuture {
                self.opens.fetch_add(1, Ordering::SeqCst);
                let digest = self.digest.clone();
                Box::pin(async move {
                    let (client, server) = tokio::io::duplex(64 * 1024);
                    tokio::spawn(serve_live_heads_ws(server, "device-a".into(), digest, None));
                    Ok(Box::pin(client) as PeerIo)
                })
            }
        }
        let transport = Arc::new(FallbackTransport {
            digest,
            opens: AtomicU64::new(0),
        });
        let bindings = Arc::new(Bindings::in_memory());
        bindings.check_and_bind("device-a", NODE_A, TS).unwrap();
        let pen = PenLinks::with_transport(
            transport.clone(),
            "self".into(),
            RemoteLinks::new(),
            bindings,
            Arc::new(IdentityAlerts::default()),
            None,
        );
        pen.sync(&[SnapshotMember {
            node_id: NODE_A.into(),
            noise_pub: "x".into(),
            name: "Peer A".into(),
            online: true,
        }]);
        let mgen = pen.members.lock().unwrap().get(NODE_A).unwrap().member_gen;

        // Seed a pooled mux stream whose server side closes on first request (dead/broken mux).
        let (mux_client, mux_server) = tokio::io::duplex(16 * 1024);
        let server_task = tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(mux_server).await.unwrap();
            let _ = ws.next().await; // read request then drop without answering
        });
        let (mux_ws, _) =
            tokio_tungstenite::client_async("ws://goat2/mesh/mux", Box::pin(mux_client) as PeerIo)
                .await
                .unwrap();
        let dead_conn = MuxPeerConn::from_socket(mux_ws, peer_hello("device-a"), mgen, 1);
        pen.mux_pool
            .lock()
            .unwrap()
            .conns
            .insert(NODE_A.to_owned(), dead_conn);

        pen.observe_live_heads(
            NODE_A,
            "device-a",
            mgen,
            &status_with_poke("device-a", poke),
        );

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if pen
                    .live_heads_of("device-a")
                    .is_some_and(|h| h.digest_seq == 1 && h.heads.len() == 1)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("live_heads pull must evict dead mux and fall back to /mesh/live_heads");
        assert!(
            !pen.mux_pool.lock().unwrap().conns.contains_key(NODE_A),
            "dead mux connection must be evicted from mux_pool"
        );
        assert_eq!(transport.opens.load(Ordering::SeqCst), 1);
        let _ = server_task.await;
        pen.stop();
    }
}
