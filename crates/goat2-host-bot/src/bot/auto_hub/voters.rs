//! Automatic voter eligibility and explicit voter demote/promote orchestration (#6394).
//!
//! - Automatic promotion (`promote`) only enrolls caught-up, non-worker learners that are proven
//!   `always_on` (`HostAvailability::AlwaysOn`) and not explicitly demoted to standby.
//! - Explicit voter changes (`set_voters`) enforce odd quorum (1, 3, or 5), keep the active Hub
//!   owner voting, record standby pins in replicated desired state (`control/voter-standby`), and
//!   run durable joint acknowledgments before committing the uniform membership.

use std::collections::{BTreeMap, BTreeSet};

use crate::api::WsHost as _;
use crate::bot::HostBots as _;
use crate::control_plane::voter_ops::{
    is_auto_voter_eligible, map_voter_writes_paused, static_voter_error_reason,
    validate_voter_target,
};
use crate::control_plane::{HubOpError, HubOpErrorKind, SetVotersRequest, VoterMutationOutcome};
use crate::core::Host;
use goat2_control::status::Writes;
use goat2_control::{
    Command, ControlNode, Response, VOTER_STANDBY_KEY, encode_voter_standby_machines,
    state::HubState, voter_standby_machines,
};
use serde::{Deserialize, Serialize};

use super::{Mesh, Request, Result, enabled, node, state};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum SetVotersReply {
    Ok {
        outcome: VoterMutationOutcome,
    },
    Err {
        kind: HubOpErrorKind,
        reason: String,
        message: String,
    },
}

fn local_me(host: &Host) -> Result<String> {
    #[cfg(test)]
    if let Some(test) = host.bot_services().auto_hub.test_mesh.get() {
        return Ok(test.me.clone());
    }
    host.this_machine()
        .map(|m| m.node_id)
        .ok_or_else(|| "device identity not ready".into())
}

fn is_transient_joint_ack_lag(err: &str) -> bool {
    err.contains("leadership or membership not confirmed")
        || err.contains("joint entry not applied")
        || err.contains("joint log not durable")
        || err.contains("unexpected joint challenge")
        || err.contains("joint configuration changed during snapshot")
}

