use std::time::Duration;

use goat2_mesh::pen::{
    DeliveryListener, PenNode, Registration, RegistrationEvent, ServiceKey, listen_deliveries,
    register,
};
use tokio::sync::{mpsc, watch};

use crate::control_plane::{ControlPlaneHandle, RaftServiceHealth};

use super::{AbortTaskOnDrop, RAFT_SERVICE, RaftReconnectBackoff};

pub(super) struct RaftServiceSession {
    pub(super) _pin_tx: watch::Sender<goat2_mesh::pen::DeliveryPin>,
    pub(super) listener: DeliveryListener,
    pub(super) events: mpsc::Receiver<RegistrationEvent>,
    pub(super) _reg: Registration,
    pub(super) connected_at: std::time::Instant,
}

pub(super) fn spawn_raft_registration(
    task: &mut AbortTaskOnDrop<Result<RaftServiceSession, String>>,
    node: &PenNode,
    mesh: &str,
    self_id: &str,
) {
    let (node, mesh, self_id) = (node.clone(), mesh.to_owned(), self_id.to_owned());
    task.set(tokio::spawn(async move {
        let key = ServiceKey::random();
        let (pin_tx, pin) = watch::channel(goat2_mesh::pen::DeliveryPin {
            channel: node.channel,
            key: key.clone(),
            name: RAFT_SERVICE.into(),
            mesh: mesh.clone(),
            self_id: self_id.clone(),
        });
        let listener = listen_deliveries(pin)
            .await
            .map_err(|e| format!("delivery listener failed: {e}"))?;
        let mut reg = register(&node, RAFT_SERVICE, listener.port, &key)
            .await
            .map_err(|e| format!("service registration failed: {e}"))?;
        let events = std::mem::replace(&mut reg.events, mpsc::channel(1).1);
        tracing::info!(%mesh, node = %self_id, service = RAFT_SERVICE, "pen service goat2-raft registered");
        Ok(RaftServiceSession {
            _pin_tx: pin_tx,
            listener,
            events,
            _reg: reg,
            connected_at: std::time::Instant::now(),
        })
    }));
}

pub(super) fn schedule_raft_reconnect(
    cp: &ControlPlaneHandle,
    raft_backoff: &mut RaftReconnectBackoff,
    raft_retry_at: &mut Option<tokio::time::Instant>,
    connected_for: Option<Duration>,
    err: String,
    log_context: &str,
) {
    if !cp.is_active() {
        cp.set_raft_service_health(None);
        *raft_retry_at = None;
        return;
    }
    let delay = raft_backoff.on_failure(connected_for);
    tracing::warn!(%err, service = RAFT_SERVICE, attempt = raft_backoff.attempts(), wait_ms = delay.as_millis() as u64, "{log_context}");
    cp.set_raft_service_health(Some(RaftServiceHealth::reconnecting(
        raft_backoff.attempts(),
        err,
    )));
    *raft_retry_at = Some(tokio::time::Instant::now() + delay);
}

pub(super) fn handle_raft_connect_result(
    cp: &ControlPlaneHandle,
    joined: Result<Result<RaftServiceSession, String>, tokio::task::JoinError>,
    raft_backoff: &mut RaftReconnectBackoff,
    raft_retry_at: &mut Option<tokio::time::Instant>,
) -> Option<RaftServiceSession> {
    if !cp.is_active() {
        cp.set_raft_service_health(None);
        *raft_retry_at = None;
        return None;
    }
    let (err, ctx) = match joined {
        Ok(Ok(session)) => {
            cp.set_raft_service_health(Some(RaftServiceHealth::registered(
                raft_backoff.attempts(),
            )));
            return Some(session);
        }
        Ok(Err(err)) => (
            err,
            "pen service goat2-raft registration failed; scheduling reconnect",
        ),
        Err(je) => (
            format!("raft registration task aborted: {je}"),
            "pen service goat2-raft registration task failed; scheduling reconnect",
        ),
    };
    schedule_raft_reconnect(cp, raft_backoff, raft_retry_at, None, err, ctx);
    None
}
