//! Raft voter membership policy and explicit demote/promote operations (#6394).
//!
//! Enforces:
//! - Automatic voter enrollment only considers machines proven `always_on` (never `sleeps`,
//!   `learning`, or unknown availability).
//! - Explicit voter changes (demote to standby, promote back, or swap) always keep an odd
//!   voter count (1, 3, or 5), keep the active Hub/Home machine voting, require quorum, and
//!   refuse promoting or shrinking onto offline/unhealthy/lagging machines.

use std::collections::{BTreeMap, BTreeSet};

use goat2_contracts::{FleetSnapshot, HostAvailability};
use goat2_control::NodeId;
use goat2_control::status::{ControlStatus, MemberStatus, PauseReason, Writes};
use serde::{Deserialize, Serialize};

use super::handle::{ControlPlaneError, ControlPlaneHandle};
use super::hub_ops::{
    HubOpError, HubOpErrorKind, check_machine_eligibility, map_active_node_err, map_propose_err,
    map_writes_paused,
};

/// Request to set the exact Raft voter set (`1`, `3`, or `5` machines).
/// Members omitted from `voter_node_ids` become non-voting standby learners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetVotersRequest {
    pub voter_node_ids: Vec<String>,
    pub confirm_shrink: bool,
}

/// Outcome of a committed Raft voter membership change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoterMutationOutcome {
    pub voter_node_ids: Vec<String>,
    pub learner_node_ids: Vec<String>,
    pub previous_voter_node_ids: Vec<String>,
    pub changed: bool,
}

/// Validated target voter set ready for manual or automatic Raft membership execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedVoters {
    pub target_node_ids: BTreeSet<NodeId>,
    pub target_machine_ids: Vec<String>,
    pub previous_voter_ids: Vec<String>,
    pub demoted_machine_ids: BTreeSet<String>,
    pub promoted_machine_ids: BTreeSet<String>,
    pub is_shrink: bool,
}

/// Returns `true` only when `node_id` is online, healthy, enabled, and proven `always_on`
/// over the availability window (never `sleeps`, `learning`, or unreported).
pub fn is_auto_voter_eligible(snapshot: &FleetSnapshot, node_id: &str) -> bool {
    if check_machine_eligibility(snapshot, node_id).is_err() {
        return false;
    }
    snapshot
        .machines
        .iter()
        .find(|m| m.status.machine.node_id == node_id)
        .and_then(|m| m.sample.as_ref())
        .and_then(|s| s.availability.as_ref())
        .is_some_and(|a| *a == HostAvailability::AlwaysOn)
}

/// Maps paused write state into a voter-change error with actionable recovery guidance.
pub fn map_voter_writes_paused(reason: PauseReason) -> HubOpError {
    match reason {
        PauseReason::TooFewAnswering => HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "quorum_lost",
            "Too few Hub voters are answering. Wake at least one sleeping voter so quorum resumes, then demote sleep-prone voters to standby.",
        ),
        other => map_writes_paused(other),
    }
}

/// Validates an explicit voter set change against live control status and fleet health.
pub fn validate_voter_target(
    status: &ControlStatus,
    snapshot: &FleetSnapshot,
    req: &SetVotersRequest,
) -> Result<ValidatedVoters, HubOpError> {
    if let Writes::Paused { reason } = status.writes {
        return Err(map_voter_writes_paused(reason));
    }

    let mut target_machines = BTreeSet::new();
    for raw in &req.voter_node_ids {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return Err(HubOpError::new(
                HubOpErrorKind::InvalidRequest,
                "invalid_node_id",
                "Each voter nodeId must be a non-empty machine ID.",
            ));
        }
        if !target_machines.insert(trimmed.to_owned()) {
            return Err(HubOpError::new(
                HubOpErrorKind::InvalidRequest,
                "duplicate_voter",
                format!("Duplicate voter machine ID: {trimmed}."),
            ));
        }
    }

    if !matches!(target_machines.len(), 1 | 3 | 5) {
        return Err(HubOpError::new(
            HubOpErrorKind::InvalidRequest,
            "invalid_voter_count",
            format!(
                "Hub quorum requires an odd number of voters (1, 3, or 5); got {}.",
                target_machines.len()
            ),
        ));
    }

    let members_by_machine: BTreeMap<&str, &MemberStatus> = status
        .members
        .iter()
        .map(|m| (m.machine.as_str(), m))
        .collect();

    let mut target_node_ids = BTreeSet::new();
    for machine_id in &target_machines {
        let Some(member) = members_by_machine.get(machine_id.as_str()) else {
            return Err(HubOpError::new(
                HubOpErrorKind::NotFound,
                "not_a_member",
                format!("Machine {machine_id} is not a member of the Hub control record."),
            ));
        };
        target_node_ids.insert(member.node_id);
    }

    if let Some(home) = status.home.as_deref()
        && !target_machines.contains(home)
    {
        return Err(HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "cannot_demote_home",
            format!(
                "Cannot demote the active Hub machine ({home}). Switch Hub to another machine first."
            ),
        ));
    }

    let current_voters: BTreeSet<String> = status
        .members
        .iter()
        .filter(|m| m.voter)
        .map(|m| m.machine.clone())
        .collect();

    let demoted_machine_ids: BTreeSet<String> = current_voters
        .difference(&target_machines)
        .cloned()
        .collect();
    let promoted_machine_ids: BTreeSet<String> = target_machines
        .difference(&current_voters)
        .cloned()
        .collect();
    let is_shrink = target_machines.len() < current_voters.len();

    if is_shrink && !req.confirm_shrink {
        return Err(HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "confirm_shrink_required",
            format!(
                "Confirm reducing Hub voters from {} to {} (demoting {} to standby).",
                current_voters.len(),
                target_machines.len(),
                demoted_machine_ids.len()
            ),
        ));
    }

    let this_is_leader = status
        .members
        .iter()
        .any(|m| m.node_id == status.node_id && m.leading);

    if target_machines != current_voters {
        for machine_id in &target_machines {
            check_machine_eligibility(snapshot, machine_id)?;
            if this_is_leader
                && let Some(member) = members_by_machine.get(machine_id.as_str())
                && member.node_id != status.node_id
                && member.caught_up != Some(true)
            {
                return Err(HubOpError::new(
                    HubOpErrorKind::FailedPrecondition,
                    "voter_not_caught_up",
                    format!(
                        "Machine {machine_id} is not caught up with the Hub log yet. Wait a moment and retry."
                    ),
                ));
            }
        }
    }

    Ok(ValidatedVoters {
        target_node_ids,
        target_machine_ids: target_machines.into_iter().collect(),
        previous_voter_ids: current_voters.into_iter().collect(),
        demoted_machine_ids,
        promoted_machine_ids,
        is_shrink,
    })
}

