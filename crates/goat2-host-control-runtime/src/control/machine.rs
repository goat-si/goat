//! Control-plane handlers for `machine.status`, `machine.connect`, `machine.trust`,
//! `machine.forget`, host cordon/drain lifecycle management, and placement admission/ranking.

use goat2_contracts::{
    ClientFrame, MachinePath, MachineRef, ServerProviderState, ThreadStatus,
    is_ecmascript_whitespace,
};
use goat2_fleet::admission::{DrainState, DrainTransitionError};
use goat2_fleet::placement::{
    PlacementCandidate, PlacementProvider, PlacementRanking, PlacementRequirements,
    score_and_rank_candidates,
};
use goat2_fleet::{RelayTrafficCounters, project_fleet_machine_telemetry};
use serde_json::{Value, json};

use crate::api::{
    Caller, ErrorCode, MachineCompleteDrainArgs, MachineConnectArgs, MachineCordonArgs,
    MachineDrainArgs, MachineForgetArgs, MachineHideArgs, MachinePlacementArgs, MachineStatusArgs,
    MachineTrustArgs, MachineUncordonArgs, SurfaceResult, WsHost,
};
use crate::core::Host;
use goat2_host_peer::rpc::MachineDrainAction;

mod placement;
mod visibility;

pub use placement::{placement, remote_placement_candidate, select_placement_target};
pub use visibility::{hide, set_machine_hidden, unhide};

// The per-data-dir registry cache and the drain lookups stay in goat2-host-core, which admits
// placements and answers peer drain reads without this crate; this crate reuses that one copy.
pub use goat2_host_core::control::machine::{
    DrainRegistryError, MachineDrainRegistry, admit_placement_for_host, drain_registry_for_host,
    machine_drain_state,
};

fn mirror_drain_state_to_links(host: &Host, node_id: &str, state: DrainState) {
    host.mesh_state().with_pen_links(|links| {
        if let Some(links) = links {
            links.set_machine_drain_state(node_id, state);
        }
    });
    host.scheduler().touch();
}

pub(crate) fn active_runs_for_machine(host: &Host, node_id: &str) -> Option<u32> {
    if WsHost::this_machine(host).is_some_and(|m| m.node_id == node_id) {
        let cards_running = host
            .store()
            .cards()
            .into_iter()
            .filter(|c| {
                c.archived_at.is_none()
                    && (c.status == ThreadStatus::Running || c.active_run_id.is_some())
            })
            .count() as u32;
        let admission_running = WsHost::host_status(host)
            .map(|s| s.admission.running)
            .unwrap_or(0);
        return Some(admission_running.max(cards_running));
    }
    if let Some(running) = host.mesh_state().with_pen_links(|links| {
        let cached = links?.cached_host_status(node_id)?;
        if let Some(admission) = cached.admission.as_ref() {
            return Some(admission.running.max(cached.threads.running));
        }
        if let Some(work) = cached.work.as_ref() {
            return Some(work.running.max(cached.threads.running));
        }
        None
    }) {
        return Some(running);
    }
    None
}

/// Observe the local machine's live active-run count and advance `Draining -> Drained` when zero
/// active runs remain, persisting cleanly.
pub fn observe_local_active_runs(host: &Host) {
    let Some(local_machine) = WsHost::this_machine(host) else {
        return;
    };
    let Some(active_runs) = active_runs_for_machine(host, &local_machine.node_id) else {
        return;
    };
    let registry = drain_registry_for_host(host);
    match registry.observe_active_runs(&local_machine.node_id, active_runs) {
        Ok(state) => {
            if state == DrainState::Drained {
                mirror_drain_state_to_links(host, &local_machine.node_id, state);
            }
        }
        Err(err) => {
            tracing::warn!(
                node = %local_machine.node_id,
                %err,
                "failed to advance local drain state after observing active runs"
            );
        }
    }
}

