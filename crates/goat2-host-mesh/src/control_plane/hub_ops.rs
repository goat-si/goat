//! Hub/Home promotion and step-down operations on an active [`ControlPlaneHandle`].
//!
//! Enforces Raft voter membership, odd voter counts, witness refusal, fleet health facts
//! (online, enabled, version, disk/host pressure), explicit confirmation gates for switching
//! or offline takeover, and safe caught-up leadership transfer.

use goat2_contracts::{FleetSnapshot, HostPressureLevel, MachineState};
use goat2_control::node::ProposeError;
use goat2_control::status::{MemberRole, MemberStatus, PauseReason, Writes};
use goat2_control::{Command, ControlNode, Response};
use serde::{Deserialize, Serialize};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    pub fn new(kind: HubOpErrorKind, reason: &'static str, message: impl Into<String>) -> Self {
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

pub(super) fn map_active_node_err(err: ControlPlaneError) -> HubOpError {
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

pub(super) fn map_writes_paused(reason: PauseReason) -> HubOpError {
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

pub(super) fn map_propose_err(err: ProposeError) -> HubOpError {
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

/// Machines that hold a verified copy of the bots' current revision, sorted.
pub fn standby_copies(node: &ControlNode) -> Vec<String> {
    let copies = node.try_read(|state| {
        let receipts = &state.hub.as_ref()?.clean.as_ref()?.receipts;
        Some(
            receipts
                .iter()
                .map(|r| r.replica.clone())
                .collect::<std::collections::BTreeSet<_>>(),
        )
    });
    copies
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .take(64)
        .collect()
}

/// Machines the bots' home can move to now, sorted, at most 64. While the home is online it copies
/// its bots to the target as part of the move, so no earlier copy is needed. An offline home can
/// only be taken over by a voter that holds its current verified copy.
pub fn switch_targets(node: &ControlNode, snapshot: &FleetSnapshot) -> Vec<String> {
    let metrics = node.metrics_view();
    if metrics.leader.is_none() || (metrics.leading && !metrics.quorum_fresh) {
        return Vec::new();
    }
    let ids = node.try_read(|state| {
        let hub = state.hub.as_ref()?;
        if !hub.ready() || hub.grant.is_some() {
            return None;
        }
        let eligible =
            |id: &str| id != hub.owner && check_machine_eligibility(snapshot, id).is_ok();
        if is_machine_online(snapshot, &hub.owner) {
            let member = |id: &str| {
                !state.pool_is_worker(id)
                    && hub.reservations.get(id).is_some_and(|node| {
                        state.entry_format_of(*node) >= goat2_control::state::HUB_ENTRY_VERSION
                    })
            };
            return Some(
                metrics
                    .voters
                    .iter()
                    .chain(&metrics.learners)
                    .filter(|id| eligible(id) && member(id) && is_machine_online(snapshot, id))
                    .cloned()
                    .collect::<std::collections::BTreeSet<_>>(),
            );
        }
        if hub.dirty.is_some() || metrics.voters.len() < 3 {
            return None;
        }
        Some(
            hub.clean
                .as_ref()?
                .receipts
                .iter()
                .filter(|r| {
                    r.generation == hub.generation
                        && r.revision == hub.revision
                        && r.roster_revision == hub.roster_revision
                        && metrics.voters.contains(&r.replica)
                        && eligible(&r.replica)
                })
                .map(|r| r.replica.clone())
                .collect(),
        )
    });
    ids.flatten()
        .unwrap_or_default()
        .into_iter()
        .take(64)
        .collect()
}

#[cfg(test)]
#[path = "hub_ops_tests.rs"]
mod tests;
