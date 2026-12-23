//! Shared Pen 2 target resolution and peer RPC helpers for MCP `environment.settings_*` and
//! `provider.*` tools (`MESH_CAP_UI_REMOTE_SETTINGS`, `PeerCapability::ManageSettings`).

use goat2_contracts::{
    ClientFrame, HostSettings, MachineRef, ProviderAccountEdit, ProviderAccounts, ProviderCodeMode,
    ProviderInstanceId, ServerProviderEntry,
};
use serde::Deserialize;
use serde_json::Value;

use crate::api::{ErrorCode, SurfaceResult, WsHost};
use crate::core::Host;
use crate::pen_links::PeerStatusError;

/// Display label for a remote machine, clamped and stripped of control characters for safe use in
/// approval prompts and error messages.
pub fn safe_machine_label(machine: &MachineRef) -> String {
    let raw = machine.name.trim();
    let base = if raw.is_empty() {
        machine.node_id.trim()
    } else {
        raw
    };
    base.chars().filter(|c| !c.is_control()).take(128).collect()
}

/// Encodes a remote machine into the `GatePolicy::for_call` target format (`host:<nodeId>:<label>`),
/// isolating remote `settings.write` approval grants per target machine.
pub fn gate_target(machine: &MachineRef) -> String {
    let id: String = machine
        .node_id
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != ':')
        .take(128)
        .collect();
    let label = safe_machine_label(machine);
    format!("host:{id}:{label}")
}

/// Resolves an optional MCP `host` parameter to `None` (local host) or `Some(MachineRef)`
/// (authorized remote Pen 2 peer). Refuses invalid, ambiguous, or unknown targets before
/// authorization or key reservation.
#[allow(clippy::result_large_err)]
pub fn resolve_target(
    host: &Host,
    raw_host: Option<&str>,
) -> Result<Option<MachineRef>, SurfaceResult> {
    let Some(raw) = raw_host else {
        return Ok(None);
    };
    let target = raw.trim();
    if target.is_empty()
        || target.encode_utf16().count() > 256
        || target.chars().any(char::is_control)
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_arguments",
            "host must be a non-empty machine identifier",
            false,
        ));
    }
    let local_machine = WsHost::this_machine(host);
    if target.eq_ignore_ascii_case("local")
        || local_machine.as_ref().is_some_and(|m| m.node_id == target)
    {
        return Ok(None);
    }
    let local_name_match = local_machine
        .as_ref()
        .is_some_and(|m| !m.name.trim().is_empty() && m.name.trim().eq_ignore_ascii_case(target));

    let links = host.mesh_state().pen_links_expect();
    if let Some(links) = links {
        let (_pen_node_id, device_id) = match links.resolve_host_target(target) {
            Ok((pen_node_id, device_id)) => {
                if local_name_match && pen_node_id != target && device_id != target {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "ambiguous_host",
                        "More than one machine (including this machine) matches that name; pass the device id or 'local'",
                        false,
                    ));
                }
                (pen_node_id, device_id)
            }
            Err(PeerStatusError::NotFound) => {
                if local_name_match {
                    return Ok(None);
                }
                return Err(SurfaceResult::err(
                    ErrorCode::NotFound,
                    "machine_not_found",
                    "No authorized remote machine matches the requested host",
                    false,
                ));
            }
            Err(PeerStatusError::Ambiguous) => {
                return Err(SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "ambiguous_host",
                    "More than one machine matches that name; pass the device id",
                    false,
                ));
            }
            Err(_) => {
                return Err(SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "remote_hosts_unavailable",
                    "Remote host lookup failed",
                    true,
                ));
            }
        };
        let name = links
            .bound_members()
            .into_iter()
            .find(|(_, d, _)| d == &device_id)
            .map(|(_, _, name)| name)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| device_id.clone());
        return Ok(Some(MachineRef {
            node_id: device_id,
            name,
        }));
    }

    // Fallback for hosts with an injected PeerDialer (tests without live PenLinks).
    let Some(dialer) = WsHost::peer_dialer(host) else {
        if local_name_match {
            return Ok(None);
        }
        return Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "remote_hosts_unavailable",
            "Remote machines over Pen 2 are not available on this host",
            false,
        ));
    };
    // Check ambiguity across bound peers and local display name before resolving by name.
    let mut exact_remote: Option<MachineRef> = None;
    let mut name_matches: Vec<MachineRef> = Vec::new();
    for peer_node_id in dialer.bound_peers() {
        let Some((device_id, name)) = dialer.bound_peer_identity(&peer_node_id) else {
            continue;
        };
        let display = if name.trim().is_empty() {
            device_id.clone()
        } else {
            name.clone()
        };
        if peer_node_id == target || device_id == target {
            exact_remote = Some(MachineRef {
                node_id: device_id,
                name: display,
            });
            break;
        }
        if !name.trim().is_empty() && name.trim().eq_ignore_ascii_case(target) {
            name_matches.push(MachineRef {
                node_id: device_id,
                name: display,
            });
        }
    }
    if let Some(matched) = exact_remote {
        return Ok(Some(matched));
    }
    if local_name_match {
        if !name_matches.is_empty() {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "ambiguous_host",
                "More than one machine (including this machine) matches that name; pass the device id or 'local'",
                false,
            ));
        }
        return Ok(None);
    }
    if name_matches.len() > 1 {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "ambiguous_host",
            "More than one remote machine matches that name; pass the device id",
            false,
        ));
    }
    if let Some(matched) = name_matches.pop() {
        return Ok(Some(matched));
    }
    if let Some((device_id, name)) = dialer.bound_peer_identity(target) {
        return Ok(Some(MachineRef {
            node_id: device_id,
            name,
        }));
    }
    if let Some(pen_node_id) = dialer.resolve_ui_device(target) {
        let name = dialer
            .bound_peer_identity(&pen_node_id)
            .map(|(_, n)| n)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| target.to_owned());
        return Ok(Some(MachineRef {
            node_id: target.to_owned(),
            name,
        }));
    }
    Ok(Some(MachineRef {
        node_id: target.to_owned(),
        name: target.to_owned(),
    }))
}

