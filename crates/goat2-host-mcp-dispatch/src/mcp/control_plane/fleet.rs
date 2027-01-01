//! The fleet preflight of a plan that names a linked machine: which of its machines can take it now, and in which order
//! its steps go out.

use std::collections::{BTreeMap, HashMap};

use futures_util::future::join_all;
use goat2_contracts::{ActionPlan, ControlAction, ControlFrame, MachineState};
use goat2_host_peer::peer::{
    MESH_CAP_MULTI_ACCOUNT_SETTINGS, MESH_CAP_UI_BOT_MEMORY_RESET, MESH_CAP_UI_REMOTE_BOTS,
    MESH_CAP_UI_REMOTE_COMPUTER_USE, MESH_CAP_UI_REMOTE_DEVICES, MESH_CAP_UI_REMOTE_FLEET_ROUTING,
    MESH_CAP_UI_REMOTE_MCP_EDIT, MESH_CAP_UI_REMOTE_PROVIDER_FLOWS,
    MESH_CAP_UI_REMOTE_PROVIDER_SETUP, MESH_CAP_UI_REMOTE_SETTINGS, MESH_CAP_UI_REMOTE_SKILLS_MCP,
    MESH_CAP_UI_REMOTE_STORAGE, MESH_CAP_UI_WATCH_POLICY,
};
use serde_json::json;

use super::Refused;
use super::resolve::Resolved;
use crate::api::{ErrorCode, SurfaceError};
use crate::control::preflight::{
    FleetPreflightReport, HostReadiness, HostSnapshot, PlanBlock, PreflightRequest, ProtocolRange,
    RequiredAction, evaluate, known_fleet,
};
use crate::core::Host;

/// What a step needs from the linked machine it runs on.
fn required(node_id: &str, action: &ControlAction, control: &str) -> RequiredAction {
    let (capability, needs_idle) = match action {
        ControlAction::SetDefaultAccount { .. } => (MESH_CAP_MULTI_ACCOUNT_SETTINGS, false),
        ControlAction::UpdateSetting(update) => match update.key() {
            "mcpServers" => (MESH_CAP_UI_REMOTE_MCP_EDIT, false),
            "tailscaleProxyRouting" | "cliProxyEnabled" | "cliProxyEndpoint" => {
                (MESH_CAP_UI_REMOTE_FLEET_ROUTING, false)
            }
            "remoteLiveAccess" => (goat2_contracts::LIVE_ACCESS_CAPABILITY, false),
            "pullRequestWatchPolicy" => (MESH_CAP_UI_WATCH_POLICY, false),
            _ => (MESH_CAP_UI_REMOTE_SETTINGS, false),
        },
        ControlAction::EnsureProviderAccount { .. } => (MESH_CAP_UI_REMOTE_SETTINGS, false),
        ControlAction::InvokeControlFrame { frame } => match frame {
            ControlFrame::RemoveMcpServer { .. } => (MESH_CAP_UI_REMOTE_SKILLS_MCP, false),
            ControlFrame::DeleteBot { .. } => (MESH_CAP_UI_REMOTE_BOTS, true),
            // Its turns end with the account.
            ControlFrame::DeleteProviderInstance { .. } => (MESH_CAP_UI_REMOTE_SETTINGS, true),
            ControlFrame::SetMachineEnabled { .. }
            | ControlFrame::ForgetMachine { .. }
            | ControlFrame::DeleteThread { .. } => (MESH_CAP_UI_REMOTE_SETTINGS, false),
            ControlFrame::Listed(listed) => match listed.id() {
                "patch_provider_accounts" => (MESH_CAP_MULTI_ACCOUNT_SETTINGS, false),
                "provider_install_start" => (MESH_CAP_UI_REMOTE_PROVIDER_SETUP, false),
                "provider_auth_logout" => (MESH_CAP_UI_REMOTE_PROVIDER_SETUP, true),
                "provider_auth_start" | "update_provider" => {
                    (MESH_CAP_UI_REMOTE_PROVIDER_FLOWS, false)
                }
                "provider_install_remove" => (MESH_CAP_UI_REMOTE_PROVIDER_FLOWS, true),
                "upsert_mcp_server" => (MESH_CAP_UI_REMOTE_MCP_EDIT, false),
                "patch_mcp_server" => (MESH_CAP_UI_REMOTE_SKILLS_MCP, false),
                "fleet_routing" => (MESH_CAP_UI_REMOTE_FLEET_ROUTING, false),
                "device_settings" => (MESH_CAP_UI_REMOTE_DEVICES, false),
                "computer_use_install_driver" => (MESH_CAP_UI_REMOTE_COMPUTER_USE, false),
                "reset_bot_memory" => (MESH_CAP_UI_BOT_MEMORY_RESET, true),
                "run_storage_cleanup" => (MESH_CAP_UI_REMOTE_STORAGE, false),
                _ => (MESH_CAP_UI_REMOTE_SETTINGS, false),
            },
        },
    };
    RequiredAction {
        path: control.to_owned(),
        capability: Some(capability.to_owned()),
        needs_idle,
        on: Some(node_id.to_owned()),
    }
}

