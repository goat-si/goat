//! Read the owner and physical main from one applied record. A legacy journal may name
//! a previous Hub or a local bot with the same ID, so it is never consulted for auto.

use std::sync::Arc;

use goat2_contracts::{PoolBrainStatus, PoolMainBot, PoolOwner, PoolOwnerPhase};
use goat2_control::{ControlState, node::MetricsView, state::LineageId, status::MemberRole};
use goat2_host_kit::startup::StartupPhase;

use super::{Host, WsHost};
use crate::control_plane::RaftServiceState;

#[derive(Default)]
pub(super) struct PoolStatus {
    pub owner: Option<PoolOwner>,
    pub main: Option<PoolMainBot>,
    pub brain: Option<PoolBrainStatus>,
}

/// None means retry the read after a concurrent node replacement.
pub(super) fn read(host: &Host) -> Option<PoolStatus> {
    let plane = host.control_plane_slot().get();
    if plane.is_some_and(|cp| !cp.is_active()) {
        return Some(PoolStatus::default());
    }
    let Some(cp) = plane.filter(|cp| cp.is_auto()) else {
        if host.hub_managed() {
            return Some(PoolStatus::default());
        }
        return Some(PoolStatus {
            owner: None,
            main: crate::bot::pool_view::for_clients(host),
            brain: crate::bot::pool_view::brain_for_clients(host),
        });
    };
    let node = cp.node()?;
    if !node.pool_enabled() || node.superseded().borrow().is_some() {
        return Some(PoolStatus::default());
    }
    let Some(me) = host.this_machine() else {
        return Some(PoolStatus::default());
    };
    let metrics = node.metrics_view();
    let mut status =
        node.read_applied(|state| applied(state, node.lineage(), node.id(), &me.node_id, &metrics));
    if let Some(owner) = &mut status.owner {
        let remote_unavailable = owner.node_id != me.node_id
            && !host.inner.mesh.pen_links_expect().is_some_and(|links| {
                links.machine_enabled(&owner.node_id) == Some(true)
                    && links
                        .resolve_bound_device(&owner.node_id)
                        .is_some_and(|pen| {
                            links.bound_device_for_node(&pen).as_deref()
                                == Some(owner.node_id.as_str())
                        })
            });
        let reconnecting = cp.raft_service_health().is_some_and(|service| {
            matches!(
                service.state,
                RaftServiceState::Failed | RaftServiceState::Reconnecting
            )
        });
        if remote_unavailable
            || reconnecting
            || host.is_shutting_down()
            || host.inner.sched.startup.phase() != StartupPhase::Operational
            || !host.fleet_hub_enabled()
        {
            owner.phase = PoolOwnerPhase::Unavailable;
        }
        // The keeper clears the view when local permits are revoked and refreshes it
        // after reconciliation. Until then a client cannot tell which machine is local.
        status.brain = crate::bot::pool_view::brain_for_clients(host).filter(|brain| {
            brain.machine == me.node_id && brain.primary.as_ref() == Some(&owner.node_id)
        });
        if owner.phase == PoolOwnerPhase::Ready
            && (host.bot_runtime().bot_writes_frozen(host)
                || status.brain.is_none()
                || (owner.node_id == me.node_id && host.roster_bots().len() != owner.roster.len()))
        {
            owner.phase = PoolOwnerPhase::Preparing;
        }
    }
    // Adoption retains the installed handle, but replaces the node inside it.
    if cp.node().is_none_or(|n| !Arc::ptr_eq(&n, &node)) || node.superseded().borrow().is_some() {
        return None;
    }
    Some(status)
}

