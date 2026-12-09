//! Hub/Home promotion and step-down operations on an active [`ControlPlaneHandle`].
//!
//! Enforces Raft voter membership, odd voter counts, witness refusal, fleet health facts
//! (online, enabled, version, disk/host pressure), explicit confirmation gates for switching
//! or offline takeover, and safe caught-up leadership transfer.

use goat2_contracts::{FleetSnapshot, HostPressureLevel, MachineState};
use goat2_control::node::ProposeError;
use goat2_control::status::{MemberRole, MemberStatus, PauseReason, Writes};
use goat2_control::{Command, ControlNode, Response};
use serde::Serialize;

use super::handle::{ControlPlaneError, ControlPlaneHandle};

/// Request to set the fleet's Hub (Home) machine via the active control record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetHubRequest {
    pub node_id: String,
    pub confirm_switch: bool,
    pub confirm_takeover: bool,
}

/// Request for the current leader to step down and hand Hub (Home) to another online voter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StepDownHubRequest {
    pub target_node_id: Option<String>,
}

/// Outcome of a committed Hub (Home) mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubMutationOutcome {
    pub home_node_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_home_node_id: Option<String>,
    pub already_home: bool,
    pub leader_transfer_requested: bool,
    pub handover_pending: bool,
}

/// HTTP/surface error class for Hub mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubOpErrorKind {
    InvalidRequest,
    NotFound,
    FailedPrecondition,
    Unavailable,
}

/// Structured refusal or failure returned by Hub mutations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubOpError {
    pub kind: HubOpErrorKind,
    pub reason: &'static str,
    pub message: String,
}

impl HubOpError {
    fn new(kind: HubOpErrorKind, reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            reason,
            message: message.into(),
        }
    }
}

/// Verifies a machine's fleet health facts allow it to serve as Hub.
pub fn check_machine_eligibility(
    snapshot: &FleetSnapshot,
    node_id: &str,
) -> Result<(), HubOpError> {
    let Some(machine) = snapshot
        .machines
        .iter()
        .find(|m| m.status.machine.node_id == node_id)
    else {
        return Err(HubOpError::new(
            HubOpErrorKind::NotFound,
            "machine_not_found",
            format!("Machine {node_id} is not in this fleet."),
        ));
    };

    if machine.status.enabled == Some(false) || machine.status.state == MachineState::GoatOff {
        return Err(HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "machine_switched_off",
            format!(
                "{} is switched off. Turn GOAT on for this machine first.",
                machine.status.machine.name
            ),
        ));
    }

    if machine.status.state == MachineState::UpdateNeeded {
        return Err(HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "outdated_version",
            format!(
                "{} needs a GOAT update before it can serve as Hub.",
                machine.status.machine.name
            ),
        ));
    }

    if machine.status.state != MachineState::Online {
        return Err(HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "machine_offline",
            format!(
                "{} is offline. Bring it online before setting it as Hub.",
                machine.status.machine.name
            ),
        ));
    }

    if let Some(sample) = &machine.sample
        && (sample.disk.level == HostPressureLevel::Critical
            || sample.pressure.level == HostPressureLevel::Critical)
    {
        return Err(HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "low_disk",
            format!(
                "{} is under critical disk or system pressure. Free resources before setting it as Hub.",
                machine.status.machine.name
            ),
        ));
    }

    Ok(())
}

/// Returns true when `node_id` is present in `snapshot`, enabled, and online.
pub fn is_machine_online(snapshot: &FleetSnapshot, node_id: &str) -> bool {
    snapshot
        .machines
        .iter()
        .find(|m| m.status.machine.node_id == node_id)
        .is_some_and(|m| m.status.enabled != Some(false) && m.status.state == MachineState::Online)
}

fn map_active_node_err(err: ControlPlaneError) -> HubOpError {
    match err {
        ControlPlaneError::Inactive("disabled") => HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "control_plane_disabled",
            "Hub switching activates once the fleet control plane is enabled on this machine.",
        ),
        ControlPlaneError::Inactive("stopped") => HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "control_plane_stopped",
            "The fleet control plane is stopped on this machine.",
        ),
        ControlPlaneError::Inactive("failed") => HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "control_plane_failed",
            "The fleet control plane failed to start on this machine.",
        ),
        ControlPlaneError::Superseded(_) => HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "control_plane_superseded",
            "A newer Hub lineage replaced this control record. Rejoin the active Hub.",
        ),
        ControlPlaneError::Inactive(_) => HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "control_plane_unavailable",
            "The fleet control plane is not active on this machine.",
        ),
        other => HubOpError::new(
            HubOpErrorKind::Unavailable,
            "control_plane_unavailable",
            other.to_string(),
        ),
    }
}

