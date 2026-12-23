//! Carry out a person's device replacement (#7089): once this computer has joined the Hub, ask for
//! the same confirmed move a person starts in the Hub settings. That move copies the bots on demand,
//! also with standby copies off, and pins the Hub here. Peers need nothing new, so a computer on an
//! older version can be replaced too.
//!
//! Every step is read from the control record. The saved request only says what the person wants.
use super::*;
use crate::control_plane::{SetHubRequest, hub_ops};
use goat2_host_mesh::device_replacement::{self as intent, DeviceReplacementIntent, Phase};

const OTHER_HUB: &str =
    "The Hub runs on a different computer than the one being replaced, so it stays there.";
const OTHER_MOVE: &str = "Another Hub move is in progress.";
const AWAY: &str = "Waiting for the current Hub computer to come back online.";

/// What this computer sees of the record and the fleet.
struct Seen<'a> {
    me: &'a str,
    /// This computer is a member of the record it reads.
    enrolled: bool,
    /// The record has a leader and the Hub's computer answers.
    reachable: bool,
    /// The Hub may move here now.
    switchable: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Report(Phase, Option<&'static str>),
    Switch,
}

fn next(request: &DeviceReplacementIntent, hub: &HubState, seen: &Seen) -> Step {
    use Step::Report;
    if !request.prefer_make_hub {
        return if seen.enrolled && hub.assignment.is_some() {
            Report(Phase::Completed, None)
        } else {
            Report(Phase::EnrollingHub, None)
        };
    }
    if hub.owner == seen.me {
        // A new computer first owns a record of its own. The choice of the first shared Hub can
        // also settle here. That one is not pinned, so the other computer must have joined it.
        let previous = request
            .expected_previous_hub_node_id
            .as_ref()
            .or(request.replacing_node_id.as_ref());
        let shared = hub.assignment.is_some()
            && previous.map_or(hub.reservations.len() > 1, |id| {
                hub.reservations.contains_key(id)
            });
        return if !hub.pinned && !shared {
            Report(Phase::EnrollingHub, None)
        } else if hub.ready() {
            Report(Phase::Completed, None)
        } else {
            Report(Phase::SwitchingHub, None)
        };
    }
    let paused = (!seen.reachable).then_some(AWAY);
    if let Some(transfer) = &hub.transfer {
        return if transfer.target != seen.me {
            Report(Phase::EnrollingHub, Some(OTHER_MOVE))
        } else if hub.dirty.is_some() {
            Report(Phase::ReplicatingCopy, paused)
        } else {
            Report(Phase::SwitchingHub, paused)
        };
    }
    if !request.may_take_hub_from(&hub.owner) {
        Report(Phase::EnrollingHub, Some(OTHER_HUB))
    } else if seen.enrolled && seen.switchable {
        Step::Switch
    } else {
        Report(Phase::EnrollingHub, paused)
    }
}

/// One pass. The caller must not hold the coordinator's transition lock, because a move that this
/// computer coordinates itself takes it.
pub(super) async fn drive(host: &Host) -> Result<()> {
    let dir = &host.options().data_dir;
    let Some(request) = intent::load(dir).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let Some(me) = host.this_machine().map(|m| m.node_id) else {
        return Ok(());
    };
    // A data folder copied to another computer does not carry the request over.
    if request.phase.is_terminal() || request.target_node_id != me {
        return Ok(());
    }
    let report = |phase, error: Option<&str>| {
        intent::advance(dir, &request.operation_id, phase, error).map_err(|e| e.to_string())
    };
    let expired = request.is_expired(intent::now_ms());
    let Ok(hub) = state(host).await else {
        if expired {
            report(Phase::Failed, Some(intent::EXPIRED))?;
        }
        return Ok(());
    };
    let n = node(host)?;
    let snapshot = voters::fleet_snapshot(host);
    let seen = Seen {
        me: &me,
        enrolled: hub.reservations.get(&me) == Some(&n.id())
            && member(&n, &me, &n.lineage().id).is_ok(),
        reachable: n.metrics_view().leader.is_some()
            && snapshot
                .as_ref()
                .is_some_and(|s| hub_ops::is_machine_online(s, &hub.owner)),
        switchable: snapshot
            .as_ref()
            .is_some_and(|s| hub_ops::switch_targets(&n, s).contains(&me)),
    };
    match next(&request, &hub, &seen) {
        // The record finishes or calls off a move it accepted, also after the request ran out.
        Step::Report(phase, error)
            if !expired || phase.is_moving() || phase == Phase::Completed =>
        {
            report(phase, error)?;
        }
        _ if expired => {
            report(Phase::Failed, Some(intent::EXPIRED))?;
        }
        Step::Report(..) => {}
        Step::Switch => {
            // Announced before it is asked for: a cancellation either comes first and prevents the
            // move, or sees that one may be under way.
            if !report(Phase::ReplicatingCopy, None)? {
                return Ok(());
            }
            let asked = SetHubRequest {
                node_id: me.clone(),
                confirm_switch: true,
                confirm_takeover: false,
            };
            // Bound to the owner checked above. A Hub that moved meanwhile refuses the request.
            if let Err(reason) = switch_hub_from(host, asked, Some(hub)).await {
                // A lost answer can hide an accepted move. The next pass reads the record again.
                report(Phase::EnrollingHub, Some(&reason))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "replacement_tests.rs"]
pub(crate) mod tests;