fn applied(
    state: &ControlState,
    lineage: &LineageId,
    node: u64,
    me: &str,
    metrics: &MetricsView,
) -> PoolStatus {
    let Some(hub) = &state.hub else {
        return PoolStatus::default();
    };
    if !lineage.is_auto()
        || state.lineage != *lineage
        || !matches!(metrics.role, Some(MemberRole::Voter | MemberRole::Learner))
        || hub.reservations.get(me) != Some(&node)
        || state.pool_is_worker(me)
    {
        return PoolStatus::default();
    }
    let main = hub
        .roster
        .get(&hub.main)
        .and_then(|id| PoolMainBot::new(id, &hub.owner));
    let claim_matches = state.pool.main.as_ref().is_some_and(|claim| {
        claim.machine == hub.owner && hub.roster.get(&hub.main) == Some(&claim.bot_id)
    });
    let prior = matches!(&state.pool.brain_lease, Some(l) if l.holder_machine != hub.owner);
    let phase = if !claim_matches
        || main.is_none()
        || hub.v != 1
        || metrics.leader.is_none()
        || (metrics.leading && !metrics.quorum_fresh)
        || state.home.as_ref() != Some(&hub.owner)
        || !metrics.voters.contains(&hub.owner)
    {
        PoolOwnerPhase::Unavailable
    } else if prior || !hub.ready() || hub.grant.as_ref().is_some_and(|grant| grant.machine == me) {
        PoolOwnerPhase::Preparing
    } else {
        PoolOwnerPhase::Ready
    };
    PoolStatus {
        owner: Some(PoolOwner {
            v: 1,
            cluster_id: lineage.id.clone(),
            generation: hub.generation,
            roster_revision: hub.roster_revision,
            node_id: hub.owner.clone(),
            phase,
            roster: hub.roster.clone(),
        }),
        // poolMain remains a remote pointer, including for older clients.
        main: main.filter(|_| hub.owner != me),
        brain: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_control::state::{Command, ControlEntry, HubCommand, HubTransfer};

    fn record() -> (ControlState, MetricsView) {
        let mut state = ControlState::default();
        state.lineage.id = "0531f674-e63c-46ca-97ec-c80bbde81c3a".into();
        let mut apply = |index, command| {
            let entry = ControlEntry::new(index, &command).from_lineage(state.lineage.clone());
            state.apply(index, &entry);
        };
        apply(
            1,
            Command::SetHome {
                machine: "a".into(),
            },
        );
        apply(
            2,
            Command::PoolMainClaim {
                machine: "a".into(),
                bot_id: "goat".into(),
                node: 1,
            },
        );
        apply(
            3,
            HubCommand::Initialize {
                owner: "a".into(),
                node: 1,
                roster: [("a/goat".into(), "goat".into())].into(),
            }
            .into(),
        );
        state.pool.main.as_mut().unwrap().bot_id = "remapped".into();
        let hub = state.hub.as_mut().unwrap();
        hub.reservations.insert("b".into(), 2);
        hub.roster.insert("a/goat".into(), "remapped".into());
        hub.generation = u64::MAX;
        hub.roster_revision = 17;
        let metrics = MetricsView {
            term: 5,
            leader: Some("a".into()),
            leading: true,
            quorum_fresh: true,
            voters: vec!["a".into()],
            learners: vec!["b".into()],
            role: Some(MemberRole::Voter),
        };
        (state, metrics)
    }

    #[test]
    fn auto_hub_owner_and_learner_share_roster_with_remote_only_main() {
        let (state, mut metrics) = record();
        let owner = applied(&state, &state.lineage, 1, "a", &metrics);
        metrics.role = Some(MemberRole::Learner);
        metrics.leading = false;
        metrics.quorum_fresh = false;
        let secondary = applied(&state, &state.lineage, 2, "b", &metrics);
        assert!(owner.main.is_none());
        assert_eq!(secondary.main, PoolMainBot::new("remapped", "a"));
        assert_eq!(secondary.owner, owner.owner);
        let value = owner.owner.unwrap();
        assert_eq!(value.phase, PoolOwnerPhase::Ready);
        assert_eq!(value.generation, u64::MAX);
        assert_eq!(value.roster_revision, 17);
        assert_eq!(value.cluster_id, state.lineage.id);
        assert_eq!(value.roster["a/goat"], "remapped");
    }

    #[test]
    fn auto_hub_rejects_unbound_nodes_and_preserves_the_owner_when_unavailable() {
        let (mut state, mut metrics) = record();
        let read = |s: &ControlState, m: &MetricsView| applied(s, &s.lineage, 1, "a", m);
        assert!(
            applied(&state, &LineageId::first(), 1, "a", &metrics)
                .owner
                .is_none()
        );
        assert!(
            applied(&state, &state.lineage, 1, "b", &metrics)
                .owner
                .is_none()
        );
        metrics.role = Some(MemberRole::Witness);
        assert!(read(&state, &metrics).owner.is_none());
        metrics.role = Some(MemberRole::Voter);
        metrics.quorum_fresh = false;
        assert_eq!(
            read(&state, &metrics).owner.unwrap().phase,
            PoolOwnerPhase::Unavailable
        );
        metrics.quorum_fresh = true;
        metrics.leader = None;
        assert_eq!(
            read(&state, &metrics).owner.unwrap().phase,
            PoolOwnerPhase::Unavailable
        );
        metrics.leader = Some("a".into());
        state.hub.as_mut().unwrap().transfer = Some(HubTransfer {
            generation: u64::MAX,
            roster_revision: 17,
            operation: "op".into(),
            source: "a".into(),
            target: "b".into(),
            pin: true,
        });
        assert_eq!(
            read(&state, &metrics).owner.unwrap().phase,
            PoolOwnerPhase::Preparing
        );
        state.hub.as_mut().unwrap().main = "missing".into();
        let missing = read(&state, &metrics);
        assert!(missing.main.is_none());
        assert_eq!(missing.owner.unwrap().phase, PoolOwnerPhase::Unavailable);
    }
}
