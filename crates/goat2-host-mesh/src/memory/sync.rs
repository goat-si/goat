//! Mesh-level memory synchronization loop, Pen Hub link wiring, and startup dream leader boot.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_mesh::pen::{PenNode, Snapshot};

use crate::control_plane::ControlPlaneHandle;
use crate::memory::MemoryService;
use crate::memory::dream::HostDreamLeaderOracle;
use crate::memory::links::PeerSyncOutcome;
use crate::memory::service::SyncTrigger;
use crate::pen_links::PenLinks;

/// Wires verified Pen Hub (founder) identity and peer-connect memory sync trigger onto `links`.
pub fn configure_pen_links_memory(
    links: &Arc<PenLinks>,
    node: &PenNode,
    mesh_id: &str,
    memory: Option<Arc<MemoryService>>,
) {
    links.set_founder_node_id(node.founder_node_id(mesh_id));
    if let Some(memory) = memory {
        let weak = Arc::downgrade(&memory);
        links.set_on_peer_connected(Some(Arc::new(move |device_id| {
            if let Some(svc) = weak.upgrade()
                && svc.is_sync_enabled()
            {
                svc.request_sync_now(Some(device_id));
            }
        })));
    }
}

/// Refreshes memory leader/sync status and requests a proactive sync round when mesh readiness or
/// peer bindings change (avoiding empty `sync.peers` after boot or late peer binding).
pub fn notify_memory_mesh_ready(memory: Option<Arc<MemoryService>>) {
    if let Some(memory) = memory {
        memory.mark_status_dirty();
        if memory.is_sync_enabled() {
            memory.request_sync_now(None);
        }
    }
}

/// True when `after` adds a member or transitions any remote member from offline to online.
pub fn snapshot_has_newly_reachable_member(before: &Snapshot, after: &Snapshot) -> bool {
    after.members.iter().any(|now| {
        now.node_id != after.self_id
            && !before
                .members
                .iter()
                .any(|prev| prev.node_id == now.node_id && (!now.online || prev.online))
    })
}

/// Initializes the Pen Hub / ControlPlane dreaming leader oracle, runs crash recovery, and starts
/// the hourly transactional dreaming scheduler.
pub async fn start_dream_boot_and_scheduler(
    memory: Arc<MemoryService>,
    control_plane: Arc<ControlPlaneHandle>,
    pen_links: Arc<Mutex<Option<Arc<PenLinks>>>>,
) {
    let device_id = memory
        .device_id()
        .await
        .unwrap_or_else(|_| "local".to_owned());
    let oracle = Arc::new(HostDreamLeaderOracle::new(
        device_id,
        Arc::downgrade(&memory),
        control_plane,
        pen_links,
    ));
    memory.dream_engine().set_leader_oracle(oracle);
    if let Err(err) = memory.recover_incomplete_dreams().await {
        tracing::warn!(%err, "startup memory dream crash recovery failed");
    }
    let _ = memory.start_transactional_dream_scheduler(Duration::from_secs(3_600));
}

/// Runs the debounced + periodic Pen memory sync loop until the memory trigger channel closes.
pub async fn run_memory_sync_trigger_loop(
    memory: Arc<MemoryService>,
    pen_links: Arc<Mutex<Option<Arc<PenLinks>>>>,
) {
    const LOCAL_WRITE_DEBOUNCE: Duration = Duration::from_millis(250);
    const PERIODIC_RECONCILE_INTERVAL: Duration = Duration::from_secs(300);

    let mut rx = memory.subscribe_sync_triggers();
    let mut periodic = tokio::time::interval_at(
        tokio::time::Instant::now() + PERIODIC_RECONCILE_INTERVAL,
        PERIODIC_RECONCILE_INTERVAL,
    );
    periodic.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let (mut target, mut debounce_local_write) = tokio::select! {
            recv = rx.recv() => match recv {
                Ok(SyncTrigger::SyncNow { device_id }) => (device_id, false),
                Ok(SyncTrigger::LocalWrite) => (None, true),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => (None, false),
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            },
            _ = periodic.tick() => {
                if !memory.is_sync_enabled() {
                    continue;
                }
                let has_peers = pen_links
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .as_ref()
                    .is_some_and(|l| !l.bound_members().is_empty());
                if !has_peers {
                    continue;
                }
                (None, false)
            }
        };
        if debounce_local_write {
            let deadline = tokio::time::Instant::now() + LOCAL_WRITE_DEBOUNCE;
            loop {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => break,
                    more = rx.recv() => match more {
                        Ok(SyncTrigger::SyncNow { device_id }) => {
                            if device_id.is_none() {
                                target = None;
                            }
                            debounce_local_write = false;
                            break;
                        }
                        Ok(SyncTrigger::LocalWrite)
                        | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            target = None;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    }
                }
            }
            let _ = debounce_local_write;
        }
        if !memory.is_sync_enabled() {
            continue;
        }
        let links = pen_links.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(links) = links {
            let outcomes = links.sync_memory_all(&memory, target.as_deref()).await;
            let synced = outcomes
                .iter()
                .filter(|(_, o)| matches!(o, PeerSyncOutcome::Synced))
                .count();
            let failed = outcomes.len().saturating_sub(synced);
            if failed > 0 {
                tracing::debug!(
                    target: "goat2_host_mesh::memory_sync",
                    synced,
                    failed,
                    "memory sync round finished with peer failures"
                );
            }
        }
    }
}
