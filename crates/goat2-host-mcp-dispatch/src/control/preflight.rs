//! Fleet preflight: before a control plan reaches any machine, which machines can take it, what stops the others,
//! and in which order the ready ones go.
//!
//! [evaluate] is a pure function over [HostSnapshot]s. It holds no [Host] and no link, so it cannot send a byte.
//! [known_fleet] reads the snapshots from what this host already holds: the fleet rows and each peer's last
//! status answer. Whoever runs the plan contacts only [FleetPreflightReport::targets]. An offline or outdated
//! machine is never in that list.
//!
//! Plans above [ApprovalRiskClass::R1] go to one healthy machine first (the canary) and to the rest in a second wave.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashSet};

use goat2_contracts::human_approval::ApprovalRiskClass;
use goat2_contracts::{FleetMachine, HostPressureLevel, MachineRef, MachineState};
use serde::Serialize;

use crate::api::WsHost;
use crate::core::Host;
use crate::ws::peer::{MESH_MIN_PROTOCOL, MESH_PROTOCOL, PeerHostStatus, build_peer_host_status};

/// Whether one machine has to take a plan of this class before the others do.
fn needs_canary(risk: ApprovalRiskClass) -> bool {
    risk > ApprovalRiskClass::R1
}

/// One action of a plan and what it needs from a machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequiredAction {
    /// The control path, for example `environment.settings_update`.
    pub path: String,
    /// The Pen 2 capability the machine must advertise (`MESH_CAP_*`). None when every host can do it. It must be
    /// one of `MESH_CAPABILITIES`, which a host lists in its status. One that a host adds only to its hello
    /// (`hello_for_host`) is not visible here and would look missing everywhere.
    pub capability: Option<String>,
    /// The action ends or disturbs running work (a restart, an update), so the machine must have none.
    pub needs_idle: bool,
    /// The only machine it runs on, by node id. None when it runs on every one.
    pub on: Option<String>,
}

impl RequiredAction {
    fn runs_on(&self, node_id: &str) -> bool {
        self.on.as_deref().is_none_or(|on| on == node_id)
    }
}

/// What a plan asks of the fleet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightRequest {
    pub risk: ApprovalRiskClass,
    pub actions: Vec<RequiredAction>,
    /// All or nothing: one machine that is not ready stops the whole plan. By default such machines are skipped.
    pub require_every_host: bool,
}

/// The Pen 2 protocol versions a host speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProtocolRange {
    pub min: u32,
    pub max: u32,
}

impl ProtocolRange {
    /// The versions this build speaks.
    pub fn of_this_host() -> Self {
        Self {
            min: MESH_MIN_PROTOCOL,
            max: MESH_PROTOCOL,
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.min <= other.max && other.min <= self.max
    }
}

/// What a machine said about itself in its last status answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedStatus {
    pub server_version: String,
    pub protocol: ProtocolRange,
    pub capabilities: BTreeSet<String>,
    /// Runs and subagents that work, and threads that wait on a person. A waiting thread may have no run left (a
    /// message to send again), but the status does not say so, and it counts as open work. An action with
    /// [RequiredAction::needs_idle] would disturb them. The target checks again before it acts, because a run can
    /// start after this status.
    pub active_runs: u32,
    /// The machine reported normal pressure and disk space. False also when it reported neither.
    pub healthy: bool,
}

impl From<&PeerHostStatus> for ReportedStatus {
    fn from(status: &PeerHostStatus) -> Self {
        // Three counts of the same work, so the largest one and not their sum: a waiting run can also hold a slot.
        let threads = status
            .threads
            .running
            .saturating_add(status.threads.waiting)
            .saturating_add(status.threads.subagents_running);
        let work = status.work.as_ref().map_or(0, |w| w.running);
        let slots = status.admission.as_ref().map_or(0, |a| a.running);
        let calm = status
            .pressure
            .as_ref()
            .is_some_and(|p| p.level == HostPressureLevel::Ok && p.hard_hold != Some(true));
        let room = status
            .disk
            .as_ref()
            .is_some_and(|d| d.level == HostPressureLevel::Ok);
        Self {
            server_version: status.server_version.clone(),
            protocol: ProtocolRange {
                min: status.min_protocol_version,
                max: status.protocol_version,
            },
            capabilities: status.capabilities.iter().cloned().collect(),
            active_runs: threads.max(work).max(slots),
            healthy: calm && room,
        }
    }
}