pub(super) async fn finish_voters(
    host: &Host,
    n: &ControlNode,
    requests: BTreeMap<String, String>,
) -> Result<()> {
    let me = local_me(host)?;
    let has_remote = requests.keys().any(|device| device != &me);
    let mesh = if has_remote {
        Some(Mesh::current(host)?)
    } else {
        None
    };
    let mut receipts = BTreeMap::new();
    for (device, challenge) in requests {
        let mut attempt = 0u32;
        let reply = loop {
            let res = if device == me {
                n.auto_ack_voters(&me, &challenge)
                    .await
                    .map_err(|e| e.to_string())
            } else {
                let Some(m) = &mesh else {
                    return Err("Hub mesh unavailable".into());
                };
                m.ask(
                    host,
                    &device,
                    Request::Joint {
                        cluster: n.lineage().id.clone(),
                        challenge: challenge.clone(),
                    },
                )
                .await
            };
            match res {
                Ok(reply) => break reply,
                Err(err) if attempt < 30 && is_transient_joint_ack_lag(&err) => {
                    attempt += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                Err(err) => return Err(err),
            }
        };
        receipts.insert(device, reply);
    }
    if let Some(m) = &mesh {
        let current = Mesh::current(host)?;
        if receipts
            .keys()
            .any(|id| id != &me && current.peers.get(id) != m.peers.get(id))
        {
            return Err("Hub voter binding changed".into());
        }
    }
    // Reconcile standby pins idempotently while this node still leads joint consensus (even if
    // it is demoting itself in the final uniform step) and across auto_resume_voters() recovery.
    if let Some((demoted, promoted)) = n
        .auto_pending_voter_standby_delta()
        .await
        .map_err(|e| e.to_string())?
    {
        update_standby_pins(n, &demoted, &promoted)
            .await
            .map_err(|e| e.message)?;
    }
    n.auto_finish_voters(receipts)
        .await
        .map_err(|e| e.to_string())
}

pub(super) async fn replace_voter(host: &Host, target: &str) -> Result<()> {
    let n = node(host)?;
    super::leader(&n)?;
    let hub = state(host).await?;
    if hub.transfer.as_ref().is_none_or(|t| t.target != target) {
        return Err("no pending promotion".into());
    }
    let mut voters = host.control_plane().voter_node_ids();
    let id = *hub.reservations.get(target).ok_or("unknown target voter")?;
    if voters.contains(&id) {
        return Ok(());
    }
    let old = hub
        .reservations
        .get(&hub.owner)
        .filter(|id| voters.contains(id))
        .copied()
        .or_else(|| voters.last().copied())
        .ok_or("no existing voter")?;
    voters.remove(&old);
    voters.insert(id);
    if let Some(requests) = n
        .auto_begin_voters(voters)
        .await
        .map_err(|e| e.to_string())?
    {
        finish_voters(host, &n, requests).await?;
    }
    Ok(())
}

pub(super) fn fleet_snapshot(host: &Host) -> Option<goat2_contracts::FleetSnapshot> {
    #[cfg(test)]
    if let Some(snap) = host
        .bot_services()
        .auto_hub
        .test_fleet
        .lock()
        .ok()
        .and_then(|g| g.clone())
    {
        return Some(snap);
    }
    host.fleet().and_then(std::result::Result::ok)
}

/// Promotes 2 caught-up, always-on learners into Raft voters (`1 -> 3` or `3 -> 5`).
/// Never promotes `sleeps`, `learning`, unreported-availability, worker, or standby-pinned peers.
pub(super) async fn promote(host: &Host, n: &ControlNode, hub: &HubState) -> Result<()> {
    let Some(status) = n.status().await else {
        return Ok(());
    };
    let mut voters: BTreeSet<_> = status
        .members
        .iter()
        .filter(|m| m.voter)
        .map(|m| m.node_id)
        .collect();
    if !matches!(voters.len(), 1 | 3) {
        return Ok(());
    }
    let Some(snapshot) = fleet_snapshot(host) else {
        return Ok(());
    };
    let standby_pins = n.read(voter_standby_machines).await;
    let eligible: Vec<_> = status
        .members
        .iter()
        .filter(|m| {
            !m.voter
                && m.caught_up == Some(true)
                && hub.reservations.get(&m.machine) == Some(&m.node_id)
                && !standby_pins.contains(&m.machine)
                && is_auto_voter_eligible(&snapshot, &m.machine)
                && n.try_read(|s| {
                    s.entry_format_of(m.node_id) >= 4 && !s.pool_is_worker(&m.machine)
                }) == Some(true)
        })
        .map(|m| m.node_id)
        .take(2)
        .collect();
    if eligible.len() != 2 {
        return Ok(());
    }
    voters.extend(eligible);
    if let Some(requests) = n
        .auto_begin_voters(voters)
        .await
        .map_err(|e| e.to_string())?
    {
        finish_voters(host, n, requests).await?;
    }
    Ok(())
}

async fn update_standby_pins(
    n: &ControlNode,
    demoted: &BTreeSet<String>,
    promoted: &BTreeSet<String>,
) -> std::result::Result<(), HubOpError> {
    if demoted.is_empty() && promoted.is_empty() {
        return Ok(());
    }
    for _ in 0..3 {
        let (current, expected) = n
            .read(|s| {
                (
                    voter_standby_machines(s),
                    s.desired.get(VOTER_STANDBY_KEY).map(|d| d.generation),
                )
            })
            .await;
        let mut next = current.clone();
        for id in demoted {
            next.insert(id.clone());
        }
        for id in promoted {
            next.remove(id);
        }
        if next == current {
            return Ok(());
        }
        let spec_json = encode_voter_standby_machines(&next).map_err(|e| {
            HubOpError::new(
                HubOpErrorKind::Unavailable,
                "voter_policy_encode_failed",
                e.to_string(),
            )
        })?;
        let (_, resp) = n
            .propose(Command::DesiredSet {
                key: VOTER_STANDBY_KEY.into(),
                spec_json,
                expected,
            })
            .await
            .map_err(|e| {
                HubOpError::new(
                    HubOpErrorKind::Unavailable,
                    "voter_policy_update_failed",
                    format!("Could not persist voter standby policy: {e}"),
                )
            })?;
        match resp {
            Response::Desired { .. } => return Ok(()),
            Response::DesiredConflict { .. } => continue,
            _ => {
                return Err(HubOpError::new(
                    HubOpErrorKind::Unavailable,
                    "voter_policy_update_failed",
                    "Unexpected response updating voter standby policy.",
                ));
            }
        }
    }
    Err(HubOpError::new(
        HubOpErrorKind::Unavailable,
        "voter_policy_conflict",
        "Voter standby policy changed concurrently. Retry.",
    ))
}

pub(super) async fn set_voters_local(
    host: &Host,
    req: SetVotersRequest,
) -> std::result::Result<VoterMutationOutcome, HubOpError> {
    let _lock = host
        .bot_services()
        .auto_hub
        .transitions
        .try_lock()
        .map_err(|_| {
            HubOpError::new(
                HubOpErrorKind::FailedPrecondition,
                "hub_transition_in_progress",
                "Hub reconciliation is in progress. Retry in a moment.",
            )
        })?;
    let snapshot = fleet_snapshot(host).ok_or_else(|| {
        HubOpError::new(
            HubOpErrorKind::Unavailable,
            "fleet_unavailable",
            "Fleet snapshot is currently unavailable.",
        )
    })?;
    let n = node(host).map_err(|msg| {
        HubOpError::new(
            HubOpErrorKind::Unavailable,
            "control_plane_unavailable",
            msg,
        )
    })?;
    let status = n.status().await.ok_or_else(|| {
        HubOpError::new(
            HubOpErrorKind::Unavailable,
            "control_plane_unavailable",
            "Control record status is unavailable.",
        )
    })?;
    let validated = validate_voter_target(&status, &snapshot, &req)?;
    let hub = state(host)
        .await
        .map_err(|msg| HubOpError::new(HubOpErrorKind::FailedPrecondition, "hub_not_ready", msg))?;
    if !hub.ready() || hub.transfer.is_some() {
        return Err(HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "hub_transfer_in_progress",
            "Wait for the active Hub transfer to finish before changing voters.",
        ));
    }
    if !validated
        .target_machine_ids
        .iter()
        .any(|id| id == &hub.owner)
    {
        return Err(HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "cannot_demote_home",
            format!(
                "Cannot demote the active Hub machine ({}). Switch Hub to another machine first.",
                hub.owner
            ),
        ));
    }
    let checked = n
        .read(|s| {
            for id in &validated.target_node_ids {
                let Some(member) = status.members.iter().find(|m| m.node_id == *id) else {
                    return Err(HubOpError::new(
                        HubOpErrorKind::NotFound,
                        "not_a_member",
                        "Target voter is not a member of the control record.",
                    ));
                };
                if s.pool_is_worker(&member.machine) {
                    return Err(HubOpError::new(
                        HubOpErrorKind::FailedPrecondition,
                        "worker_ineligible",
                        format!("{} is a worker and cannot vote.", member.machine),
                    ));
                }
                if hub.reservations.get(&member.machine) != Some(id)
                    || s.entry_format_of(*id) < goat2_control::state::HUB_ENTRY_VERSION
                {
                    return Err(HubOpError::new(
                        HubOpErrorKind::FailedPrecondition,
                        "voter_not_ready",
                        format!(
                            "{} has not finished joining the Hub record yet. Wait a moment and retry.",
                            member.machine
                        ),
                    ));
                }
            }
            Ok(())
        })
        .await;
    checked?;

    let changed = validated.target_machine_ids != validated.previous_voter_ids;
    if changed
        && let Some(requests) = n
            .auto_begin_explicit_voters(validated.target_node_ids.clone())
            .await
            .map_err(|e| {
                HubOpError::new(
                    HubOpErrorKind::FailedPrecondition,
                    "voter_change_refused",
                    e.to_string(),
                )
            })?
    {
        finish_voters(host, &n, requests)
            .await
            .map_err(|msg| HubOpError::new(HubOpErrorKind::Unavailable, "voter_ack_failed", msg))?;
    }

    host.notify_host_status();
    host.bot_services().auto_hub.wake.notify_one();

    let mut voter_node_ids = validated.target_machine_ids;
    voter_node_ids.sort();
    let voter_set: BTreeSet<&str> = voter_node_ids.iter().map(String::as_str).collect();
    let mut learner_node_ids: Vec<String> = status
        .members
        .iter()
        .filter(|m| !voter_set.contains(m.machine.as_str()))
        .map(|m| m.machine.clone())
        .collect();
    learner_node_ids.sort();
    learner_node_ids.dedup();

    Ok(VoterMutationOutcome {
        voter_node_ids,
        learner_node_ids,
        previous_voter_node_ids: validated.previous_voter_ids,
        changed,
    })
}

