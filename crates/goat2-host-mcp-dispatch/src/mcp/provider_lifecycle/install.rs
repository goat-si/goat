//! `provider.install` handler (`start | status | cancel | update | remove`) across local and Pen 2
//! remote hosts, supporting all built-in 3-OS install recipes and `acpRegistry` managed agents.

use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, MachineRef, ProviderInstallPhase, ProviderInstallState, ProviderInstanceId,
    ServerProviderEntry,
};
use goat2_host_ports::mcp::provider_lifecycle::{MAX_INSTALL_WAIT_MS, ProviderInstallArgs};
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult, WsHost};
use crate::core::Host;

use super::audit_lifecycle;

fn is_install_running(phase: &ProviderInstallPhase) -> bool {
    matches!(
        phase,
        ProviderInstallPhase::Downloading
            | ProviderInstallPhase::Extracting
            | ProviderInstallPhase::Verifying
    )
}

fn project_install(
    host: &Host,
    instance_id: &str,
    driver: &str,
    installed: bool,
    state: Option<&ProviderInstallState>,
    machine: Option<&MachineRef>,
) -> Value {
    let mut out = json!({
        "instanceId": instance_id,
        "driver": driver,
        "installed": installed,
        "phase": state.map_or(ProviderInstallPhase::Idle, |s| s.phase.clone()),
        "operationId": state.and_then(|s| s.operation_id.clone()),
        "version": state.and_then(|s| s.installed_version.clone().or_else(|| s.version.clone())),
        "canRemove": state.is_some_and(|s| s.can_remove),
        "message": state.and_then(|s| s.message.clone()),
    });
    if let Some(m) = machine
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("machine".to_owned(), json!(m));
    }
    crate::control::redact_host_value(host, &mut out);
    out
}

#[allow(
    clippy::result_large_err,
    reason = "SurfaceResult is the crate-wide MCP response envelope returned by handlers"
)]
fn find_entry<'a>(
    entries: &'a [ServerProviderEntry],
    instance_id: &str,
) -> Result<&'a ServerProviderEntry, SurfaceResult> {
    entries
        .iter()
        .find(|e| e.instance_id.as_str() == instance_id)
        .ok_or_else(|| {
            SurfaceResult::err(
                ErrorCode::NotFound,
                "provider_not_found",
                format!("Provider instance '{instance_id}' was not found."),
                false,
            )
        })
}

async fn fetch_entries(
    host: &Host,
    remote: Option<&MachineRef>,
) -> Result<(Vec<ServerProviderEntry>, Option<MachineRef>), SurfaceResult> {
    if let Some(remote) = remote {
        let (entries, machine) =
            crate::control::remote_settings::fetch_remote_providers(host, remote).await?;
        Ok((entries, Some(machine)))
    } else {
        let Some(entries) = host
            .providers_ready(crate::providers::FIRST_LIST_WAIT)
            .await
        else {
            return Err(SurfaceResult::err(
                ErrorCode::Unavailable,
                "providers_unavailable",
                "Provider checks are still running; call again in a minute.",
                true,
            ));
        };
        Ok((entries, None))
    }
}

async fn execute_frame(
    host: &Host,
    remote: Option<&MachineRef>,
    frame: ClientFrame,
) -> Result<(Option<ProviderInstallState>, Option<MachineRef>), SurfaceResult> {
    if let Some(remote) = remote {
        let (value, machine) =
            crate::control::remote_settings::call_remote(host, remote, frame).await?;
        let state = value
            .get("installState")
            .and_then(|v| serde_json::from_value::<ProviderInstallState>(v.clone()).ok());
        Ok((state, Some(machine)))
    } else {
        let value = WsHost::command(host, frame)
            .await
            .map_err(|e| crate::control::command_error_to_surface(host, e))?;
        Ok((value.install_state.map(|state| *state), None))
    }
}