fn check_set_home_response(resp: Response) -> Result<(), HubOpError> {
    match resp {
        Response::HomeSet => Ok(()),
        Response::StateFull { .. } => Err(HubOpError::new(
            HubOpErrorKind::Unavailable,
            "control_plane_state_full",
            "The fleet control record is full and cannot record a Hub change right now.",
        )),
        _ => Err(HubOpError::new(
            HubOpErrorKind::Unavailable,
            "control_plane_unexpected_response",
            "The fleet control record returned an unexpected response to SetHome.",
        )),
    }
}

fn map_writes_paused(reason: PauseReason) -> HubOpError {
    match reason {
        PauseReason::Superseded => HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "control_plane_superseded",
            "A newer Hub lineage replaced this control record. Writes are paused.",
        ),
        PauseReason::TooFewAnswering => HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "quorum_lost_restart_required",
            "Too few Hub voters are answering. Bring a majority of voters online to change Hub.",
        ),
        PauseReason::NoLeader => HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "no_leader",
            "No Hub leader is currently elected. Wait for an election or bring voters online.",
        ),
    }
}

fn map_propose_err(err: ProposeError) -> HubOpError {
    match err {
        ProposeError::Superseded(_) => HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "control_plane_superseded",
            "A newer Hub lineage replaced this control record. Writes are paused.",
        ),
        ProposeError::Forward(fwd) => HubOpError::new(
            HubOpErrorKind::Unavailable,
            "no_leader",
            format!("Could not forward Hub change to the current leader: {fwd}"),
        ),
        other => HubOpError::new(
            HubOpErrorKind::Unavailable,
            "hub_propose_failed",
            format!("Could not commit Hub change: {other}"),
        ),
    }
}

/// Resolves the 3-way leadership transfer decision after `Command::SetHome` commits:
/// 1. Target is self AND self is already leader -> `(false, false)` (never transfer to self).
/// 2. Self is leader AND target is a different caught-up voter -> request `transfer_leader`.
/// 3. Self is a follower OR target is not caught up yet -> `(false, true)` (`HomeReclaim` finishes).
async fn maybe_transfer_leader(
    node: &ControlNode,
    self_node_id: u64,
    this_is_leader: bool,
    target: &MemberStatus,
) -> (bool, bool) {
    if this_is_leader && target.node_id == self_node_id {
        return (false, false);
    }
    if this_is_leader && target.node_id != self_node_id && target.caught_up == Some(true) {
        return match node.raft().trigger().transfer_leader(target.node_id).await {
            Ok(()) => (true, false),
            Err(_) => (false, true),
        };
    }
    (false, true)
}