fn drain_registry_error_to_surface(err: DrainRegistryError) -> SurfaceResult {
    match err {
        DrainRegistryError::InvalidNodeId => SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            err.to_string(),
            false,
        ),
        DrainRegistryError::Transition(DrainTransitionError::NotDraining) => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_draining",
            "Machine is not currently draining.",
            false,
        ),
        DrainRegistryError::Transition(DrainTransitionError::AlreadyDrained) => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "already_drained",
            "Machine is already drained.",
            false,
        ),
        DrainRegistryError::Transition(DrainTransitionError::ActiveRunsRemaining {
            active_runs,
        }) => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "active_runs_remaining",
            format!("Cannot complete drain while {active_runs} active run(s) remain."),
            true,
        ),
        DrainRegistryError::StoreCorrupt(reason) => SurfaceResult::err(
            ErrorCode::Internal,
            "drain_store_corrupt",
            format!("Machine drain state store is corrupt (fail-closed): {reason}"),
            false,
        ),
        DrainRegistryError::FenceMoved => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "drain_changed",
            "This machine's drain state changed since the request was made; nothing was changed. Read host.status and try again.",
            false,
        ),
        DrainRegistryError::PersistFailed(reason) => SurfaceResult::err(
            ErrorCode::Internal,
            "drain_persist_failed",
            format!("Failed to persist machine drain state: {reason}"),
            true,
        ),
    }
}

fn drain_scope_label(host: &Host, node_id: &str) -> &'static str {
    if WsHost::this_machine(host).is_some_and(|m| m.node_id == node_id) {
        "local"
    } else {
        "outbound_only"
    }
}

/// Apply a drain `action` to `node_id` in this host's own registry (scope `local` for this machine,
/// `outbound_only` for a remote one), optionally only while the registry's fence equals `fence` (#4438).
/// Drain and complete drain count the machine's active runs; when they are unknown (a remote machine without a
/// status) drain fails closed to `draining` and complete drain is refused.
pub fn apply_drain_action(
    host: &Host,
    node_id: &str,
    action: MachineDrainAction,
    fence: Option<&str>,
    active_runs_override: Option<u32>,
) -> SurfaceResult {
    let counts_runs = matches!(
        action,
        MachineDrainAction::Drain | MachineDrainAction::CompleteDrain
    );
    let known_active_runs = counts_runs
        .then(|| active_runs_override.or_else(|| active_runs_for_machine(host, node_id)))
        .flatten();
    let registry = drain_registry_for_host(host);
    match registry.apply_action(node_id, action, known_active_runs.unwrap_or(1), fence) {
        Ok(state) => {
            if action != MachineDrainAction::Read {
                mirror_drain_state_to_links(host, node_id, state);
            }
            let mut out = json!({
                "nodeId": node_id,
                "drainState": state.as_str(),
                "acceptingPlacements": state.is_accepting_placements(),
                "scope": drain_scope_label(host, node_id),
            });
            if counts_runs {
                out["activeRuns"] = json!(known_active_runs);
            }
            SurfaceResult::ok(out)
        }
        Err(err) => drain_registry_error_to_surface(err),
    }
}

/// Cordon `node_id` so it refuses new placements while preserving existing runs.
pub fn cordon_machine(host: &Host, node_id: &str) -> SurfaceResult {
    apply_drain_action(host, node_id, MachineDrainAction::Cordon, None, None)
}

/// Uncordon `node_id` back to [DrainState::Active], resuming placement admission.
pub fn uncordon_machine(host: &Host, node_id: &str) -> SurfaceResult {
    apply_drain_action(host, node_id, MachineDrainAction::Uncordon, None, None)
}

/// Begin draining `node_id`: enters `Draining` when active runs remain or are unknown, or
/// `Drained` only when active runs are known to be zero.
pub fn drain_machine(
    host: &Host,
    node_id: &str,
    active_runs_override: Option<u32>,
) -> SurfaceResult {
    apply_drain_action(
        host,
        node_id,
        MachineDrainAction::Drain,
        None,
        active_runs_override,
    )
}

/// Explicitly complete draining `node_id`; fails closed unless `Draining` with zero known active runs.
pub fn complete_drain_machine(
    host: &Host,
    node_id: &str,
    active_runs_override: Option<u32>,
) -> SurfaceResult {
    apply_drain_action(
        host,
        node_id,
        MachineDrainAction::CompleteDrain,
        None,
        active_runs_override,
    )
}