pub(super) async fn handle_install(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    const PATH: &str = "provider.install";
    let decoded: ProviderInstallArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                err.to_string(),
                false,
            );
        }
    };
    let action = decoded.action.as_deref().unwrap_or("start");
    // A cancelled install leaves a program half written.
    if action != "status"
        && let Some(refused) = super::refused_by_fence()
    {
        return refused;
    }
    let wait_ms = decoded.wait_ms.unwrap_or(0).min(MAX_INSTALL_WAIT_MS);
    let target =
        match crate::control::remote_settings::resolve_target(host, decoded.host.as_deref()) {
            Ok(t) => t,
            Err(res) => return res,
        };

    if action == "status" {
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let (entries, machine) = match fetch_entries(host, target.as_ref()).await {
                Ok(v) => v,
                Err(res) => return res,
            };
            let entry = match find_entry(&entries, &decoded.instance_id) {
                Ok(e) => e,
                Err(res) => return res,
            };
            let running = entry
                .install
                .as_ref()
                .is_some_and(|s| is_install_running(&s.phase));
            if !running || Instant::now() >= deadline {
                return SurfaceResult::ok(project_install(
                    host,
                    entry.instance_id.as_str(),
                    &entry.driver,
                    entry.probe.installed,
                    entry.install.as_ref(),
                    machine.as_ref(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    let (entries, actual_machine) = match fetch_entries(host, target.as_ref()).await {
        Ok(v) => v,
        Err(res) => return res,
    };
    let entry = match find_entry(&entries, &decoded.instance_id) {
        Ok(e) => e.clone(),
        Err(res) => return res,
    };

    let gate_target = match (action, actual_machine.as_ref()) {
        ("remove", Some(m)) => Some(format!(
            "remove:instance:{}|{}",
            decoded.instance_id,
            crate::control::remote_settings::gate_target(m)
        )),
        ("remove", None) => Some(format!("remove:instance:{}", decoded.instance_id)),
        (_, Some(m)) => Some(crate::control::remote_settings::gate_target(m)),
        (_, None) => None,
    };
    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        gate_target.as_deref(),
    )
    .await
    {
        Ok(g) => g,
        Err(res) => return res,
    };

    let key = crate::control::command_key(caller, PATH, &decoded.client_request_id);
    let frame = if entry.driver == "acpRegistry" {
        let Some(agent_id) = entry.acp_agent_id.clone() else {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "missing_acp_agent_id",
                "ACP Registry instance has no acpAgentId.",
                false,
            );
        };
        match action {
            "start" | "update" => ClientFrame::PrepareAcpRegistryAgent {
                req_id: "mcp".to_owned(),
                client_request_id: key,
                agent_id,
                machine: None,
            },
            "remove" => ClientFrame::UninstallAcpRegistryManagedBinary {
                req_id: "mcp".to_owned(),
                client_request_id: key,
                agent_id,
                machine: None,
            },
            _ => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "unsupported_action",
                    "ACP Registry agents support start, status, update, and remove.",
                    false,
                );
            }
        }
    } else {
        let id = ProviderInstanceId::new(decoded.instance_id.clone());
        match action {
            "start" => ClientFrame::ProviderInstallStart {
                req_id: "mcp".to_owned(),
                client_request_id: key,
                instance_id: id,
                machine: None,
            },
            "cancel" => ClientFrame::ProviderInstallCancel {
                req_id: "mcp".to_owned(),
                client_request_id: key,
                instance_id: id,
                operation_id: decoded.operation_id.clone().unwrap_or_default(),
                machine: None,
            },
            "update" => ClientFrame::UpdateProvider {
                req_id: "mcp".to_owned(),
                client_request_id: key,
                instance_id: id,
                machine: None,
            },
            "remove" => ClientFrame::ProviderInstallRemove {
                req_id: "mcp".to_owned(),
                client_request_id: key,
                instance_id: id,
                machine: None,
            },
            _ => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_action",
                    "action must be start, status, cancel, update, or remove",
                    false,
                );
            }
        }
    };

    let (mut install_state, machine) =
        match execute_frame(host, actual_machine.as_ref(), frame).await {
            Ok(v) => v,
            Err(res) => {
                audit_lifecycle(
                    host,
                    caller,
                    PATH,
                    actual_machine.as_ref(),
                    &decoded.instance_id,
                    "error",
                    json!({ "installAction": action, "driver": entry.driver }),
                );
                return res;
            }
        };
    drop(_fenced);

    if wait_ms > 0
        && install_state
            .as_ref()
            .is_some_and(|s| is_install_running(&s.phase))
    {
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if let Ok((latest, _)) = fetch_entries(host, actual_machine.as_ref()).await
                && let Ok(e) = find_entry(&latest, &decoded.instance_id)
                && let Some(st) = &e.install
            {
                install_state = Some(st.clone());
                if !is_install_running(&st.phase) {
                    break;
                }
            }
        }
    }

    audit_lifecycle(
        host,
        caller,
        PATH,
        machine.as_ref().or(actual_machine.as_ref()),
        &decoded.instance_id,
        "ok",
        json!({ "installAction": action, "driver": entry.driver }),
    );
    SurfaceResult::ok(project_install(
        host,
        &decoded.instance_id,
        &entry.driver,
        entry.probe.installed
            || install_state
                .as_ref()
                .is_some_and(|s| s.phase == ProviderInstallPhase::Succeeded),
        install_state.as_ref(),
        machine.as_ref().or(actual_machine.as_ref()),
    ))
}