impl ControlPlaneHandle {
    /// Promotes `req.node_id` to be the fleet's Hub (Home) machine through the active Raft record.
    pub async fn set_hub_home(
        &self,
        snapshot: &FleetSnapshot,
        req: SetHubRequest,
    ) -> Result<HubMutationOutcome, HubOpError> {
        let target_id = req.node_id.trim().to_owned();
        if target_id.is_empty() {
            return Err(HubOpError::new(
                HubOpErrorKind::InvalidRequest,
                "invalid_node_id",
                "Machine nodeId is required.",
            ));
        }

        let node = self.active_node().map_err(map_active_node_err)?;
        let status = node.status().await.ok_or_else(|| {
            HubOpError::new(
                HubOpErrorKind::Unavailable,
                "control_plane_unavailable",
                "Control record status is unavailable.",
            )
        })?;

        if let Writes::Paused { reason } = status.writes {
            return Err(map_writes_paused(reason));
        }

        let voters: Vec<&MemberStatus> = status.members.iter().filter(|m| m.voter).collect();
        if voters.is_empty() || voters.len().is_multiple_of(2) {
            return Err(HubOpError::new(
                HubOpErrorKind::FailedPrecondition,
                "even_voter_set",
                "Hub changes require an odd voter quorum (1, 3, or 5 voters).",
            ));
        }

        let Some(target_member) = voters.iter().copied().find(|m| m.machine == target_id) else {
            return Err(HubOpError::new(
                HubOpErrorKind::FailedPrecondition,
                "not_a_voter",
                "This machine is not a voting Hub member and cannot coordinate the fleet.",
            ));
        };

        if target_member.node_id == status.node_id && status.role == MemberRole::Witness {
            return Err(HubOpError::new(
                HubOpErrorKind::FailedPrecondition,
                "witness_ineligible",
                "Witness nodes vote for quorum but cannot serve as Hub.",
            ));
        }

        check_machine_eligibility(snapshot, &target_id)?;

        let this_is_leader = status
            .members
            .iter()
            .any(|m| m.node_id == status.node_id && m.leading);
        let previous_home = status.home.clone();

        if previous_home.as_deref() == Some(target_id.as_str()) {
            let (leader_transfer_requested, handover_pending) = if target_member.leading {
                (false, false)
            } else {
                maybe_transfer_leader(&node, status.node_id, this_is_leader, target_member).await
            };
            return Ok(HubMutationOutcome {
                home_node_id: target_id,
                previous_home_node_id: previous_home,
                already_home: true,
                leader_transfer_requested,
                handover_pending,
            });
        }

        if let Some(prev) = previous_home.as_deref() {
            if is_machine_online(snapshot, prev) {
                if !req.confirm_switch {
                    return Err(HubOpError::new(
                        HubOpErrorKind::FailedPrecondition,
                        "confirm_switch_required",
                        format!("Confirm switching Hub from {prev} to {target_id}."),
                    ));
                }
            } else if !req.confirm_takeover {
                return Err(HubOpError::new(
                    HubOpErrorKind::FailedPrecondition,
                    "confirm_takeover_required",
                    format!(
                        "Current Hub {prev} is offline. Confirm taking over Hub role on {target_id}."
                    ),
                ));
            }
        }

        let (_, resp) = node
            .propose_or_forward(Command::SetHome {
                machine: target_id.clone(),
            })
            .await
            .map_err(map_propose_err)?;
        check_set_home_response(resp)?;

        *self.fleet_home.lock().unwrap_or_else(|p| p.into_inner()) = Some(target_id.clone());

        let (leader_transfer_requested, handover_pending) =
            maybe_transfer_leader(&node, status.node_id, this_is_leader, target_member).await;

        Ok(HubMutationOutcome {
            home_node_id: target_id,
            previous_home_node_id: previous_home,
            already_home: false,
            leader_transfer_requested,
            handover_pending,
        })
    }

