//! Mesh-level memory synchronization loop, Pen Hub link wiring, and startup dream leader boot.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_mesh::pen::{PenNode, Snapshot};
use tokio::sync::broadcast::{Receiver, error::RecvError};

use crate::control_plane::ControlPlaneHandle;
use crate::memory::MemoryService;
use crate::memory::dream::HostDreamLeaderOracle;
use crate::memory::links::PeerSyncOutcome;
use crate::memory::service::{SyncOrigin, SyncTrigger};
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
                svc.request_sync(Some(device_id), SyncOrigin::Automatic);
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
            memory.request_sync(None, SyncOrigin::Automatic);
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

/// Some peers, by device id, or all of them.
#[derive(Debug, PartialEq, Eq)]
enum Peers {
    These(BTreeSet<String>),
    All,
}

impl Default for Peers {
    fn default() -> Self {
        Self::These(BTreeSet::new())
    }
}

impl Peers {
    /// Adds one peer, or all of them for `None`.
    fn add(&mut self, device_id: Option<String>) {
        match (&mut *self, device_id) {
            (Self::These(devices), Some(device)) => {
                devices.insert(device);
            }
            (_, None) => *self = Self::All,
            (Self::All, Some(_)) => {}
        }
    }

    fn has(&self, device_id: &str) -> bool {
        match self {
            Self::These(devices) => devices.contains(device_id),
            Self::All => true,
        }
    }
}

/// The requests one sync round answers, merged: which peers it covers, and for which of them a person asked.
#[derive(Debug, Default)]
pub struct SyncRound {
    peers: Peers,
    asked_by_person: Peers,
    /// Pen nodes that opened a memory session to this host since the last round.
    opened_to_us: BTreeSet<String>,
    /// Something other than a local write asked, so the round does not wait for more writes.
    at_once: bool,
}

impl SyncRound {
    /// A round with every peer that no person asked for.
    #[cfg(test)]
    pub(crate) fn automatic() -> Self {
        Self {
            peers: Peers::All,
            at_once: true,
            ..Self::default()
        }
    }

    pub(crate) fn covers(&self, device_id: &str) -> bool {
        self.peers.has(device_id)
    }

    pub(crate) fn person_asked_for(&self, device_id: &str) -> bool {
        self.asked_by_person.has(device_id)
    }

    pub(crate) fn opened_to_us(&self) -> impl Iterator<Item = &str> {
        self.opened_to_us.iter().map(String::as_str)
    }

    fn is_wanted(&self) -> bool {
        self.peers != Peers::default()
    }

    /// Merges one received trigger. Returns false once the channel is closed.
    fn add(&mut self, received: Result<SyncTrigger, RecvError>) -> bool {
        match received {
            Ok(SyncTrigger::SyncNow { device_id, origin }) => {
                if origin == SyncOrigin::Person {
                    self.asked_by_person.add(device_id.clone());
                }
                self.peers.add(device_id);
                self.at_once = true;
            }
            Ok(SyncTrigger::LocalWrite) => self.peers.add(None),
            Ok(SyncTrigger::PeerSession { node_id }) => {
                self.opened_to_us.insert(node_id);
            }
            Err(RecvError::Lagged(_)) => {
                self.peers.add(None);
                self.at_once = true;
            }
            Err(RecvError::Closed) => return false,
        }
        true
    }
}

/// Runs the debounced + periodic Pen memory sync loop until the memory trigger channel closes. It answers every
/// trigger sent after this call, also one sent before the returned future is first polled.
pub fn run_memory_sync_trigger_loop(
    memory: Arc<MemoryService>,
    pen_links: Arc<Mutex<Option<Arc<PenLinks>>>>,
) -> impl Future<Output = ()> + Send + 'static {
    let triggers = memory.subscribe_sync_triggers();
    answer_sync_triggers(triggers, memory, pen_links)
}

async fn answer_sync_triggers(
    mut rx: Receiver<SyncTrigger>,
    memory: Arc<MemoryService>,
    pen_links: Arc<Mutex<Option<Arc<PenLinks>>>>,
) {
    const LOCAL_WRITE_DEBOUNCE: Duration = Duration::from_millis(250);
    const PERIODIC_RECONCILE_INTERVAL: Duration = Duration::from_secs(300);

    let mut periodic = tokio::time::interval_at(
        tokio::time::Instant::now() + PERIODIC_RECONCILE_INTERVAL,
        PERIODIC_RECONCILE_INTERVAL,
    );
    periodic.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut next = SyncRound::default();
    let mut open = true;
    while open {
        while !next.is_wanted() {
            tokio::select! {
                received = rx.recv() => if !next.add(received) {
                    return;
                },
                _ = periodic.tick() => {
                    let has_peers = pen_links
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                        .is_some_and(|l| !l.bound_members().is_empty());
                    if memory.is_sync_enabled() && has_peers {
                        next.peers.add(None);
                        next.at_once = true;
                    }
                }
            }
        }
        let deadline = tokio::time::Instant::now() + LOCAL_WRITE_DEBOUNCE;
        while !next.at_once {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                received = rx.recv() => if !next.add(received) {
                    return;
                },
            }
        }
        let round = std::mem::take(&mut next);
        if !memory.is_sync_enabled() {
            continue;
        }
        let links = pen_links.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let Some(links) = links else {
            continue;
        };
        let running = links.sync_memory_all(&memory, &round);
        tokio::pin!(running);
        // Keep reading while the round runs: a slow peer can hold it for longer than the channel can buffer, and a
        // person's request must not be lost.
        let outcomes = loop {
            tokio::select! {
                outcomes = &mut running => break outcomes,
                received = rx.recv(), if open => open = next.add(received),
            }
        };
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