/// Apply `action` to `node_id` in this host's own drain registry only (scope `local` for this machine,
/// `outbound_only` for a remote one).
pub fn apply_local_drain_action(
    host: &Host,
    node_id: &str,
    action: MachineDrainAction,
) -> SurfaceResult {
    apply_drain_action(host, node_id, action, None, None)
}

/// Target side of `PeerRpcBody::MachineDrain` (#4438): another machine of the fleet asked this machine to
/// apply `action` to itself. The new state is this machine's own (scope `local`), and it rides every
/// later `/mesh/host_status` as `drainState`, so every hub sees it. A change must name the fence the sender
/// read (`read` answers it); it is refused with `drain_changed` once the fence moved on, so a request that
/// arrives late never undoes a later change. Every answer carries the current `fence`.
pub(crate) fn apply_peer_drain_action(
    host: &Host,
    action: MachineDrainAction,
    if_fence: Option<&str>,
) -> SurfaceResult {
    let Some(me) = WsHost::this_machine(host) else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "machine_identity_unknown",
            "This machine does not know its own device id yet; try again in a moment.",
            true,
        );
    };
    let registry = drain_registry_for_host(host);
    let mut res = if action == MachineDrainAction::Read {
        apply_local_drain_action(host, &me.node_id, action)
    } else {
        let Some(expected) = if_fence else {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "missing_fence",
                "A drain change from another machine must name the drain fence it read.",
                false,
            );
        };
        apply_drain_action(host, &me.node_id, action, Some(expected), None)
    };
    if let SurfaceResult::Ok { ref mut value, .. } = res
        && let Some(obj) = value.as_object_mut()
    {
        obj.insert("fence".into(), json!(registry.fence()));
    }
    res
}

fn clamp_message(message: &str) -> String {
    message
        .chars()
        .filter(|c| !c.is_control())
        .take(240)
        .collect()
}

/// Set `node_id`'s cordon/drain state for the whole fleet (#4438).
///
/// This machine, or a machine that is not a bound Pen member of this hub, changes in this host's own
/// registry (scope `local` or `outbound_only`, as before). A bound remote machine is asked to change
/// its own state over Pen 2 (`PeerRpcBody::MachineDrain`, scope `fleet`): it reports the new state to
/// every hub in `PeerHostStatus.drainState`, so every hub stops (or resumes) placing work there. This
/// hub then drops its own outbound entry for the machine (the target is authoritative) and shows the new
/// state at once. A member that runs an older GOAT 2, is not reached, or whose answer is lost gets this
/// hub's outbound-only exclusion instead, marked `fleetWide: false` with the reason.
pub async fn set_machine_drain(
    host: &Host,
    node_id: &str,
    action: MachineDrainAction,
) -> SurfaceResult {
    if !validate_device_id(node_id) {
        return drain_registry_error_to_surface(DrainRegistryError::InvalidNodeId);
    }
    let is_local = WsHost::this_machine(host).is_some_and(|m| m.node_id == node_id);
    let links = host.mesh_state().pen_links();
    let bound = links.as_ref().is_some_and(|l| l.is_bound_device(node_id));
    if is_local || !bound {
        return apply_local_drain_action(host, node_id, action);
    }
    let (reason, message) =
        match crate::mcp::remote_dispatch::machine_drain_rpc(host, node_id, action).await {
            crate::mcp::remote_dispatch::MachineDrainAnswer::Answered(answer) => {
                return match *answer {
                    SurfaceResult::Ok { value, .. } => {
                        record_fleet_drain(host, links.as_deref(), node_id, &value)
                    }
                    refusal => refusal,
                };
            }
            crate::mcp::remote_dispatch::MachineDrainAnswer::Outdated => (
                "remote_outdated",
                "The machine runs an older GOAT 2 that cannot change its own drain state from another machine; only this machine stops placing work there until it is updated.".to_owned(),
            ),
            crate::mcp::remote_dispatch::MachineDrainAnswer::Unreachable(message) => {
                ("peer_unreachable", message)
            }
            crate::mcp::remote_dispatch::MachineDrainAnswer::Unknown(message) => {
                return unknown_drain_outcome(host, node_id, action, &message);
            }
        };
    tracing::info!(
        node = %node_id,
        action = action.path(),
        reason,
        "fleet-wide drain change did not reach the machine; applying this hub's outbound exclusion"
    );
    let mut res = apply_local_drain_action(host, node_id, action);
    if let SurfaceResult::Ok { ref mut value, .. } = res
        && let Some(obj) = value.as_object_mut()
    {
        obj.insert("fleetWide".into(), json!(false));
        obj.insert("fallbackReason".into(), json!(reason));
        obj.insert("fallbackMessage".into(), json!(clamp_message(&message)));
    }
    res
}

