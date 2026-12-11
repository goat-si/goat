use super::*;
pub(super) struct AbortTaskOnDrop<T>(pub(super) Option<tokio::task::JoinHandle<T>>);

impl<T> AbortTaskOnDrop<T> {
    pub(super) fn set(&mut self, handle: tokio::task::JoinHandle<T>) {
        if let Some(prev) = self.0.replace(handle) {
            prev.abort();
        }
    }

    pub(super) fn is_some(&self) -> bool {
        self.0.is_some()
    }
}

impl<T> Drop for AbortTaskOnDrop<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

pub(super) async fn join_opt<T>(
    task: &mut AbortTaskOnDrop<T>,
) -> Result<T, tokio::task::JoinError> {
    match task.0.as_mut() {
        Some(handle) => {
            let res = handle.await;
            task.0 = None;
            res
        }
        None => std::future::pending().await,
    }
}

pub(super) async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

pub(super) async fn watch_changed_opt(rx: &mut Option<watch::Receiver<u64>>) -> bool {
    match rx {
        Some(rx) => rx.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

pub(super) async fn recv_opt<T>(rx: &mut Option<&mut mpsc::Receiver<T>>) -> Option<T> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// The open watch's next snapshot, None when it ended; pending while no watch is open (it is being opened again).
pub(super) async fn recv_snapshot(
    watch: &mut Option<goat2_mesh::pen::SnapshotWatch>,
) -> Option<goat2_mesh::pen::Snapshot> {
    match watch {
        Some(watch) => watch.snapshots.recv().await,
        None => std::future::pending().await,
    }
}

/// The relays that had an uplink in before and lost it in after (connecting, replaced, or gone from the list).
pub(super) fn lost_relays(
    before: &goat2_mesh::pen::Snapshot,
    after: &goat2_mesh::pen::Snapshot,
) -> Vec<String> {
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

pub(super) async fn recv_delivery(
    listener: &mut Option<&mut DeliveryListener>,
) -> Option<goat2_mesh::pen::Delivery> {
    match listener {
        Some(listener) => listener.deliveries.recv().await,
        None => std::future::pending().await,
    }
}

/// Routes one proved Pen `goat2-raft` (`goat2.raft`) delivery strictly to the active Raft
/// control plane:
/// - Only `ServiceFrom::Member` is admitted (`Client` and `Pairing` are always dropped).
/// - Caller must satisfy `PeerAccess::peer_may(caller, PeerCapability::ControlRaft)`.
/// - Stream is wrapped in `goat2_control::wire::Prefixed` (preserving handshake `rest` bytes)
///   and served via `ControlPlaneHandle::serve_verified_stream` with immediate revocation on
///   member departure or session end.
///
/// Returns `true` if a handler task was spawned, `false` if refused/dropped.
pub fn dispatch_raft_delivery(
    delivery: goat2_mesh::pen::Delivery,
    access: &Arc<PeerAccess>,
    control_plane: &Arc<crate::control_plane::ControlPlaneHandle>,
) -> bool {
    if !control_plane.is_active() {
        tracing::debug!(target: "goat2_host::pen_service", "raft stream refused: control plane is not active");
        return false;
    }
    let Some(caller) = delivery.identity.caller() else {
        tracing::info!(target: "goat2_host::pen_service", "raft stream refused: not a member delivery");
        return false;
    };
    if delivery.identity.stream != RAFT_SERVICE {
        tracing::warn!(target: "goat2_host::pen_service",
            stream = %delivery.identity.stream,
            expected = RAFT_SERVICE,
            "raft stream refused: unexpected Pen service name"
        );
        return false;
    }
    if !access.peer_may(&caller.node_id, PeerCapability::ControlRaft) {
        tracing::info!(target: "goat2_host::pen_service",
            node = %caller.node_id,
            "raft stream refused: not a mesh member or is this host"
        );
        return false;
    }
    let caller_node_id = caller.node_id.clone();
    let revoked_node_id = caller_node_id.clone();
    let cp = Arc::clone(control_plane);
    let access = Arc::clone(access);
    let stream = goat2_control::wire::Prefixed::new(delivery.rest, delivery.stream);
    tracing::debug!(target: "goat2_host::pen_service", node = %caller_node_id, "raft stream accepted");
    tokio::spawn(async move {
        let revoked = async move {
            access
                .wait_revoked(&revoked_node_id, PeerCapability::ControlRaft)
                .await;
        };
        cp.serve_verified_stream(caller_node_id, stream, revoked)
            .await;
    });
    true
}

/// Routes one proved Pen delivery strictly by its `ServiceFrom` variant:
/// - `Pairing` -> pairing router only,
/// - `Client` -> listed-phone check -> dedicated phone router only (never `peer_router`),
/// - `Member` -> member check (`accept_delivery`) -> peer router only.
pub fn dispatch_delivery(
    delivery: goat2_mesh::pen::Delivery,
    access: &PeerAccess,
    phones: &crate::phones::Phones,
    pairings: &mpsc::Sender<(PeerIo, goat2_mesh::pen::ServicePairing)>,
    phone_streams: &mpsc::Sender<(PeerIo, goat2_mesh::pen::ServiceClient)>,
    peers: &mpsc::Sender<(PeerIo, Peer)>,
) {
    match &delivery.identity.from {
        goat2_mesh::pen::ServiceFrom::Pairing(pairing) => {
            let pairing = pairing.clone();
            tracing::info!(target: "goat2_host::pen_service", "phone pairing stream accepted");
            // a full queue closes the stream (the phone sees the stream break and tries again)
            let _ = pairings.try_send((
                crate::ws::peer::peer_io(delivery.rest, delivery.stream),
                pairing,
            ));
        }
        goat2_mesh::pen::ServiceFrom::Client(client) => {
            let client = client.clone();
            if let Some(phone) =
                accept_phone_delivery(phones, client, delivery.rest, delivery.stream)
            {
                let _ = phone_streams.try_send(phone);
            }
        }
        goat2_mesh::pen::ServiceFrom::Member(_) => {
            if let Some(peer) = accept_delivery(access, delivery) {
                // the router's queue is as deep as the listener's live places: a full one closes the stream
                let _ = peers.try_send(peer);
            }
        }
    }
}

/// What the phone invites need from a snapshot: this node's id and Noise key and its relays, the ones with an uplink
/// first (in the node's order within each group), so an invite names relays a phone can meet this node on.
pub(super) fn node_info(
    node: &PenNode,
    snapshot: &goat2_mesh::pen::Snapshot,
) -> Option<crate::phones::NodeInfo> {
    let me = snapshot
        .members
        .iter()
        .find(|m| m.node_id == snapshot.self_id)?;
    Some(crate::phones::NodeInfo {
        channel: node.channel,
        node_id: snapshot.self_id.clone(),
        noise_pub: goat2_mesh::pen::decode_key32(&me.noise_pub)?,
        relays: {
            let mut relays: Vec<&goat2_mesh::pen::SnapshotRelay> = snapshot.relays.iter().collect();
            relays.sort_by_key(|r| r.uplink != "up");
            relays.into_iter().map(|r| r.url.clone()).collect()
        },
    })
}

pub(super) fn member_ids(snapshot: &goat2_mesh::pen::Snapshot) -> BTreeSet<String> {
    snapshot.members.iter().map(|m| m.node_id.clone()).collect()
}

pub(super) struct ClearOnDrop(
    pub(super) Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
);

impl Drop for ClearOnDrop {
    fn drop(&mut self) {
        if let Some(links) = self.0.lock().unwrap_or_else(|p| p.into_inner()).take() {
            links.stop();
        }
    }
}

pub(super) struct DetachOnDrop(pub(super) Arc<crate::phones::Phones>);

impl Drop for DetachOnDrop {
    fn drop(&mut self) {
        self.0.detach();
    }
}

pub(super) struct DetachControlPlaneOnDrop(
    pub(super) Arc<crate::control_plane::ControlPlaneHandle>,
);

impl Drop for DetachControlPlaneOnDrop {
    fn drop(&mut self) {
        self.0.detach_transport();
        self.0.clear_pen_snapshot();
        self.0.set_raft_service_health(None);
    }
}

pub(super) struct CloseOnDrop(pub(super) Arc<PeerAccess>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close_all();
    }
}

pub(super) struct ClosePhonesOnDrop(pub(super) PhoneGate);

impl Drop for ClosePhonesOnDrop {
    fn drop(&mut self) {
        self.0.close_all();
    }
}

pub(super) struct AbortOnDrop(pub(super) tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