impl ControlPlaneHandle {
    /// Changes the Raft voter set on a manual (non-automatic) control plane.
    /// Automatic fleets route through `auto_hub::voters::set_voters` so durable joint acks and
    /// standby-pin state stay consistent across restarts.
    pub async fn set_hub_voters(
        &self,
        snapshot: &FleetSnapshot,
        req: SetVotersRequest,
    ) -> Result<VoterMutationOutcome, HubOpError> {
        if self.is_auto() {
            return Err(HubOpError::new(
                HubOpErrorKind::FailedPrecondition,
                "auto_fleet_requires_coordinator",
                "Automatic Hub voter changes must run through the Hub coordinator.",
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

        let validated = validate_voter_target(&status, snapshot, &req)?;

        let this_is_leader = status
            .members
            .iter()
            .any(|m| m.node_id == status.node_id && m.leading);
        if !this_is_leader {
            return Err(HubOpError::new(
                HubOpErrorKind::FailedPrecondition,
                "not_current_leader",
                "Run voter changes on the active Hub leader.",
            ));
        }

        let changed = validated.target_machine_ids != validated.previous_voter_ids;
        if changed {
            self.set_voters(validated.target_node_ids)
                .await
                .map_err(|err| match err {
                    ControlPlaneError::Propose(propose) => map_propose_err(propose),
                    other => map_active_node_err(other),
                })?;
        }

        let updated = node.status().await;
        let (voter_node_ids, learner_node_ids) = match updated {
            Some(st) => {
                let mut voters: Vec<String> = st
                    .members
                    .iter()
                    .filter(|m| m.voter)
                    .map(|m| m.machine.clone())
                    .collect();
                let mut learners: Vec<String> = st
                    .members
                    .iter()
                    .filter(|m| !m.voter)
                    .map(|m| m.machine.clone())
                    .collect();
                voters.sort();
                learners.sort();
                (voters, learners)
            }
            None => (validated.target_machine_ids.clone(), Vec::new()),
        };

        Ok(VoterMutationOutcome {
            voter_node_ids,
            learner_node_ids,
            previous_voter_node_ids: validated.previous_voter_ids,
            changed,
        })
    }
}

/// Maps a wire reason string from forwarded voter mutations back to a static reason token.
pub fn static_voter_error_reason(reason: &str) -> &'static str {
    match reason {
        "invalid_node_id" => "invalid_node_id",
        "duplicate_voter" => "duplicate_voter",
        "invalid_voter_count" => "invalid_voter_count",
        "not_a_member" => "not_a_member",
        "cannot_demote_home" => "cannot_demote_home",
        "confirm_shrink_required" => "confirm_shrink_required",
        "quorum_lost" => "quorum_lost",
        "control_plane_superseded" => "control_plane_superseded",
        "control_plane_disabled" => "control_plane_disabled",
        "control_plane_stopped" => "control_plane_stopped",
        "control_plane_failed" => "control_plane_failed",
        "control_plane_unavailable" => "control_plane_unavailable",
        "machine_not_found" => "machine_not_found",
        "machine_switched_off" => "machine_switched_off",
        "outdated_version" => "outdated_version",
        "machine_offline" => "machine_offline",
        "low_disk" => "low_disk",
        "voter_not_caught_up" => "voter_not_caught_up",
        "worker_ineligible" => "worker_ineligible",
        "voter_not_ready" => "voter_not_ready",
        "hub_not_ready" => "hub_not_ready",
        "hub_transfer_in_progress" => "hub_transfer_in_progress",
        "hub_transition_in_progress" => "hub_transition_in_progress",
        "fleet_unavailable" => "fleet_unavailable",
        "voter_change_refused" => "voter_change_refused",
        "voter_ack_failed" => "voter_ack_failed",
        "voter_policy_conflict" => "voter_policy_conflict",
        "voter_policy_update_failed" => "voter_policy_update_failed",
        "voter_policy_encode_failed" => "voter_policy_encode_failed",
        "no_leader" => "no_leader",
        "not_current_leader" => "not_current_leader",
        "mesh_unavailable" => "mesh_unavailable",
        _ => "voter_change_failed",
    }
}

#[cfg(test)]
#[path = "voter_ops_tests.rs"]
mod tests;