/// The request left for the machine but its answer was lost (#4438): the machine may or may not have changed.
/// Never reported as done, so a keyed call stays unsettled until the caller reads `host.status`. A cordon or
/// drain still gets this hub's outbound exclusion, the safe side; an uncordon changes nothing here.
fn unknown_drain_outcome(
    host: &Host,
    node_id: &str,
    action: MachineDrainAction,
    message: &str,
) -> SurfaceResult {
    let excluded = matches!(
        action,
        MachineDrainAction::Cordon | MachineDrainAction::Drain
    ) && matches!(
        apply_local_drain_action(host, node_id, action),
        SurfaceResult::Ok { .. }
    );
    let local = if excluded {
        " Until then this host does not place work there."
    } else {
        ""
    };
    SurfaceResult::err(
        ErrorCode::UnknownOutcome,
        "unknown_outcome",
        format!(
            "The request reached the machine but no answer came back ({}), so it may or may not have changed its drain state.{local} Read host.status for its drainState before trying again.",
            clamp_message(message)
        ),
        true,
    )
}

/// The target applied a fleet-wide drain change: show it on this hub at once and drop this hub's own
/// outbound entry for the machine, which would otherwise mask the target's state.
fn record_fleet_drain(
    host: &Host,
    links: Option<&crate::pen_links::PenLinks>,
    node_id: &str,
    value: &Value,
) -> SurfaceResult {
    let Some(state) = value
        .get("drainState")
        .and_then(Value::as_str)
        .and_then(DrainState::parse)
    else {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "invalid_remote_response",
            "The machine answered without a drain state; read host.status to see its state.",
            false,
        );
    };
    let registry = drain_registry_for_host(host);
    let kept = if registry.state(node_id) != DrainState::Active {
        registry.uncordon(node_id).err()
    } else {
        None
    };
    if let Some(links) = links {
        links.record_target_drain_state(node_id, state);
    }
    host.scheduler().touch();
    let kept_note = kept.map(|err| {
        tracing::warn!(node = %node_id, %err, "could not drop this hub's outbound drain entry");
        err
    });
    if let Some(err) = &kept_note {
        // A restrictive target state agrees with the kept exclusion; an active one does not, and this hub
        // would keep refusing the machine while reporting it active.
        if state.is_accepting_placements() {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "local_exclusion_kept",
                format!(
                    "The machine is {} for the fleet now, but this host could not drop its own earlier exclusion ({err}), so this host still does not place work there. Call machine.uncordon again, or repair this host's drain state store.",
                    state.as_str()
                ),
                true,
            );
        }
    }
    let mut out = json!({
        "nodeId": node_id,
        "drainState": state.as_str(),
        "activeRuns": value.get("activeRuns").cloned().unwrap_or(Value::Null),
        "acceptingPlacements": state.is_accepting_placements(),
        "scope": "fleet",
        "fleetWide": true,
    });
    // Agrees with the target now, but it would outlive a later uncordon from another hub: say so.
    if let Some(err) = kept_note {
        out["localExclusionKept"] = json!(true);
        out["localExclusionMessage"] = json!(clamp_message(&format!(
            "This host could not drop its own earlier exclusion ({err}); it keeps refusing the machine after the fleet resumes it until machine.uncordon succeeds here."
        )));
    }
    SurfaceResult::ok(out)
}

