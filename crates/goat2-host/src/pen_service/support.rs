use super::*;
pub(super) use goat2_host_mesh::pen_snapshot::{lost_relays, node_info, refused_while_stale};

/// Wakes the service loop each time the managed Pen turns healthy (its control socket answers), so a node it just
/// made registers at once instead of after [RETRY].
pub(super) async fn wake_when_healthy(
    mut health: watch::Receiver<crate::pen_supervisor::PenHealthSnapshot>,
    wake: Arc<tokio::sync::Notify>,
) {
    let mut was = false;
    loop {
        let healthy =
            health.borrow_and_update().state == crate::pen_supervisor::PenHealthState::Healthy;
        if healthy && !was {
            wake.notify_one();
        }
        was = healthy;
        if health.changed().await.is_err() {
            return;
        }
    }
}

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
/// - `TemporaryWeb` -> revocation/TTL check -> dedicated phone router as read-only `TemporaryWeb`,
/// - `Member` -> member check (`accept_delivery`) -> peer router only.
pub fn dispatch_delivery(
    delivery: goat2_mesh::pen::Delivery,
    access: &PeerAccess,
    phones: &crate::phones::Phones,
    temp_web: &goat2_host_mesh::temp_web_sessions::TemporaryWebSessions,
    pairings: &mpsc::Sender<(PeerIo, goat2_mesh::pen::ServicePairing)>,
    phone_streams: &mpsc::Sender<(PeerIo, PhoneDeliveryClient)>,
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
            if let Some((io, client)) =
                accept_phone_delivery(phones, client, delivery.rest, delivery.stream)
            {
                let _ = phone_streams.try_send((io, PhoneDeliveryClient::Client(client)));
            }
        }
        goat2_mesh::pen::ServiceFrom::TemporaryWeb(client) => {
            let client = client.clone();
            if let Some(temp) =
                accept_temp_web_delivery(temp_web, client, delivery.rest, delivery.stream)
            {
                let _ = phone_streams.try_send(temp);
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
