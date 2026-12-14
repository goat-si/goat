//! Run the Pool join and retry on membership changes.
use std::time::Duration;

use super::{Host, JoinCtx, NodeRecord, reconcile, reconcile_auto};

/// The join task: runs the join whenever this machine's control record is active, at start and
/// on each membership change, retrying failures with a growing pause. It ends once the installed
/// control plane is disabled.
pub(crate) async fn join_loop(h: Host) {
    let mut label: Option<String> = None;
    let mut backoff = Duration::from_secs(2);
    let mut auto_backoff = Duration::from_millis(250);
    loop {
        // The server installs the control plane after host start: look often until it is
        // there, so a machine that formed a Pool claims its main bot at once.
        if h.control_plane_slot().get().is_none() {
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        }
        let cp = h.control_plane();
        // No control record in this process, and none can start later (the slot is set once):
        // this machine is outside every Pool, so the join ends and keeps no timer.
        if cp.state() == crate::control_plane::ControlPlaneState::Disabled {
            tracing::debug!(target: "goat2_host_core::bot::pool", "pool join: no control record; nothing to join");
            return;
        }
        let node = cp.is_active().then(|| cp.node()).flatten();
        let Some(node) = node else {
            // Off (Pool not used), failed or stopped: nothing changes; look again later.
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };
        let mut membership = cp.watch_membership();
        if cp.is_auto() {
            let wait = match reconcile_auto(&h).await {
                Ok(()) => {
                    auto_backoff = Duration::from_millis(250);
                    Duration::from_secs(3600)
                }
                Err(err) => {
                    tracing::debug!(target: "goat2_host_core::bot::pool", %err, "waiting for automatic Pool join");
                    let wait = auto_backoff;
                    auto_backoff = (auto_backoff * 2).min(Duration::from_secs(4));
                    wait
                }
            };
            let _ = tokio::time::timeout(wait, membership.changed()).await;
            continue;
        }
        let health = cp.health_snapshot().await;
        let Some(machine) = health.machine_id.clone() else {
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };
        let label = match <Host as crate::api::WsHost>::this_machine(&h) {
            Some(m) => m.name,
            None => match &label {
                Some(l) => l.clone(),
                None => {
                    let found = tokio::task::spawn_blocking(goat2_fleet::label::machine_label)
                        .await
                        .unwrap_or_else(|_| "GOAT environment".to_owned());
                    label.insert(found).clone()
                }
            },
        };
        let ctx = JoinCtx {
            machine,
            node: node.id(),
            label,
            pooled: health.voters + health.learners >= 2,
        };
        match reconcile(&h, &NodeRecord(node), &ctx).await {
            Ok(report) => {
                backoff = Duration::from_secs(2);
                tracing::debug!(target: "goat2_host_core::bot::pool", ?report, "pool join run finished");
                // Again when the membership changes (a machine joins), and hourly.
                let _ = tokio::time::timeout(Duration::from_secs(3600), membership.changed()).await;
            }
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::bot::pool", %err, "pool join not finished; retrying");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(300));
            }
        }
    }
}