fn map_remote_error(host: &Host, mut error: goat2_contracts::CommandError) -> SurfaceResult {
    // `ui_remote_settings` maps pre-send dial/handshake failures (and non-mutating stream drops)
    // to `"remote_unreachable"` for the UI; MCP keyed settlement classifies `"peer_unreachable"`
    // as `before(Unavailable)` so `clientRequestId` is released cleanly instead of locked.
    // Post-send mutating drops arrive as `"unknown_outcome"` and stay locked (`Settle::Unknown`).
    if error.reason == "remote_unreachable" {
        error.reason = "peer_unreachable".to_owned();
    }
    crate::control::command_error_to_surface(host, error)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteProviderPatchReply {
    enabled: bool,
    code_mode: ProviderCodeMode,
}

/// Applies a target-side partial patch (`enabled` and/or `code_mode`) to an existing provider
/// instance on `target`, preserving target-authoritative `driver`, `acp_agent_id`, `display_name`,
/// secrets, and unrelated config keys.
pub(crate) async fn patch_remote_provider_instance(
    host: &Host,
    target: &MachineRef,
    client_request_id: String,
    instance_id: ProviderInstanceId,
    enabled: Option<bool>,
    code_mode: Option<ProviderCodeMode>,
) -> Result<(bool, ProviderCodeMode, MachineRef), SurfaceResult> {
    let (value, machine) = crate::mcp::remote_dispatch::ui_remote_patch_provider_instance(
        host,
        target,
        client_request_id,
        instance_id,
        enabled,
        code_mode,
    )
    .await
    .map_err(|err| map_remote_error(host, err))?;
    let reply: RemoteProviderPatchReply = serde_json::from_value(value).map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Internal,
            "invalid_remote_response",
            format!(
                "{} returned an invalid provider patch response",
                safe_machine_label(&machine)
            ),
            false,
        )
    })?;
    Ok((reply.enabled, reply.code_mode, machine))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteAccountsReply {
    provider_accounts: ProviderAccounts,
}

