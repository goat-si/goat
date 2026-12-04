//! Host half of `memory/dream.rs` (PART_HOT_W2 W2-memA, split file). The dreaming engine moved to
//! goat2-host-memory and is re-exported here, so `crate::memory::dream::...` keeps resolving. The
//! leader oracle reads the control plane and Pen links, so it lives in goat2-host-mesh (W2-mesh) and
//! goat2-host re-exports this module at `goat2_host::memory::dream`.

pub use goat2_host_memory::dream::*;

use std::sync::Arc;

use async_trait::async_trait;

use super::service::MemoryService;

/// Host leader oracle backed by `goat2-control` openraft leader state and Pen 2 peer bindings.
pub struct HostDreamLeaderOracle {
    device_id: String,
    memory: std::sync::Weak<MemoryService>,
    control_plane: Arc<crate::control_plane::ControlPlaneHandle>,
    pen_links: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
}

impl HostDreamLeaderOracle {
    pub fn new(
        device_id: impl Into<String>,
        memory: std::sync::Weak<MemoryService>,
        control_plane: Arc<crate::control_plane::ControlPlaneHandle>,
        pen_links: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
    ) -> Self {
        Self {
            device_id: device_id.into(),
            memory,
            control_plane,
            pen_links,
        }
    }
}

fn resolve_host_dream_leader(
    local_device_id: &str,
    sync_enabled: bool,
    bound_peer_device_ids: &[String],
    health: &crate::control_plane::ControlPlaneHealth,
) -> DreamLeaderStatus {
    if !sync_enabled {
        return DreamLeaderStatus {
            is_leader: true,
            leader_device: Some(local_device_id.to_owned()),
            raft_term: None,
            reason: "sync_disabled_local_home".to_owned(),
        };
    }

    let peer_ids: Vec<&str> = bound_peer_device_ids
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != local_device_id)
        .collect();
    if peer_ids.is_empty() {
        return DreamLeaderStatus {
            is_leader: true,
            leader_device: Some(local_device_id.to_owned()),
            raft_term: None,
            reason: "zero_bound_peers_local_home".to_owned(),
        };
    }

    match health.state {
        crate::control_plane::ControlPlaneState::Active => {
            let leader_device = health
                .leader_machine
                .clone()
                .or_else(|| health.is_leader.then(|| local_device_id.to_owned()));
            let reason = if health.is_leader {
                "control_plane_raft_leader".to_owned()
            } else {
                format!(
                    "queued_on_home:{}",
                    leader_device.as_deref().unwrap_or("unknown")
                )
            };
            DreamLeaderStatus {
                is_leader: health.is_leader,
                leader_device,
                raft_term: health.term,
                reason,
            }
        }
        crate::control_plane::ControlPlaneState::Disabled => {
            // When the control plane is explicitly disabled on a multi-peer mesh, elect one
            // deterministic leader (lexicographically lowest device ID across local + bound
            // peers) so dreaming never deadlocks with 0 leaders and never split-brains.
            let elected = peer_ids
                .into_iter()
                .chain(std::iter::once(local_device_id))
                .min()
                .unwrap_or(local_device_id)
                .to_owned();
            let is_leader = elected == local_device_id;
            let reason = if is_leader {
                "control_plane_disabled_deterministic_leader".to_owned()
            } else {
                format!("queued_on_home:{elected}")
            };
            DreamLeaderStatus {
                is_leader,
                leader_device: Some(elected),
                raft_term: None,
                reason,
            }
        }
        other => DreamLeaderStatus {
            is_leader: false,
            leader_device: None,
            raft_term: None,
            reason: format!("control_plane_inactive:{other:?}"),
        },
    }
}