/// Why this host does not talk to a machine, whatever Pen says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkHold {
    /// A person switched it off here. It can still read online while Pen sees it.
    SwitchedOff,
    /// Its identity was refused (it named another device id than the one bound to its Pen node), so no call to it is
    /// allowed until a person reviews that.
    IdentityRefused,
}

/// One machine as this host knows it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSnapshot {
    pub node_id: String,
    pub name: String,
    /// The machine that runs the preflight.
    pub is_local: bool,
    pub state: MachineState,
    pub hold: Option<LinkHold>,
    /// None when the machine has not answered a status request lately, so what it can do now is not known.
    pub reported: Option<ReportedStatus>,
}

/// Whether a machine can take the plan. When several reasons apply, the first in this order wins: offline,
/// outdated, missing capability, busy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HostReadiness {
    Ready,
    RemoteOutdated,
    Offline,
    Busy,
    MissingCapability,
}

/// The protocol versions that keep two hosts from talking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionGap {
    pub required: ProtocolRange,
    /// None when the machine was refused before it reported its versions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reported: Option<ProtocolRange>,
}

/// A capability the machine does not advertise, and the plan's actions that need it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityGap {
    pub capability: String,
    pub actions: Vec<String>,
}

/// Work the plan would interrupt, and the actions that would interrupt it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunConflict {
    pub active_runs: u32,
    pub actions: Vec<String>,
}

/// What to do about a machine that is not ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemediationCode {
    SwitchOn,
    ReviewIdentity,
    StartGoat,
    BringOnline,
    RestoreAccess,
    UpdateRemote,
    UpdateThisHost,
    /// The versions do not match and which side is older is not known.
    UpdateOlderHost,
    WaitForStatus,
    WaitForRuns,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Remediation {
    pub code: RemediationCode,
    pub message: String,
}

/// The answer for one machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPreflightEntry {
    pub node_id: String,
    pub name: String,
    pub is_local: bool,
    pub readiness: HostReadiness,
    /// From the last status answer, which may be old for a machine that is offline.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_gap: Option<VersionGap>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing_capabilities: Vec<CapabilityGap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_conflict: Option<RunConflict>,
    /// None only when the machine is ready.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remediation: Option<Remediation>,
}

/// Why the plan reaches no machine at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanBlock {
    NoReadyHost,
    /// [PreflightRequest::require_every_host] was asked and a machine is not ready.
    HostNotReady,
    /// Every ready machine is under pressure, low on disk, or did not report its health.
    NoHealthyCanary,
}

/// The preflight of one plan over a fleet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetPreflightReport {
    pub risk: ApprovalRiskClass,
    /// Every machine once, the ready ones first in the order they run, then the others by node id.
    pub hosts: Vec<HostPreflightEntry>,
    /// The machine that goes first and alone. None for an R1 plan and for a blocked one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canary: Option<String>,
    /// Node ids to contact. A wave starts only after the one before it succeeded.
    pub waves: Vec<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<PlanBlock>,
}

impl FleetPreflightReport {
    /// The only machines the plan may contact, in order.
    pub fn targets(&self) -> impl Iterator<Item = &str> {
        self.waves.iter().flatten().map(String::as_str)
    }
}

/// Checks `request` against every machine in `fleet`. `ours` is the protocol range of the host that would send it.
/// A machine listed twice counts once, by its first entry.
pub fn evaluate(
    request: &PreflightRequest,
    fleet: &[HostSnapshot],
    ours: ProtocolRange,
) -> FleetPreflightReport {
    let mut seen = HashSet::new();
    let (mut ready, mut held): (Vec<_>, Vec<_>) = fleet
        .iter()
        .filter(|host| seen.insert(host.node_id.as_str()))
        .map(|host| (host, check(request, host, ours)))
        .partition(|(_, entry)| entry.readiness == HostReadiness::Ready);
    // The canary is the first of this order. This machine comes after its peers: it coordinates the rollout, so a
    // bad change should not reach it first.
    ready.sort_by_key(|(host, _)| {
        let reported = host.reported.as_ref();
        (
            Reverse(reported.is_some_and(|r| r.healthy)),
            host.is_local,
            reported.map_or(0, |r| r.active_runs),
            host.node_id.as_str(),
        )
    });
    held.sort_by_key(|(host, _)| host.node_id.as_str());

    let healthy_first = ready
        .first()
        .and_then(|(host, _)| host.reported.as_ref())
        .is_some_and(|r| r.healthy);
    let blocked = if request.require_every_host && !held.is_empty() {
        Some(PlanBlock::HostNotReady)
    } else if ready.is_empty() {
        Some(PlanBlock::NoReadyHost)
    } else if needs_canary(request.risk) && !healthy_first {
        Some(PlanBlock::NoHealthyCanary)
    } else {
        None
    };

    let mut waves = Vec::new();
    let mut canary = None;
    if blocked.is_none() {
        let mut order: Vec<String> = ready.iter().map(|(h, _)| h.node_id.clone()).collect();
        if needs_canary(request.risk) {
            let rest = order.split_off(1);
            canary = order.first().cloned();
            waves.push(order);
            if !rest.is_empty() {
                waves.push(rest);
            }
        } else {
            waves.push(order);
        }
    }

    FleetPreflightReport {
        risk: request.risk,
        hosts: ready.into_iter().chain(held).map(|(_, e)| e).collect(),
        canary,
        waves,
        blocked,
    }
}

