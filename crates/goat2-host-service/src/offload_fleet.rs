//! The offload planner's inputs from what a host knows of its fleet, and its answer for the wire.
//!
//! One place builds the inputs, so the plan a person sees on the fleet feed and the check made again
//! right before a move cannot differ.

use goat2_contracts::{
    FleetMachine, FleetSnapshot, HostOffloadDecision, HostOffloadRecommendation, HostPressureLevel,
    HostPressureReasonLevel, HostSample, MachinePath, MachineState, ThreadCard, ThreadEnvMode,
    ThreadId, ThreadKind, WorktreePreparation,
};
use goat2_fleet::admission::DrainState;

use crate::offload::{
    OffloadCandidate, OffloadDecision, OffloadHostSnapshot, OffloadPolicy, StayReason,
    plan_overload_offload,
};

/// Turns recommendations and moves off when `0`. The agents' load and Force stop stay.
pub const OFFLOAD_ENABLED_ENV: &str = "GOAT2_OFFLOAD_ENABLED";

const BYTES_PER_GB: f64 = 1_073_741_824.0;

/// What the fleet snapshot does not say about a possible target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffloadTargetFacts {
    pub drain_state: DrainState,
    /// Its last status names a provider that is enabled, installed and ready. Without one (a machine
    /// that only relays, or one whose status is unknown) it is protected and never chosen.
    pub provider_ready: bool,
}

/// The default policy, with [OFFLOAD_ENABLED_ENV] applied.
#[must_use]
pub fn policy() -> OffloadPolicy {
    OffloadPolicy {
        enabled: std::env::var_os(OFFLOAD_ENABLED_ENV).is_none_or(|value| value != "0"),
        ..OffloadPolicy::default()
    }
}

/// A machine's load as the planner reads it; None without a current reading.
fn host_snapshot(machine: &FleetMachine) -> Option<OffloadHostSnapshot> {
    if machine.cached == Some(true) || machine.status.state != MachineState::Online {
        return None;
    }
    let sample = machine.sample.as_ref()?;
    Some(OffloadHostSnapshot {
        host_id: machine.status.machine.node_id.clone(),
        pressure: sample.pressure.level.clone(),
        running: sample.heavy_slots.max(sample.admission.running),
        // No cap of its own: never full, on either side of the comparison.
        max_slots: sample
            .admission
            .max_runs
            .or(sample.max_threads)
            .unwrap_or(u32::MAX),
        load_per_core: sample.load_per_core,
        free_gb: Some(sample.disk.available_bytes as f64 / BYTES_PER_GB),
    })
}

fn candidate(machine: &FleetMachine, facts: Option<OffloadTargetFacts>) -> OffloadCandidate {
    let live = host_snapshot(machine);
    OffloadCandidate {
        reachable: live.is_some(),
        compatible: machine.status.enabled != Some(false) && machine.status.hidden != Some(true),
        drain_state: facts.map_or(DrainState::Active, |facts| facts.drain_state),
        relayed: machine.status.path == Some(MachinePath::Relay),
        relay_protected: !facts.is_some_and(|facts| facts.provider_ready),
        host: live.unwrap_or_else(|| OffloadHostSnapshot {
            host_id: machine.status.machine.node_id.clone(),
            pressure: HostPressureLevel::Unknown("unknown".to_owned()),
            running: 0,
            max_slots: 0,
            load_per_core: None,
            free_gb: None,
        }),
    }
}

/// Plans for the machine `source`. With `target` only that machine is considered, so a target the
/// person chose is accepted or refused, never swapped. None when `source` has no current reading.
pub fn plan(
    snapshot: &FleetSnapshot,
    source: &str,
    target: Option<&str>,
    facts: impl Fn(&str) -> Option<OffloadTargetFacts>,
    policy: &OffloadPolicy,
) -> Option<OffloadDecision> {
    let is = |machine: &FleetMachine, id: &str| machine.status.machine.node_id == id;
    let source_host = host_snapshot(snapshot.machines.iter().find(|m| is(m, source))?)?;
    let candidates: Vec<OffloadCandidate> = snapshot
        .machines
        .iter()
        .filter(|machine| !is(machine, source))
        .filter(|machine| target.is_none_or(|target| is(machine, target)))
        .map(|machine| candidate(machine, facts(&machine.status.machine.node_id)))
        .collect();
    Some(plan_overload_offload(&source_host, &candidates, policy))
}