pub(super) async fn set_voters_reply(host: &Host, req: SetVotersRequest) -> SetVotersReply {
    match set_voters_local(host, req).await {
        Ok(outcome) => SetVotersReply::Ok { outcome },
        Err(err) => SetVotersReply::Err {
            kind: err.kind,
            reason: err.reason.to_owned(),
            message: err.message,
        },
    }
}

pub(crate) async fn set_voters(
    host: &Host,
    req: SetVotersRequest,
) -> std::result::Result<VoterMutationOutcome, HubOpError> {
    if !enabled(host) {
        return Err(HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "control_plane_unavailable",
            "Automatic Hub coordination is not active on this machine.",
        ));
    }
    let n = node(host).map_err(|msg| {
        HubOpError::new(
            HubOpErrorKind::Unavailable,
            "control_plane_unavailable",
            msg,
        )
    })?;
    if let Some(status) = n.status().await
        && let Writes::Paused { reason } = status.writes
    {
        return Err(map_voter_writes_paused(reason));
    }
    let view = n.metrics_view();
    if view.leading {
        return set_voters_local(host, req).await;
    }
    let coordinator = view.leader.ok_or_else(|| {
        HubOpError::new(
            HubOpErrorKind::FailedPrecondition,
            "no_leader",
            "No Hub leader is currently elected. Wait for an election or bring voters online.",
        )
    })?;
    let reply: SetVotersReply = Mesh::current(host)
        .map_err(|msg| HubOpError::new(HubOpErrorKind::Unavailable, "mesh_unavailable", msg))?
        .ask(
            host,
            &coordinator,
            Request::SetVoters {
                cluster: n.lineage().id.clone(),
                voter_node_ids: req.voter_node_ids,
                confirm_shrink: req.confirm_shrink,
            },
        )
        .await
        .map_err(|msg| HubOpError::new(HubOpErrorKind::Unavailable, "mesh_unavailable", msg))?;
    match reply {
        SetVotersReply::Ok { outcome } => {
            host.notify_host_status();
            Ok(outcome)
        }
        SetVotersReply::Err {
            kind,
            reason,
            message,
        } => Err(HubOpError::new(
            kind,
            static_voter_error_reason(&reason),
            message,
        )),
    }
}

#[cfg(test)]
#[path = "voters_tests.rs"]
pub(crate) mod tests;
