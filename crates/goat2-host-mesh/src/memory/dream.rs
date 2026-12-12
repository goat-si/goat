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
    fleet_home_device_id: Option<&str>,
    pen_hub: &crate::pen_links::PenHubState,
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

    match health.state {
        crate::control_plane::ControlPlaneState::Active => {
            // 1. Explicit Fleet Home (`home_node_id`) wins when set on an active control plane.
            if let Some(home) = fleet_home_device_id
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                let is_leader = home == local_device_id;
                let reason = if is_leader {
                    "control_plane_fleet_home".to_owned()
                } else {
                    format!("queued_on_home:{home}")
                };
                return DreamLeaderStatus {
                    is_leader,
                    leader_device: Some(home.to_owned()),
                    raft_term: health.term,
                    reason,
                };
            }
            if peer_ids.is_empty()
                && !matches!(
                    pen_hub,
                    crate::pen_links::PenHubState::RemoteHubBound { .. }
                        | crate::pen_links::PenHubState::RemoteHubPendingBinding { .. }
                )
            {
                return DreamLeaderStatus {
                    is_leader: true,
                    leader_device: Some(local_device_id.to_owned()),
                    raft_term: health.term,
                    reason: "zero_bound_peers_local_home".to_owned(),
                };
            }
            // 1b. Fallback on an active control plane without an applied Fleet Home: Raft leader.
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
            // 2. Pen Hub authority (verified mesh founder from `pen/mesh.json`): every member of
            //    the mesh agrees on the same Pen Hub with zero split-brain and zero deadlock.
            match pen_hub {
                crate::pen_links::PenHubState::LocalHub => DreamLeaderStatus {
                    is_leader: true,
                    leader_device: Some(local_device_id.to_owned()),
                    raft_term: None,
                    reason: "pen_hub_leader".to_owned(),
                },
                crate::pen_links::PenHubState::RemoteHubBound { device_id, .. } => {
                    let is_leader = device_id == local_device_id;
                    let reason = if is_leader {
                        "pen_hub_leader".to_owned()
                    } else {
                        format!("queued_on_home:{device_id}")
                    };
                    DreamLeaderStatus {
                        is_leader,
                        leader_device: Some(device_id.clone()),
                        raft_term: None,
                        reason,
                    }
                }
                crate::pen_links::PenHubState::RemoteHubPendingBinding { pen_node_id } => {
                    // Fail closed while an active Pen Hub has not completed TOFU binding yet,
                    // even if `bound_peer_device_ids` is still empty at startup.
                    DreamLeaderStatus {
                        is_leader: false,
                        leader_device: None,
                        raft_term: None,
                        reason: format!("waiting_for_pen_hub_binding:{pen_node_id}"),
                    }
                }
                crate::pen_links::PenHubState::Unknown => {
                    if peer_ids.is_empty() {
                        return DreamLeaderStatus {
                            is_leader: true,
                            leader_device: Some(local_device_id.to_owned()),
                            raft_term: None,
                            reason: "zero_bound_peers_local_home".to_owned(),
                        };
                    }
                    // 3. Deterministic fallback when no Pen Hub or Fleet Home can be identified
                    //    (e.g. founder revoked or mesh.json unavailable): lexicographically lowest
                    //    device ID across local + bound peers so dreaming never deadlocks or splits.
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
            }
        }
        other => {
            if peer_ids.is_empty()
                && matches!(
                    pen_hub,
                    crate::pen_links::PenHubState::LocalHub
                        | crate::pen_links::PenHubState::Unknown
                )
            {
                return DreamLeaderStatus {
                    is_leader: true,
                    leader_device: Some(local_device_id.to_owned()),
                    raft_term: None,
                    reason: "zero_bound_peers_local_home".to_owned(),
                };
            }
            DreamLeaderStatus {
                is_leader: false,
                leader_device: None,
                raft_term: None,
                reason: format!("control_plane_inactive:{other:?}"),
            }
        }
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

        let (bound_peer_device_ids, pen_hub) = {
            let links = self
                .pen_links
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            match links {
                Some(l) => (
                    l.bound_members()
                        .into_iter()
                        .map(|(_, device_id, _)| device_id)
                        .collect(),
                    l.pen_hub_state(),
                ),
                None => (Vec::new(), crate::pen_links::PenHubState::Unknown),
            }
        };

        let health = self.control_plane.health_snapshot().await;
        let fleet_home = self.control_plane.fleet_home_device_id();
        resolve_host_dream_leader(
            &self.device_id,
            true,
            &bound_peer_device_ids,
            &health,
            fleet_home.as_deref(),
            &pen_hub,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_plane::{ControlPlaneHealth, ControlPlaneState};
    use crate::pen_links::PenHubState;

    #[test]
    fn host_dream_leader_election_enforces_fleet_home_and_pen_hub_precedence() {
        let peers_for_alpha = vec!["dev-beta".to_owned(), "dev-charlie".to_owned()];
        let peers_for_beta = vec!["dev-alpha".to_owned(), "dev-charlie".to_owned()];
        let peers_for_charlie = vec!["dev-beta".to_owned(), "dev-alpha".to_owned()];
        let disabled = ControlPlaneHealth::disabled();

        // 1. Disabled control plane + Pen Hub authority: Hub ("dev-zzz-hub") wins even though
        //    a peer ("dev-aaa-worker") sorts lexicographically earlier!
        let hub_peers = vec!["dev-aaa-worker".to_owned(), "dev-mmm-worker".to_owned()];
        let worker_a_peers = vec!["dev-zzz-hub".to_owned(), "dev-mmm-worker".to_owned()];
        let worker_b_peers = vec!["dev-aaa-worker".to_owned(), "dev-zzz-hub".to_owned()];

        let on_hub = resolve_host_dream_leader(
            "dev-zzz-hub",
            true,
            &hub_peers,
            &disabled,
            None,
            &PenHubState::LocalHub,
        );
        let remote_hub = PenHubState::RemoteHubBound {
            pen_node_id: "node-hub-0001".to_owned(),
            device_id: "dev-zzz-hub".to_owned(),
        };
        let on_worker_a = resolve_host_dream_leader(
            "dev-aaa-worker",
            true,
            &worker_a_peers,
            &disabled,
            None,
            &remote_hub,
        );
        let on_worker_b = resolve_host_dream_leader(
            "dev-mmm-worker",
            true,
            &worker_b_peers,
            &disabled,
            None,
            &remote_hub,
        );

        assert!(on_hub.is_leader);
        assert_eq!(on_hub.leader_device.as_deref(), Some("dev-zzz-hub"));
        assert_eq!(on_hub.reason, "pen_hub_leader");

        assert!(!on_worker_a.is_leader);
        assert_eq!(on_worker_a.leader_device.as_deref(), Some("dev-zzz-hub"));
        assert_eq!(on_worker_a.reason, "queued_on_home:dev-zzz-hub");

        assert!(!on_worker_b.is_leader);
        assert_eq!(on_worker_b.leader_device.as_deref(), Some("dev-zzz-hub"));
        assert_eq!(on_worker_b.reason, "queued_on_home:dev-zzz-hub");

        // 1b. Non-hub device before TOFU binding of active Pen Hub finishes: fails closed even
        //     with zero bound peers so boot races never split-brain dreaming.
        let pending_hub = PenHubState::RemoteHubPendingBinding {
            pen_node_id: "node-hub-0001".to_owned(),
        };
        let on_unbooted_peer =
            resolve_host_dream_leader("dev-aaa-worker", true, &[], &disabled, None, &pending_hub);
        assert!(!on_unbooted_peer.is_leader);
        assert!(on_unbooted_peer.leader_device.is_none());
        assert_eq!(
            on_unbooted_peer.reason,
            "waiting_for_pen_hub_binding:node-hub-0001"
        );

        // 2. Disabled control plane with unknown/revoked founder: deterministic fallback picks
        //    lexicographically lowest device ID — zero deadlock, zero split-brain.
        let alpha = resolve_host_dream_leader(
            "dev-alpha",
            true,
            &peers_for_alpha,
            &disabled,
            None,
            &PenHubState::Unknown,
        );
        let beta = resolve_host_dream_leader(
            "dev-beta",
            true,
            &peers_for_beta,
            &disabled,
            None,
            &PenHubState::Unknown,
        );
        let charlie = resolve_host_dream_leader(
            "dev-charlie",
            true,
            &peers_for_charlie,
            &disabled,
            None,
            &PenHubState::Unknown,
        );

        assert!(alpha.is_leader);
        assert_eq!(alpha.leader_device.as_deref(), Some("dev-alpha"));
        assert_eq!(alpha.reason, "control_plane_disabled_deterministic_leader");
        assert!(!beta.is_leader);
        assert_eq!(beta.leader_device.as_deref(), Some("dev-alpha"));
        assert_eq!(beta.reason, "queued_on_home:dev-alpha");
        assert!(!charlie.is_leader);
        assert_eq!(charlie.leader_device.as_deref(), Some("dev-alpha"));
        assert_eq!(charlie.reason, "queued_on_home:dev-alpha");

        // 3. Active control plane with explicit Fleet Home: Fleet Home takes precedence over Raft
        //    leader AND over Pen Hub.
        let mut active_raft_lead = ControlPlaneHealth::disabled();
        active_raft_lead.state = ControlPlaneState::Active;
        active_raft_lead.is_leader = true;
        active_raft_lead.leader_machine = Some("dev-charlie".to_owned());
        active_raft_lead.term = Some(7);

        let home_on_beta = resolve_host_dream_leader(
            "dev-beta",
            true,
            &peers_for_beta,
            &active_raft_lead,
            Some("dev-beta"),
            &remote_hub,
        );
        assert!(home_on_beta.is_leader);
        assert_eq!(home_on_beta.leader_device.as_deref(), Some("dev-beta"));
        assert_eq!(home_on_beta.raft_term, Some(7));
        assert_eq!(home_on_beta.reason, "control_plane_fleet_home");

        let raft_lead_but_not_home = resolve_host_dream_leader(
            "dev-charlie",
            true,
            &peers_for_charlie,
            &active_raft_lead,
            Some("dev-beta"),
            &PenHubState::LocalHub,
        );
        assert!(!raft_lead_but_not_home.is_leader);
        assert_eq!(
            raft_lead_but_not_home.leader_device.as_deref(),
            Some("dev-beta")
        );
        assert_eq!(raft_lead_but_not_home.raft_term, Some(7));
        assert_eq!(raft_lead_but_not_home.reason, "queued_on_home:dev-beta");

        // 3b. Active control plane WITHOUT Fleet Home defers strictly to Raft leader & term.
        let raft_lead = resolve_host_dream_leader(
            "dev-charlie",
            true,
            &peers_for_charlie,
            &active_raft_lead,
            None,
            &PenHubState::Unknown,
        );
        assert!(raft_lead.is_leader);
        assert_eq!(raft_lead.leader_device.as_deref(), Some("dev-charlie"));
        assert_eq!(raft_lead.raft_term, Some(7));
        assert_eq!(raft_lead.reason, "control_plane_raft_leader");

        let mut active_follower = active_raft_lead.clone();
        active_follower.is_leader = false;
        let raft_foll = resolve_host_dream_leader(
            "dev-alpha",
            true,
            &peers_for_alpha,
            &active_follower,
            None,
            &PenHubState::Unknown,
        );
        assert!(!raft_foll.is_leader);
        assert_eq!(raft_foll.leader_device.as_deref(), Some("dev-charlie"));
        assert_eq!(raft_foll.raft_term, Some(7));
        assert_eq!(raft_foll.reason, "queued_on_home:dev-charlie");

        // 4. Failed / Stopped / Superseded control plane stays fail-closed to avoid split-brain.
        for state in [
            ControlPlaneState::Failed,
            ControlPlaneState::Stopped,
            ControlPlaneState::Superseded,
        ] {
            let mut h = ControlPlaneHealth::disabled();
            h.state = state;
            let st = resolve_host_dream_leader(
                "dev-alpha",
                true,
                &peers_for_alpha,
                &h,
                None,
                &PenHubState::Unknown,
            );
            assert!(!st.is_leader, "state {state:?} must remain fail-closed");
            assert!(st.leader_device.is_none());
            assert!(st.reason.starts_with("control_plane_inactive:"));
        }

        // 5. Sync disabled or standalone zero-peer host stays local Home leader.
        let no_sync = resolve_host_dream_leader(
            "dev-charlie",
            false,
            &peers_for_charlie,
            &disabled,
            None,
            &remote_hub,
        );
        assert!(no_sync.is_leader);
        assert_eq!(no_sync.leader_device.as_deref(), Some("dev-charlie"));

        let no_peers = resolve_host_dream_leader(
            "dev-charlie",
            true,
            &[],
            &disabled,
            None,
            &PenHubState::Unknown,
        );
        assert!(no_peers.is_leader);
        assert_eq!(no_peers.leader_device.as_deref(), Some("dev-charlie"));
    }
}