/// The device id a drain call acts on: `host` (device id, Pen node id, unique name or `local`) or
/// `nodeId`; both must name the same machine when both are given.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type, as in remote_settings::resolve_target
pub(crate) fn resolve_drain_node(
    host: &Host,
    node_id: Option<&str>,
    raw_host: Option<&str>,
) -> Result<String, SurfaceResult> {
    let from_host = match raw_host {
        None => None,
        Some(raw) => Some(
            match super::remote_settings::resolve_target(host, Some(raw))? {
                Some(machine) => machine.node_id,
                None => WsHost::this_machine(host)
                    .map(|m| m.node_id)
                    .ok_or_else(|| {
                        SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "machine_identity_unknown",
                            "This machine does not know its own device id yet; try again in a moment.",
                            true,
                        )
                    })?,
            },
        ),
    };
    let resolved = match (node_id, from_host) {
        (Some(id), Some(resolved)) if id != resolved => {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "nodeId and host name different machines; pass one of them.",
                false,
            ));
        }
        (_, Some(resolved)) => resolved,
        (Some(id), None) => id.to_owned(),
        (None, None) => {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Pass nodeId or host to name the machine.",
                false,
            ));
        }
    };
    if !validate_device_id(&resolved) {
        return Err(drain_registry_error_to_surface(
            DrainRegistryError::InvalidNodeId,
        ));
    }
    Ok(resolved)
}

async fn drain_call(
    host: &Host,
    caller: &Caller,
    path: &'static str,
    action: MachineDrainAction,
    node_id: Option<&str>,
    raw_host: Option<&str>,
) -> SurfaceResult {
    let node_id = match resolve_drain_node(host, node_id, raw_host) {
        Ok(id) => id,
        Err(res) => return res,
    };
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, path, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };
    let mut res = set_machine_drain(host, &node_id, action).await;
    if let SurfaceResult::Ok { ref mut value, .. } = res {
        crate::control::redact_host_value(host, value);
    }
    res
}

/// Serialize [RelayTrafficCounters] into a consistent camelCase JSON object.
pub fn relay_telemetry_json(counters: &RelayTrafficCounters) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("bytesIn".into(), json!(counters.bytes_in));
    obj.insert("bytesOut".into(), json!(counters.bytes_out));
    obj.insert("totalBytes".into(), json!(counters.total_bytes()));
    obj.insert(
        "relayedConnections".into(),
        json!(counters.relayed_connections),
    );
    obj.insert(
        "directConnections".into(),
        json!(counters.direct_connections),
    );
    if let Some(ref url) = counters.active_relay_url {
        obj.insert("activeRelayUrl".into(), json!(url));
    }
    Value::Object(obj)
}

// `validate_device_id`, `validate_pen_node_id` and `parse_interest` live in goat2-host-ports (PART_HOT Wave 2
// W2-ports): the CLI validates its arguments with them.
pub use goat2_host_ports::control::machine::*;