fn check(
    request: &PreflightRequest,
    host: &HostSnapshot,
    ours: ProtocolRange,
) -> HostPreflightEntry {
    let mut entry = HostPreflightEntry {
        node_id: host.node_id.clone(),
        name: host.name.clone(),
        is_local: host.is_local,
        readiness: HostReadiness::Ready,
        server_version: host.reported.as_ref().map(|r| r.server_version.clone()),
        version_gap: None,
        missing_capabilities: Vec::new(),
        run_conflict: None,
        remediation: None,
    };
    let name = &host.name;
    let mut hold = |readiness, code, message| {
        entry.readiness = readiness;
        entry.remediation = Some(Remediation { code, message });
    };

    // Where the machine cannot be reached, its last status proves nothing about now, so no other gap is listed.
    match host.hold {
        Some(LinkHold::SwitchedOff) => {
            hold(
                HostReadiness::Offline,
                RemediationCode::SwitchOn,
                format!("Switch on {name} in Fleet on this machine. Nothing was sent there."),
            );
            return entry;
        }
        Some(LinkHold::IdentityRefused) => {
            hold(
                HostReadiness::Offline,
                RemediationCode::ReviewIdentity,
                format!("Review the identity of {name} in Machines. Nothing was sent there."),
            );
            return entry;
        }
        None => {}
    }
    match &host.state {
        MachineState::Online | MachineState::UpdateNeeded => {}
        MachineState::GoatOff => {
            hold(
                HostReadiness::Offline,
                RemediationCode::StartGoat,
                format!("Start GOAT 2 on {name}. Nothing was sent there."),
            );
            return entry;
        }
        MachineState::Blocked => {
            hold(
                HostReadiness::Offline,
                RemediationCode::RestoreAccess,
                format!("Restore this machine's access to {name}. Nothing was sent there."),
            );
            return entry;
        }
        MachineState::Offline | MachineState::Unknown(_) => {
            hold(
                HostReadiness::Offline,
                RemediationCode::BringOnline,
                format!("Turn on {name} and connect it to the network. Nothing was sent there."),
            );
            return entry;
        }
    }

    let reported = host.reported.as_ref();
    let theirs = reported.map(|r| r.protocol);
    // A range that overlaps is from before the machine was refused, so it does not say what the gap is.
    let apart = theirs.filter(|t| !t.overlaps(ours));
    if host.state == MachineState::UpdateNeeded || apart.is_some() {
        let (code, message) = match apart {
            Some(theirs) if theirs.min > ours.max => (
                RemediationCode::UpdateThisHost,
                format!("Update GOAT 2 on this machine to reach {name}. Nothing was sent there."),
            ),
            Some(_) => (
                RemediationCode::UpdateRemote,
                format!("Update GOAT 2 on {name}. Nothing was sent there."),
            ),
            None => (
                RemediationCode::UpdateOlderHost,
                format!(
                    "GOAT 2 on {name} and on this machine are too far apart. Update the older one. Nothing was sent there."
                ),
            ),
        };
        hold(HostReadiness::RemoteOutdated, code, message);
        entry.version_gap = Some(VersionGap {
            required: ours,
            reported: apart,
        });
        return entry;
    }

    let Some(reported) = reported else {
        // Online, but what it can do is not known yet. It counts as not able until it says so.
        hold(
            HostReadiness::MissingCapability,
            RemediationCode::WaitForStatus,
            format!(
                "{name} has not reported what it supports yet. Try again in a moment. Nothing was sent there."
            ),
        );
        entry.missing_capabilities = capability_gaps(request, &host.node_id, &BTreeSet::new());
        return entry;
    };

    let missing = capability_gaps(request, &host.node_id, &reported.capabilities);
    let interrupts: Vec<String> = request
        .actions
        .iter()
        .filter(|a| a.needs_idle && a.runs_on(&host.node_id))
        .map(|a| a.path.clone())
        .collect();
    let busy = reported.active_runs > 0 && !interrupts.is_empty();
    if !missing.is_empty() {
        let actions: BTreeSet<&str> = missing
            .iter()
            .flat_map(|gap| gap.actions.iter().map(String::as_str))
            .collect();
        let actions = Vec::from_iter(actions).join(", ");
        hold(
            HostReadiness::MissingCapability,
            RemediationCode::UpdateRemote,
            format!("Update GOAT 2 on {name} to use {actions} there. Nothing was sent there."),
        );
    } else if busy {
        let runs = reported.active_runs;
        hold(
            HostReadiness::Busy,
            RemediationCode::WaitForRuns,
            format!(
                "{name} has open work ({runs}). Let it finish and answer what waits for you there. Nothing was sent there."
            ),
        );
    }
    entry.missing_capabilities = missing;
    entry.run_conflict = busy.then_some(RunConflict {
        active_runs: reported.active_runs,
        actions: interrupts,
    });
    entry
}