fn recommendation(
    snapshot: &FleetSnapshot,
    decision: &OffloadDecision,
) -> HostOffloadRecommendation {
    match decision {
        OffloadDecision::Offload(chosen) => HostOffloadRecommendation {
            decision: HostOffloadDecision::Offload,
            target_name: snapshot
                .machines
                .iter()
                .map(|machine| &machine.status.machine)
                .find(|machine| machine.node_id == chosen.target_host_id)
                .map(|machine| machine.name.clone()),
            target_node_id: Some(chosen.target_host_id.clone()),
            health_margin: Some(chosen.health_margin),
            target_relayed: Some(chosen.target_relayed),
            reason: "recommended".to_owned(),
            eligible_peer_count: u32::try_from(chosen.eligible_peer_count).unwrap_or(u32::MAX),
        },
        OffloadDecision::StayLocal(reason) => HostOffloadRecommendation {
            decision: HostOffloadDecision::StayLocal,
            target_node_id: None,
            target_name: None,
            health_margin: None,
            target_relayed: None,
            reason: reason.code().to_owned(),
            eligible_peer_count: match reason {
                StayReason::InsufficientHealthMargin { skipped, .. } => {
                    u32::try_from(snapshot.machines.len().saturating_sub(1 + skipped.len()))
                        .unwrap_or(u32::MAX)
                }
                _ => 0,
            },
        },
    }
}

/// Whether a machine is strained enough to warn the person (hostLoad.ts `strainedMachines`): only then
/// does its reading name the agents, which would otherwise make every fleet frame several times longer.
#[must_use]
pub fn strained(sample: &HostSample) -> bool {
    sample.pressure.level == HostPressureLevel::Critical
        || sample.disk.level == HostPressureLevel::Critical
        || !sample.folders_not_responding.is_empty()
        || sample
            .pressure
            .reasons
            .iter()
            .any(|reason| reason.level == HostPressureReasonLevel::Critical)
}

/// Sets `offloadPlan` on every machine under pressure and clears it on the others (a peer's own
/// answer was made from the machines that peer sees).
pub fn attach_plans(
    snapshot: &mut FleetSnapshot,
    facts: impl Fn(&str) -> Option<OffloadTargetFacts>,
    policy: &OffloadPolicy,
) {
    let plans: Vec<Option<HostOffloadRecommendation>> = snapshot
        .machines
        .iter()
        .map(|machine| {
            let level = &machine.sample.as_ref()?.pressure.level;
            let critical = *level == HostPressureLevel::Critical;
            if !policy.enabled || !(critical || *level == HostPressureLevel::Elevated) {
                return None;
            }
            let source = &machine.status.machine.node_id;
            plan(snapshot, source, None, &facts, policy)
                .map(|decision| recommendation(snapshot, &decision))
                // A machine that is only busy has nothing to be told when no other has room.
                .filter(|plan| critical || plan.decision == HostOffloadDecision::Offload)
        })
        .collect();
    for (machine, plan) in snapshot.machines.iter_mut().zip(plans) {
        if let Some(sample) = &mut machine.sample {
            sample.offload_plan = plan;
        }
    }
}

/// Why a thread cannot continue on another machine, or Ok when its card allows it. Everything the
/// card cannot say (queued input, an open device) is checked again when it is moved.
/// `shares_folder` tells whether another live thread uses the given folder.
pub fn movable(
    card: &ThreadCard,
    shares_folder: impl FnOnce(&ThreadId, &str) -> bool,
) -> Result<(), &'static str> {
    if card.machine.is_some() {
        return Err("it runs on another machine");
    }
    if card.fenced.is_some() || card.archived_at.is_some() {
        return Err("it is archived or stopped by an error");
    }
    if card.kind != ThreadKind::User
        || card.bot_id.is_some()
        || card.parent.is_some()
        || card.launched_by.is_some()
        || card.side_chat_of.is_some()
    {
        return Err("another thread or a bot depends on it");
    }
    if card.children.running > 0
        || card.children.needs_you > 0
        || card
            .active_background_processes
            .as_ref()
            .is_some_and(|processes| !processes.is_empty())
    {
        return Err("its agents or background processes are still running");
    }
    if card.needs_you.is_some()
        || card.goal.is_some()
        || card.handoff_pending.is_some()
        || card.persistence_paused_run_id.is_some()
    {
        return Err("it waits for an answer or holds a goal");
    }
    let folder = card.workspace.as_ref().filter(|workspace| {
        workspace.mode == ThreadEnvMode::Worktree
            && !matches!(
                workspace.preparation,
                Some(WorktreePreparation::Preparing | WorktreePreparation::Failed)
            )
    });
    let Some(folder) = folder.and_then(|workspace| workspace.worktree_path.as_deref()) else {
        return Err("it has no worktree of its own");
    };
    if card.repository_key.is_none() {
        return Err("its project has no shared repository");
    }
    if card
        .engine
        .additional_workspace_roots
        .as_ref()
        .is_some_and(|roots| !roots.is_empty())
    {
        return Err("it uses more than one folder");
    }
    if shares_folder(&card.id, folder) {
        return Err("another thread uses its folder");
    }
    Ok(())
}

#[cfg(test)]
#[path = "offload_fleet_tests.rs"]
mod tests;