fn clean_machine_name(value: &str) -> Option<String> {
    let trimmed = value.trim_matches(is_ecmascript_whitespace);
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > 256
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['\u{2028}', '\u{2029}'])
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// `machine.status`: read local and fleet machine status (read-only; no approval prompt).
pub async fn status(host: &Host, _caller: &Caller, args: MachineStatusArgs) -> SurfaceResult {
    if let Some(ref node_id) = args.node_id
        && !validate_device_id(node_id)
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }

    observe_local_active_runs(host);

    let this_machine = WsHost::this_machine(host);
    let (mut machines, mut alerts) = match WsHost::fleet(host) {
        Some(Ok(snapshot)) => (snapshot.machines, snapshot.alerts),
        Some(Err(reason)) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "fleet_unavailable",
                crate::control::redact_host_text(host, &reason),
                true,
            );
        }
        None => (Vec::new(), host.mesh_state().identity_alerts().list()),
    };

    if let Some(ref target) = args.node_id {
        machines.retain(|m| m.status.machine.node_id == *target);
        alerts.retain(|a| {
            a.machine.node_id == *target || a.holder.as_ref().is_some_and(|h| h.node_id == *target)
        });
        if machines.is_empty() {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "machine_not_found",
                format!("Machine '{target}' was not found."),
                false,
            );
        }
    }

    let pen_links = host.mesh_state().pen_links();
    let local_node_id = this_machine.as_ref().map(|m| m.node_id.clone());

    let projected_machines: Vec<Value> = machines
        .into_iter()
        .map(|machine| {
            let node_id = machine.status.machine.node_id.clone();
            let hidden = machine.status.hidden == Some(true);
            let drain_state = machine_drain_state(host, &node_id);
            let relay = pen_links.as_ref().map(|links| {
                if local_node_id.as_deref() == Some(node_id.as_str()) {
                    links.aggregate_relay_counters()
                } else {
                    links.relay_counters_for_device(&node_id)
                }
            });
            let telemetry = project_fleet_machine_telemetry(&machine, drain_state, relay);
            let mut val = serde_json::to_value(&telemetry.machine).unwrap_or(Value::Null);
            if let Value::Object(ref mut obj) = val {
                obj.insert("drainState".into(), json!(telemetry.drain_state.as_str()));
                if hidden {
                    obj.insert("hidden".into(), json!(true));
                }
                if let Some(ref counters) = telemetry.relay {
                    obj.insert("relayTelemetry".into(), relay_telemetry_json(counters));
                }
            }
            val
        })
        .collect();

    let mut out_map = serde_json::Map::new();
    out_map.insert("thisMachine".into(), json!(this_machine));
    out_map.insert("machines".into(), Value::Array(projected_machines));
    out_map.insert("alerts".into(), json!(alerts));
    if let Some(ref links) = pen_links {
        out_map.insert(
            "relayTelemetry".into(),
            relay_telemetry_json(&links.aggregate_relay_counters()),
        );
    }
    let mut out = Value::Object(out_map);
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.connect`: open a machine connection via `OpenMachine` and optionally apply
/// `SetMachineInterest`.
pub async fn connect(host: &Host, caller: &Caller, args: MachineConnectArgs) -> SurfaceResult {
    const PATH: &str = "machine.connect";

    if !validate_device_id(&args.node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }
    let cleaned_name = match args.name.as_deref() {
        Some(raw) => match clean_machine_name(raw) {
            Some(name) => Some(name),
            None => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_machine_name",
                    "Machine name must be non-empty, at most 256 UTF-16 units, and contain no control characters.",
                    false,
                );
            }
        },
        None => None,
    };
    let parsed_interest = match args.interest.as_deref() {
        Some(raw) => match parse_interest(raw) {
            Some(level) => Some(level),
            None => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_interest",
                    "interest must be one of: focus, visible, summary.",
                    false,
                );
            }
        },
        None => None,
    };

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let resolved_name = cleaned_name
        .or_else(|| {
            WsHost::this_machine(host)
                .filter(|m| m.node_id == args.node_id)
                .map(|m| m.name)
        })
        .or_else(|| {
            WsHost::fleet(host)
                .and_then(Result::ok)
                .and_then(|snapshot| {
                    snapshot
                        .machines
                        .into_iter()
                        .find(|m| m.status.machine.node_id == args.node_id)
                        .map(|m| m.status.machine.name)
                })
        })
        .unwrap_or_else(|| args.node_id.clone());

    let machine = MachineRef {
        node_id: args.node_id.clone(),
        name: resolved_name,
    };

    let open_frame = ClientFrame::OpenMachine {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(
            caller,
            PATH,
            &format!("{}:open", args.client_request_id),
        ),
        machine: machine.clone(),
    };
    if let Err(error) = WsHost::command(host, open_frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    if let Some(level) = parsed_interest.clone() {
        let interest_frame = ClientFrame::SetMachineInterest {
            req_id: "mcp".to_owned(),
            client_request_id: crate::control::command_key(
                caller,
                PATH,
                &format!("{}:interest", args.client_request_id),
            ),
            machine: machine.clone(),
            level,
        };
        if let Err(error) = WsHost::command(host, interest_frame).await {
            return crate::control::command_error_to_surface(host, error);
        }
    }

    let mut out = json!({
        "connected": true,
        "machine": machine,
        "interest": parsed_interest,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.trust`: trust a changed machine identity via `TrustMachine`.