    /// Steps down from leading on this machine and hands Hub (Home) to another online voter.
    pub async fn step_down_hub_home(
        &self,
        snapshot: &FleetSnapshot,
        req: StepDownHubRequest,
    ) -> Result<HubMutationOutcome, HubOpError> {
        let node = self.active_node().map_err(map_active_node_err)?;
        let status = node.status().await.ok_or_else(|| {
            HubOpError::new(
                HubOpErrorKind::Unavailable,
                "control_plane_unavailable",
                "Control record status is unavailable.",
            )
        })?;

        if let Writes::Paused { reason } = status.writes {
            return Err(map_writes_paused(reason));
        }

        let Some(local_member) = status
            .members
            .iter()
            .find(|m| m.node_id == status.node_id && m.leading)
        else {
            return Err(HubOpError::new(
                HubOpErrorKind::FailedPrecondition,
                "not_current_leader",
                "Only the active Hub leader can step down. Pick a new Hub directly to switch.",
            ));
        };

        if status.home.as_deref() != Some(local_member.machine.as_str()) {
            return Err(HubOpError::new(
                HubOpErrorKind::FailedPrecondition,
                "not_current_home",
                "Only the active Hub machine can step down. Use Set as Hub with takeover confirmation instead.",
            ));
        }

        if !is_machine_online(snapshot, &local_member.machine) {
            return Err(HubOpError::new(
                HubOpErrorKind::FailedPrecondition,
                "hub_not_online",
                "The current Hub is offline or switched off and cannot step down cleanly. Use Set as Hub with takeover confirmation instead.",
            ));
        }

        let voters: Vec<&MemberStatus> = status.members.iter().filter(|m| m.voter).collect();
        if voters.len() < 3 || voters.len().is_multiple_of(2) {
            return Err(HubOpError::new(
                HubOpErrorKind::FailedPrecondition,
                "cannot_step_down_solo",
                "Add at least two other voting machines before stepping down from Hub.",
            ));
        }

        let target_member = if let Some(explicit) = req.target_node_id.as_deref() {
            let trimmed = explicit.trim();
            if trimmed.is_empty() {
                return Err(HubOpError::new(
                    HubOpErrorKind::InvalidRequest,
                    "invalid_node_id",
                    "Target standby nodeId cannot be empty.",
                ));
            }
            let Some(member) = voters
                .iter()
                .copied()
                .find(|m| m.machine == trimmed && m.node_id != status.node_id)
            else {
                return Err(HubOpError::new(
                    HubOpErrorKind::FailedPrecondition,
                    "not_a_voter",
                    "Standby target must be another voting Hub member.",
                ));
            };
            check_machine_eligibility(snapshot, &member.machine)?;
            member
        } else {
            let mut standbys: Vec<&MemberStatus> = voters
                .iter()
                .copied()
                .filter(|m| {
                    m.node_id != status.node_id
                        && check_machine_eligibility(snapshot, &m.machine).is_ok()
                })
                .collect();
            // Prefer a voter that is already caught up so leader transfer can happen immediately.
            standbys.sort_by_key(|m| m.caught_up != Some(true));
            standbys.into_iter().next().ok_or_else(|| {
                HubOpError::new(
                    HubOpErrorKind::FailedPrecondition,
                    "no_online_standby_voter",
                    "No other healthy online voter is available to take over as Hub.",
                )
            })?
        };

        let previous_home = status.home.clone();
        let (_, resp) = node
            .propose_or_forward(Command::SetHome {
                machine: target_member.machine.clone(),
            })
            .await
            .map_err(map_propose_err)?;
        check_set_home_response(resp)?;

        *self.fleet_home.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(target_member.machine.clone());

        let (leader_transfer_requested, handover_pending) =
            maybe_transfer_leader(&node, status.node_id, true, target_member).await;

        Ok(HubMutationOutcome {
            home_node_id: target_member.machine.clone(),
            previous_home_node_id: previous_home,
            already_home: false,
            leader_transfer_requested,
            handover_pending,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use goat2_contracts::{
        FleetMachine, FleetSnapshot, HostAdmission, HostDiskPressure, HostPressure,
        HostPressureLevel, HostSample, MachineRef, MachineState, MachineStatus,
    };

    use super::*;
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};

    fn machine(
        node_id: &str,
        state: MachineState,
        enabled: Option<bool>,
        disk: HostPressureLevel,
    ) -> FleetMachine {
        let ts = "2026-12-10T00:00:00Z".to_owned();
        FleetMachine {
            status: MachineStatus {
                machine: MachineRef {
                    node_id: node_id.to_owned(),
                    name: format!("Machine {node_id}"),
                },
                state,
                link: None,
                enabled,
                hidden: None,
                path: None,
                direct_route: None,
                last_seen_at: None,
                version: Some("2.0.0".to_owned()),
            },
            sample: Some(HostSample {
                cpu_percent: 12,
                memory_used_bytes: 4 * 1024 * 1024 * 1024,
                memory_total_bytes: 32 * 1024 * 1024 * 1024,
                load_per_core: Some(0.2),
                disk: HostDiskPressure {
                    level: disk,
                    since: ts.clone(),
                    available_bytes: 100 * 1024 * 1024 * 1024,
                    total_bytes: 500 * 1024 * 1024 * 1024,
                },
                max_threads: Some(8),
                heavy_slots: 0,
                pressure: HostPressure {
                    level: HostPressureLevel::Ok,
                    hard_hold: None,
                    since: ts,
                    reasons: vec![],
                    load_per_core: Some(0.2),
                    event_loop_delay_ms: None,
                },
                admission: HostAdmission {
                    running: 0,
                    waiting: 0,
                    waiting_thread_ids: vec![],
                    max_runs: Some(8),
                },
                folders_not_responding: vec![],
            }),
            work: None,
            live_heads: None,
            cached: None,
        }
    }

    fn snap(machines: Vec<FleetMachine>) -> FleetSnapshot {
        FleetSnapshot {
            machines,
            alerts: vec![],
            relay: None,
            control_plane: None,
            home: None,
        }
    }

    #[test]
    fn eligibility_refuses_offline_switched_off_outdated_and_critical_disk() {
        let s = snap(vec![
            machine(
                "m-ok",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Ok,
            ),
            machine(
                "m-off",
                MachineState::Offline,
                Some(true),
                HostPressureLevel::Ok,
            ),
            machine(
                "m-sw",
                MachineState::Online,
                Some(false),
                HostPressureLevel::Ok,
            ),
            machine(
                "m-old",
                MachineState::UpdateNeeded,
                Some(true),
                HostPressureLevel::Ok,
            ),
            machine(
                "m-disk",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Critical,
            ),
        ]);
        assert!(check_machine_eligibility(&s, "m-ok").is_ok());
        assert_eq!(
            check_machine_eligibility(&s, "m-off").unwrap_err().reason,
            "machine_offline"
        );
        assert_eq!(
            check_machine_eligibility(&s, "m-sw").unwrap_err().reason,
            "machine_switched_off"
        );
        assert_eq!(
            check_machine_eligibility(&s, "m-old").unwrap_err().reason,
            "outdated_version"
        );
        assert_eq!(
            check_machine_eligibility(&s, "m-disk").unwrap_err().reason,
            "low_disk"
        );
        assert_eq!(
            check_machine_eligibility(&s, "missing").unwrap_err().reason,
            "machine_not_found"
        );
    }

    #[tokio::test]
    async fn disabled_control_plane_refuses_set_hub_honestly() {
        let cp = ControlPlaneHandle::disabled();
        let s = snap(vec![machine(
            "m1",
            MachineState::Online,
            Some(true),
            HostPressureLevel::Ok,
        )]);
        let err = cp
            .set_hub_home(
                &s,
                SetHubRequest {
                    node_id: "m1".into(),
                    confirm_switch: false,
                    confirm_takeover: false,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err.reason, "control_plane_disabled");
    }

    #[tokio::test]
    async fn standalone_leader_sets_self_without_handover_pending_and_refuses_solo_step_down() {
        let dir = tempfile::tempdir().unwrap();
        let cp = ControlPlaneHandle::start(ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "m1".into(),
        ))
        .await
        .unwrap();
        cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

        let s = snap(vec![
            machine(
                "m1",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Ok,
            ),
            machine(
                "m2",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Ok,
            ),
        ]);

        // Non-voter target is refused.
        let non_voter_err = cp
            .set_hub_home(
                &s,
                SetHubRequest {
                    node_id: "m2".into(),
                    confirm_switch: false,
                    confirm_takeover: false,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(non_voter_err.reason, "not_a_voter");

        // First legal SetHome on leader self succeeds with leaderTransferRequested=false, handoverPending=false.
        let out = cp
            .set_hub_home(
                &s,
                SetHubRequest {
                    node_id: "m1".into(),
                    confirm_switch: false,
                    confirm_takeover: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(out.home_node_id, "m1");
        assert!(!out.already_home);
        assert!(!out.leader_transfer_requested);
        assert!(!out.handover_pending);

        // Idempotent second SetHome reports already_home = true, handover_pending = false.
        let again = cp
            .set_hub_home(
                &s,
                SetHubRequest {
                    node_id: "m1".into(),
                    confirm_switch: false,
                    confirm_takeover: false,
                },
            )
            .await
            .unwrap();
        assert!(again.already_home);
        assert!(!again.handover_pending);

        // Step-down refuses on a 1-voter cluster.
        let step_err = cp
            .step_down_hub_home(&s, StepDownHubRequest::default())
            .await
            .unwrap_err();
        assert_eq!(step_err.reason, "cannot_step_down_solo");

        cp.shutdown().await;
    }

    #[tokio::test]
    async fn three_voter_cluster_enforces_switch_takeover_confirmation_and_step_down() {
        use crate::control_plane::test_cluster::{InProcClusterRouter, InProcDialer, fast_timings};
        use crate::control_plane::{ClusterPeerConfig, VoterPath};
        use std::sync::Arc;

        const PEN: [&str; 3] = [
            "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "bbbbbbbbbbbbbbbbbbbbbbbbbb",
            "cccccccccccccccccccccccccc",
        ];
        let router = Arc::new(InProcClusterRouter::default());
        let dirs: Vec<_> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let mut nodes = Vec::new();
        for id in 1u64..=3 {
            let peers = (1u64..=3)
                .map(|p| {
                    ClusterPeerConfig::new(p, format!("m{p}"))
                        .with_pen_node_id(PEN[p as usize - 1])
                        .with_path(VoterPath::Direct)
                })
                .collect();
            let mut cfg = ControlPlaneConfig::cluster_member(
                dirs[id as usize - 1].path().to_path_buf(),
                format!("m{id}"),
                id,
                "cluster-hub-ops",
                false,
            )
            .with_peers(peers)
            .with_bootstrap_initial_voters(id == 1);
            cfg.timings = fast_timings();
            let cp = ControlPlaneHandle::start_with_dialer(
                cfg,
                Arc::new(InProcDialer {
                    caller_pen_node_id: PEN[id as usize - 1].into(),
                    router: router.clone(),
                }),
            )
            .await
            .unwrap();
            router.register(id, cp.clone());
            nodes.push(cp);
        }

        let leader_id = nodes[0]
            .wait_for_leader(Duration::from_secs(10))
            .await
            .unwrap();
        let leader = nodes[leader_id as usize - 1].clone();
        let follower = nodes[(leader_id as usize) % 3].clone();

        // Wait until the new leader has heard from a quorum of followers (first heartbeat ack).
        let quorum_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if leader
                .status()
                .await
                .is_some_and(|s| matches!(s.writes, Writes::Open))
            {
                break;
            }
            // discipline-allow: test-wall-clock bounded poll on Raft heartbeat convergence
            assert!(
                tokio::time::Instant::now() < quorum_deadline,
                "leader never confirmed quorum"
            );
            // discipline-allow: test-fixed-sleep poll interval between condition checks
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let all_online = snap(vec![
            machine(
                "m1",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Ok,
            ),
            machine(
                "m2",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Ok,
            ),
            machine(
                "m3",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Ok,
            ),
        ]);

        // Initial SetHome to m1 requires no confirmation.
        let first = leader
            .set_hub_home(
                &all_online,
                SetHubRequest {
                    node_id: "m1".into(),
                    confirm_switch: false,
                    confirm_takeover: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(first.home_node_id, "m1");

        // Switching from online m1 to m2 without confirm_switch is refused.
        let need_switch = leader
            .set_hub_home(
                &all_online,
                SetHubRequest {
                    node_id: "m2".into(),
                    confirm_switch: false,
                    confirm_takeover: false,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(need_switch.reason, "confirm_switch_required");

        // Wait for follower to apply SetHome(m1) so its confirmation guard sees previous home m1.
        let repl_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if follower
                .status()
                .await
                .is_some_and(|s| s.home.as_deref() == Some("m1"))
            {
                break;
            }
            // discipline-allow: test-wall-clock bounded poll on Raft follower replication
            assert!(
                tokio::time::Instant::now() < repl_deadline,
                "follower never applied m1"
            );
            // discipline-allow: test-fixed-sleep poll interval between condition checks
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // Switching via a FOLLOWER forwards cleanly without calling transfer_leader.
        let switched = follower
            .set_hub_home(
                &all_online,
                SetHubRequest {
                    node_id: "m2".into(),
                    confirm_switch: true,
                    confirm_takeover: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(switched.home_node_id, "m2");
        assert_eq!(switched.previous_home_node_id.as_deref(), Some("m1"));
        assert!(!switched.leader_transfer_requested);

        // Wait for leader to apply m2 before offline takeover check.
        let repl_m2 = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if leader
                .status()
                .await
                .is_some_and(|s| s.home.as_deref() == Some("m2"))
            {
                break;
            }
            // discipline-allow: test-wall-clock bounded poll on Raft leader apply
            assert!(
                tokio::time::Instant::now() < repl_m2,
                "leader never applied m2"
            );
            // discipline-allow: test-fixed-sleep poll interval between condition checks
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // Follower step-down is refused with not_current_leader.
        let follower_step_err = follower
            .step_down_hub_home(&all_online, StepDownHubRequest::default())
            .await
            .unwrap_err();
        assert_eq!(follower_step_err.reason, "not_current_leader");

        // When current Home m2 is offline in fleet snapshot, takeover without confirm_takeover is refused.
        let m2_offline = snap(vec![
            machine(
                "m1",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Ok,
            ),
            machine(
                "m2",
                MachineState::Offline,
                Some(true),
                HostPressureLevel::Ok,
            ),
            machine(
                "m3",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Ok,
            ),
        ]);
        let need_takeover = leader
            .set_hub_home(
                &m2_offline,
                SetHubRequest {
                    node_id: "m3".into(),
                    confirm_switch: true,
                    confirm_takeover: false,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(need_takeover.reason, "confirm_takeover_required");

        // Stepping down on a leader that is not the current Home (m2 is Home, offline) is refused.
        if leader
            .status()
            .await
            .is_some_and(|st| st.leader.as_deref() != Some("m2"))
        {
            let not_home_err = leader
                .step_down_hub_home(&m2_offline, StepDownHubRequest::default())
                .await
                .unwrap_err();
            assert_eq!(not_home_err.reason, "not_current_home");
        }

        // With confirm_takeover = true, takeover commits on live quorum.
        let taken = leader
            .set_hub_home(
                &m2_offline,
                SetHubRequest {
                    node_id: "m3".into(),
                    confirm_switch: false,
                    confirm_takeover: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(taken.home_node_id, "m3");

        // Wait for leadership transfer to land on m3 (if requested) and confirm Writes::Open before step-down.
        let settle_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let cur_leader = loop {
            let mut found = None;
            for node in &nodes {
                if let Some(st) = node.status().await
                    && matches!(st.writes, Writes::Open)
                    && st
                        .members
                        .iter()
                        .any(|m| m.node_id == st.node_id && m.leading)
                    && st.home.as_deref() == Some("m3")
                    && (!taken.leader_transfer_requested || st.leader.as_deref() == Some("m3"))
                {
                    found = Some(node.clone());
                    break;
                }
            }
            if let Some(l) = found {
                break l;
            }
            // discipline-allow: test-wall-clock bounded poll on Raft leadership transfer settle
            assert!(
                tokio::time::Instant::now() < settle_deadline,
                "cluster did not settle after takeover"
            );
            // discipline-allow: test-fixed-sleep poll interval between condition checks
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        // Stepping down when the current Hub is switched off in the fleet snapshot is refused.
        let m3_switched_off = snap(vec![
            machine(
                "m1",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Ok,
            ),
            machine(
                "m2",
                MachineState::Online,
                Some(true),
                HostPressureLevel::Ok,
            ),
            machine(
                "m3",
                MachineState::Online,
                Some(false),
                HostPressureLevel::Ok,
            ),
        ]);
        let switched_off_step_err = cur_leader
            .step_down_hub_home(&m3_switched_off, StepDownHubRequest::default())
            .await
            .unwrap_err();
        assert_eq!(switched_off_step_err.reason, "hub_not_online");

        let stepped = cur_leader
            .step_down_hub_home(&all_online, StepDownHubRequest::default())
            .await
            .unwrap();
        assert!(!stepped.already_home);

        for cp in nodes {
            cp.shutdown().await;
        }
    }

    #[test]
    fn maps_inactive_states_and_rejects_state_full_response() {
        assert_eq!(
            map_active_node_err(ControlPlaneError::Inactive("disabled")).reason,
            "control_plane_disabled"
        );
        assert_eq!(
            map_active_node_err(ControlPlaneError::Inactive("stopped")).reason,
            "control_plane_stopped"
        );
        assert_eq!(
            map_active_node_err(ControlPlaneError::Inactive("failed")).reason,
            "control_plane_failed"
        );
        assert!(check_set_home_response(Response::HomeSet).is_ok());
        assert_eq!(
            check_set_home_response(Response::StateFull {
                max_bytes: 1024,
                estimated_bytes: 2048,
            })
            .unwrap_err()
            .reason,
            "control_plane_state_full"
        );
    }
}