/// Each capability the plan needs and `advertised` lacks, once, in the plan's order.
fn capability_gaps(
    request: &PreflightRequest,
    node_id: &str,
    advertised: &BTreeSet<String>,
) -> Vec<CapabilityGap> {
    let mut gaps: Vec<CapabilityGap> = Vec::new();
    for action in request.actions.iter().filter(|a| a.runs_on(node_id)) {
        let Some(capability) = &action.capability else {
            continue;
        };
        if advertised.contains(capability) {
            continue;
        }
        match gaps.iter_mut().find(|gap| gap.capability == *capability) {
            Some(gap) => gap.actions.push(action.path.clone()),
            None => gaps.push(CapabilityGap {
                capability: capability.clone(),
                actions: vec![action.path.clone()],
            }),
        }
    }
    gaps
}

/// Every machine of the fleet as this host knows it now, itself first. It asks no machine, so an unlinked peer that
/// nobody looked at lately has no recent status. A caller that needs one refreshes the statuses first. A machine
/// hidden in this hub is left out, as `host.status` leaves it out.
pub fn known_fleet(host: &Host) -> Vec<HostSnapshot> {
    let machine = WsHost::this_machine(host).unwrap_or_else(|| MachineRef {
        node_id: "local".to_owned(),
        name: goat2_fleet::label::machine_label(),
    });
    let local = HostSnapshot {
        node_id: machine.node_id.clone(),
        name: machine.name.clone(),
        is_local: true,
        state: MachineState::Online,
        hold: None,
        reported: Some((&build_peer_host_status(host, machine)).into()),
    };
    let peers = host.mesh_state().with_pen_links(|links| {
        links.map_or_else(Vec::new, |links| {
            peer_snapshots(
                links.fleet_machines(),
                |pen_node| links.is_authorized_bound_peer(pen_node),
                |id| links.machine_hidden(id),
                |id| links.cached_host_status(id),
            )
        })
    });
    let own = local.node_id.clone();
    std::iter::once(local)
        .chain(peers.into_iter().filter(|peer| peer.node_id != own))
        .collect()
}

/// `authorized` is the rule every call to a peer passes first, by Pen node id.
fn peer_snapshots(
    machines: Vec<FleetMachine>,
    authorized: impl Fn(&str) -> bool,
    hidden: impl Fn(&str) -> bool,
    last_status: impl Fn(&str) -> Option<PeerHostStatus>,
) -> Vec<HostSnapshot> {
    machines
        .into_iter()
        .filter(|row| !hidden(&row.status.machine.node_id))
        .map(|row| {
            let status = row.status;
            // `cached` on an online machine marks a status too old to trust: its runs may have changed since.
            let stale = status.state == MachineState::Online && row.cached == Some(true);
            let hold = if status.enabled == Some(false) {
                Some(LinkHold::SwitchedOff)
            } else if !row.pen_node_id.as_deref().is_some_and(&authorized) {
                Some(LinkHold::IdentityRefused)
            } else {
                None
            };
            HostSnapshot {
                reported: last_status(&status.machine.node_id)
                    .filter(|_| !stale)
                    .as_ref()
                    .map(Into::into),
                node_id: status.machine.node_id,
                name: status.machine.name,
                is_local: false,
                state: status.state,
                hold,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