pub async fn trust(host: &Host, caller: &Caller, args: MachineTrustArgs) -> SurfaceResult {
    const PATH: &str = "machine.trust";

    if !validate_pen_node_id(&args.pen_node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_pen_node_id",
            "penNodeId must be 26 lowercase base32 characters (a-z, 2-7).",
            false,
        );
    }
    if !validate_device_id(&args.device_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_device_id",
            "deviceId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }

    let target = format!("{}:{}", args.pen_node_id, args.device_id);
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, Some(&target))
            .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let frame = ClientFrame::TrustMachine {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        pen_node_id: args.pen_node_id.clone(),
        device_id: args.device_id.clone(),
    };
    if let Err(error) = WsHost::command(host, frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let mut out = json!({
        "trusted": true,
        "penNodeId": args.pen_node_id,
        "deviceId": args.device_id,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.forget`: forget a bound remote machine via `ForgetMachine`.
pub async fn forget(host: &Host, caller: &Caller, args: MachineForgetArgs) -> SurfaceResult {
    const PATH: &str = "machine.forget";

    if !validate_device_id(&args.node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }

    let target = Some(args.node_id.as_str());
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, target).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };
    let key = crate::control::command_key(caller, PATH, &args.client_request_id);
    forget_authorized(host, &args.node_id, key).await
}

/// Unlinks a machine and retires its control record. The caller holds the approval.
pub async fn forget_authorized(
    host: &Host,
    node_id: &str,
    client_request_id: String,
) -> SurfaceResult {
    let frame = ClientFrame::ForgetMachine {
        req_id: "mcp".to_owned(),
        client_request_id,
        node_id: node_id.to_owned(),
    };
    if let Err(error) = WsHost::command(host, frame).await {
        // A retry after the binding was durably forgotten must still be
        // able to retire the control record. Never mask a failed write.
        let absent = error.reason == "machine_not_found"
            && host.mesh_state().with_pen_links(|links| {
                links.is_some_and(|links| {
                    links.bindings_readable() && !links.is_bound_device(node_id)
                })
            });
        if !absent {
            return crate::control::command_error_to_surface(host, error);
        }
    }

    let record = super::decommission::forget_control(host, node_id, true).await;
    let mut out = json!({
        "controlRecord": record,
        "controlRecordRemoved": matches!(record, "removed" | "not_member"),
        "forgotten": true,
        "nodeId": node_id,
    });
    if record == "error" {
        out["retryHint"] = json!(
            "The binding was forgotten. Retry machine.forget when the control leader is available."
        );
    }
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.cordon`: cordon a machine so it refuses new placements while preserving running work; a bound
/// remote machine cordons itself and every hub sees it (#4438).
pub async fn cordon(host: &Host, caller: &Caller, args: MachineCordonArgs) -> SurfaceResult {
    drain_call(
        host,
        caller,
        "machine.cordon",
        MachineDrainAction::Cordon,
        args.node_id.as_deref(),
        args.host.as_deref(),
    )
    .await
}

/// `machine.uncordon`: return a cordoned, draining or drained machine to active placement admission
/// (the reverse of cordon and drain, fleet-wide for a bound remote machine).
pub async fn uncordon(host: &Host, caller: &Caller, args: MachineUncordonArgs) -> SurfaceResult {
    drain_call(
        host,
        caller,
        "machine.uncordon",
        MachineDrainAction::Uncordon,
        args.node_id.as_deref(),
        args.host.as_deref(),
    )
    .await
}

/// `machine.drain`: transition a machine into draining (or drained if zero runs are active); a bound
/// remote machine drains itself and every hub sees it (#4438).
pub async fn drain(host: &Host, caller: &Caller, args: MachineDrainArgs) -> SurfaceResult {
    drain_call(
        host,
        caller,
        "machine.drain",
        MachineDrainAction::Drain,
        args.node_id.as_deref(),
        args.host.as_deref(),
    )
    .await
}

/// `machine.complete_drain`: finalize draining once zero active runs remain.
pub async fn complete_drain(
    host: &Host,
    caller: &Caller,
    args: MachineCompleteDrainArgs,
) -> SurfaceResult {
    drain_call(
        host,
        caller,
        "machine.complete_drain",
        MachineDrainAction::CompleteDrain,
        args.node_id.as_deref(),
        args.host.as_deref(),
    )
    .await
}