/// Applies one account edit on target, which owns the accounts. A target that does not take account edits is
/// refused with remote_outdated before anything is sent.
pub(crate) async fn patch_remote_provider_accounts(
    host: &Host,
    target: &MachineRef,
    client_request_id: String,
    driver: String,
    edit: ProviderAccountEdit,
) -> Result<ProviderAccounts, SurfaceResult> {
    let (value, machine) = crate::mcp::remote_dispatch::ui_remote_patch_provider_accounts(
        host,
        target,
        client_request_id,
        driver,
        edit,
    )
    .await
    .map_err(|err| map_remote_error(host, err))?;
    let reply: RemoteAccountsReply = serde_json::from_value(value).map_err(|_| {
        // The edit was sent, so it may have been applied.
        SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            format!(
                "{} returned an invalid answer to an account change, which it may have applied",
                safe_machine_label(&machine)
            ),
            false,
        )
    })?;
    Ok(reply.provider_accounts)
}

/// Executes one allowlisted `PeerRpcBody::UiSettings` frame against `target`.
pub async fn call_remote(
    host: &Host,
    target: &MachineRef,
    frame: ClientFrame,
) -> Result<(Value, MachineRef), SurfaceResult> {
    crate::mcp::remote_dispatch::ui_remote_settings(host, target, frame)
        .await
        .map_err(|err| map_remote_error(host, err))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteSettingsSnapshot {
    settings: HostSettings,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteProvidersSnapshot {
    providers: Vec<ServerProviderEntry>,
    #[serde(default)]
    addable_drivers: Option<Vec<String>>,
}

/// Reads current `HostSettings` from `target` over `/mesh/rpc` (`PeerRpcBody::UiSettings`).
pub async fn fetch_remote_settings(
    host: &Host,
    target: &MachineRef,
) -> Result<(HostSettings, MachineRef), SurfaceResult> {
    let (value, machine) = call_remote(
        host,
        target,
        ClientFrame::SubscribeSettings {
            sub_id: "mcp-settings-read".to_owned(),
            machine: None,
        },
    )
    .await?;
    let snapshot: RemoteSettingsSnapshot = serde_json::from_value(value).map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Internal,
            "invalid_remote_response",
            format!(
                "{} returned an invalid settings snapshot",
                safe_machine_label(&machine)
            ),
            false,
        )
    })?;
    Ok((snapshot.settings, machine))
}

/// Reads current `ServerProviderEntry` list and addable drivers from `target` over `/mesh/rpc`.
pub async fn fetch_remote_providers_with_drivers(
    host: &Host,
    target: &MachineRef,
) -> Result<(Vec<ServerProviderEntry>, Option<Vec<String>>, MachineRef), SurfaceResult> {
    let (value, machine) = call_remote(
        host,
        target,
        ClientFrame::SubscribeProviders {
            sub_id: "mcp-providers-read".to_owned(),
            machine: None,
        },
    )
    .await?;
    let snapshot: RemoteProvidersSnapshot = serde_json::from_value(value).map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Internal,
            "invalid_remote_response",
            format!(
                "{} returned an invalid providers snapshot",
                safe_machine_label(&machine)
            ),
            false,
        )
    })?;
    Ok((snapshot.providers, snapshot.addable_drivers, machine))
}

/// Reads current `ServerProviderEntry` list from `target` over `/mesh/rpc`.
pub async fn fetch_remote_providers(
    host: &Host,
    target: &MachineRef,
) -> Result<(Vec<ServerProviderEntry>, MachineRef), SurfaceResult> {
    let (providers, _, machine) = fetch_remote_providers_with_drivers(host, target).await?;
    Ok((providers, machine))
}

/// Refreshes provider probes on `target` over `/mesh/rpc` and returns the refreshed list.
pub(crate) async fn refresh_remote_providers(
    host: &Host,
    target: &MachineRef,
    frame: ClientFrame,
) -> Result<(Vec<ServerProviderEntry>, MachineRef), SurfaceResult> {
    let (value, machine) = call_remote(host, target, frame).await?;
    let snapshot: RemoteProvidersSnapshot = serde_json::from_value(value).map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Internal,
            "invalid_remote_response",
            format!(
                "{} returned an invalid providers refresh response",
                safe_machine_label(&machine)
            ),
            false,
        )
    })?;
    Ok((snapshot.providers, machine))
}

#[cfg(test)]
mod unanswered_read_tests;