/// Asks the plan's linked machines for their status and checks them. None for a plan that stays on this machine. Without
/// Pen links a host has no linked machine to name, except through the dialer a test puts in, which reports no status.
pub(super) async fn check(host: &Host, resolved: &Resolved) -> Option<FleetPreflightReport> {
    if resolved.machines.is_empty() {
        return None;
    }
    let links = host.mesh_state().pen_links_expect()?;
    // A machine that does not answer keeps its old status, and the check sees that it is old or not online.
    let asked = resolved.machines.keys().map(|id| {
        let links = links.clone();
        async move { links.fetch_host_status(id).await.is_ok() }
    });
    join_all(asked).await;
    let steps = resolved.plan.steps().iter().zip(&resolved.risks);
    let request = PreflightRequest {
        risk: resolved.approval_class(),
        actions: steps
            .filter_map(|(step, class)| {
                let node_id = step.host.as_deref()?;
                Some(required(node_id, &step.action, class.control.id))
            })
            .collect(),
        // A plan names its machines. Leaving one out in silence would report half a change as a whole one.
        require_every_host: true,
    };
    let here = resolved.plan.steps().iter().any(|step| step.host.is_none());
    let mut fleet = known_fleet(host);
    fleet.retain(|machine| {
        (machine.is_local && here) || resolved.machines.contains_key(&machine.node_id)
    });
    for (id, machine) in &resolved.machines {
        if !fleet.iter().any(|known| known.node_id == *id) {
            fleet.push(HostSnapshot {
                node_id: id.clone(),
                name: machine.name.clone(),
                is_local: false,
                state: MachineState::Offline,
                hold: None,
                reported: None,
            });
        }
    }
    Some(evaluate(&request, &fleet, ProtocolRange::of_this_host()))
}

/// Refuses a plan the preflight blocks. Nothing was sent.
pub(super) fn refuse_blocked(report: Option<&FleetPreflightReport>) -> Result<(), Refused> {
    let Some((report, blocked)) = report.and_then(|r| Some((r, r.blocked?))) else {
        return Ok(());
    };
    let held = report
        .hosts
        .iter()
        .find_map(|host| host.remediation.as_ref());
    let message = match (blocked, held) {
        (PlanBlock::HostNotReady | PlanBlock::NoReadyHost, Some(held)) => {
            format!("The plan did not run. {}", held.message)
        }
        _ => "The plan did not run. None of its machines reports normal load and disk space, and a change like this goes to a healthy machine first.".to_owned(),
    };
    let error = SurfaceError::new(
        ErrorCode::FailedPrecondition,
        "preflight_blocked",
        message,
        false,
    )
    .with_details(json!({ "preflight": report }));
    Err(Box::new(error.into()))
}

/// Why a machine of the plan cannot take it, by machine id.
pub(super) fn held(report: Option<&FleetPreflightReport>) -> HashMap<&str, &'static str> {
    let hosts = report.into_iter().flat_map(|report| &report.hosts);
    hosts
        .filter_map(|host| {
            let reason = match host.readiness {
                HostReadiness::Ready => return None,
                HostReadiness::RemoteOutdated => "remote_outdated",
                HostReadiness::Offline => "offline",
                HostReadiness::Busy => "busy",
                HostReadiness::MissingCapability => "missing_capability",
            };
            Some((host.node_id.as_str(), reason))
        })
        .collect()
}

/// Which steps go out together, by index: wave after wave of the preflight, and inside a wave in the plan's own order.
pub(super) fn order(plan: &ActionPlan, report: Option<&FleetPreflightReport>) -> Vec<Vec<usize>> {
    let Some(report) = report.filter(|report| report.waves.len() > 1) else {
        return plan.batches();
    };
    let waves: BTreeMap<&str, usize> = (report.waves.iter().enumerate())
        .flat_map(|(n, wave)| wave.iter().map(move |id| (id.as_str(), n)))
        .collect();
    let local = report.hosts.iter().find(|host| host.is_local);
    let wave_of = |index: &usize| {
        let id = (plan.steps()[*index].host.as_deref()).or(local.map(|l| l.node_id.as_str()));
        id.and_then(|id| waves.get(id))
            .copied()
            .unwrap_or(usize::MAX)
    };
    let mut indexes: Vec<usize> = (0..plan.steps().len()).collect();
    indexes.sort_by_key(wave_of);
    let mut batches: Vec<Vec<usize>> = Vec::new();
    for wave in indexes.chunk_by(|a, b| wave_of(a) == wave_of(b)) {
        batches.extend(
            wave.chunks(usize::from(plan.max_parallel()))
                .map(<[usize]>::to_vec),
        );
    }
    batches
}