#[async_trait]
impl DreamLeaderOracle for HostDreamLeaderOracle {
    async fn leader_status(&self) -> DreamLeaderStatus {
        let sync_enabled = self
            .memory
            .upgrade()
            .is_some_and(|svc| svc.is_sync_enabled());
        if !sync_enabled {
            return DreamLeaderStatus {
                is_leader: true,
                leader_device: Some(self.device_id.clone()),
                raft_term: None,
                reason: "sync_disabled_local_home".to_owned(),
            };
        }

        let bound_peer_device_ids: Vec<String> = {
            let links = self
                .pen_links
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            links.map_or_else(Vec::new, |l| {
                l.bound_members()
                    .into_iter()
                    .map(|(_, device_id, _)| device_id)
                    .collect()
            })
        };
        if bound_peer_device_ids
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .all(|id| id.is_empty() || id == self.device_id)
        {
            return DreamLeaderStatus {
                is_leader: true,
                leader_device: Some(self.device_id.clone()),
                raft_term: None,
                reason: "zero_bound_peers_local_home".to_owned(),
            };
        }

        let health = self.control_plane.health_snapshot().await;
        resolve_host_dream_leader(&self.device_id, true, &bound_peer_device_ids, &health)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_dream_leader_election_breaks_disabled_control_plane_deadlock_deterministically() {
        use crate::control_plane::{ControlPlaneHealth, ControlPlaneState};

        let peers_for_alpha = vec!["dev-beta".to_owned(), "dev-charlie".to_owned()];
        let peers_for_beta = vec!["dev-alpha".to_owned(), "dev-charlie".to_owned()];
        let peers_for_charlie = vec!["dev-beta".to_owned(), "dev-alpha".to_owned()];

        // 1. Disabled control plane with 3 bound peers: deterministic election picks exactly 1
        //    leader (lexicographically lowest device ID = "dev-alpha") — zero deadlock, zero split-brain.
        let disabled = ControlPlaneHealth::disabled();
        let alpha = resolve_host_dream_leader("dev-alpha", true, &peers_for_alpha, &disabled);
        let beta = resolve_host_dream_leader("dev-beta", true, &peers_for_beta, &disabled);
        let charlie = resolve_host_dream_leader("dev-charlie", true, &peers_for_charlie, &disabled);

        assert!(alpha.is_leader);
        assert_eq!(alpha.leader_device.as_deref(), Some("dev-alpha"));
        assert_eq!(alpha.reason, "control_plane_disabled_deterministic_leader");

        assert!(!beta.is_leader);
        assert_eq!(beta.leader_device.as_deref(), Some("dev-alpha"));
        assert_eq!(beta.reason, "queued_on_home:dev-alpha");

        assert!(!charlie.is_leader);
        assert_eq!(charlie.leader_device.as_deref(), Some("dev-alpha"));
        assert_eq!(charlie.reason, "queued_on_home:dev-alpha");

        // 2. Active control plane defers strictly to Raft leader & term.
        let mut active_leader = ControlPlaneHealth::disabled();
        active_leader.state = ControlPlaneState::Active;
        active_leader.is_leader = true;
        active_leader.leader_machine = Some("dev-charlie".to_owned());
        active_leader.term = Some(7);
        let raft_lead =
            resolve_host_dream_leader("dev-charlie", true, &peers_for_charlie, &active_leader);
        assert!(raft_lead.is_leader);
        assert_eq!(raft_lead.leader_device.as_deref(), Some("dev-charlie"));
        assert_eq!(raft_lead.raft_term, Some(7));
        assert_eq!(raft_lead.reason, "control_plane_raft_leader");

        let mut active_follower = active_leader.clone();
        active_follower.is_leader = false;
        let raft_foll =
            resolve_host_dream_leader("dev-alpha", true, &peers_for_alpha, &active_follower);
        assert!(!raft_foll.is_leader);
        assert_eq!(raft_foll.leader_device.as_deref(), Some("dev-charlie"));
        assert_eq!(raft_foll.raft_term, Some(7));
        assert_eq!(raft_foll.reason, "queued_on_home:dev-charlie");

        // 3. Failed / Stopped / Superseded control plane stays fail-closed to avoid split-brain.
        for state in [
            ControlPlaneState::Failed,
            ControlPlaneState::Stopped,
            ControlPlaneState::Superseded,
        ] {
            let mut h = ControlPlaneHealth::disabled();
            h.state = state;
            let st = resolve_host_dream_leader("dev-alpha", true, &peers_for_alpha, &h);
            assert!(!st.is_leader, "state {state:?} must remain fail-closed");
            assert!(st.leader_device.is_none());
            assert!(st.reason.starts_with("control_plane_inactive:"));
        }

        // 4. Sync disabled or zero peers stays standalone local Home leader.
        let no_sync =
            resolve_host_dream_leader("dev-charlie", false, &peers_for_charlie, &disabled);
        assert!(no_sync.is_leader);
        assert_eq!(no_sync.leader_device.as_deref(), Some("dev-charlie"));

        let no_peers = resolve_host_dream_leader("dev-charlie", true, &[], &disabled);
        assert!(no_peers.is_leader);
        assert_eq!(no_peers.leader_device.as_deref(), Some("dev-charlie"));
    }
}
