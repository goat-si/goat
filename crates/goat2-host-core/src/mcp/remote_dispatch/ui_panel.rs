//! UI thread panel, settings, projects and provider flows on another machine.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;
use goat2_host_peer::machine_surface::RemoteMachineSurface;
#[cfg(test)]
pub(super) use goat2_host_peer::machine_surface::accepted_rerun_count;
pub(super) use goat2_host_peer::machine_surface::strip_peer_review_hunks;
use goat2_host_ports::mcp::remote_dispatch::panel_frames as panel;

/// Route a person's Files, terminal, or Git/Version Control panel frame to the device bound to
/// its machine id. Preserves the owning host's reply, idempotency, and refusal details.
pub(crate) async fn ui_thread_panel(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    let label = panel::label(machine);
    let mut client =
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
            .await
            .map_err(|error| panel::connection_error(label, None, error))?;
    if client.peer_device_id != machine.node_id {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    if let Err(error) = panel::check_panel(&client, &frame, label) {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(error);
    }
    if panel::is_checkpoint(&frame) {
        client.deadline = tokio::time::Instant::now()
            + host.inner.mesh.remote_dispatch().rpc_timeout() * FILE_RESTORE_DEADLINES;
    }
    let actual_machine = client.peer_machine.clone();
    let include_review_hunks = client.supports_ui_review_hunks
        && matches!(
            frame,
            goat2_contracts::ClientFrame::PullRequestTimeline { .. }
        );
    let reply = panel::PanelReply::prepare(&mut frame)?;
    if let Some(ended) = caller_authority_ended() {
        return Err(ended);
    }
    let answer_by = client.deadline;
    let (response, _, _) = Box::pin(send_peer_rpc(
        client,
        PeerRpcBody::UiThreadPanel {
            frame: Box::new(frame),
            include_review_hunks,
        },
    ))
    .await
    .map_err(|error| {
        let timeout = (tokio::time::Instant::now() >= answer_by)
            .then(|| host.inner.mesh.remote_dispatch().rpc_timeout());
        reply.send_error(label, error, timeout)
    })?;
    reply
        .decode(label, response)
        .map(|value| (value, actual_machine))
}

/// Route a machine-scoped settings or provider frame (`update_settings`, `set_provider_instance`,
/// `delete_provider_instance`, `refresh_providers`, or unary `subscribe_settings` /
/// `subscribe_providers` snapshot) to the bound peer. Never logs secret values.
pub async fn ui_remote_settings(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    if goat2_host_peer::remote_settings::is_provider_flow_frame(&frame) {
        return Box::pin(ui_remote_provider_flow(host, machine, frame)).await;
    }
    // An account edit has its own peer message.
    if let goat2_contracts::ClientFrame::PatchProviderAccounts {
        client_request_id,
        driver,
        edit,
        ..
    } = frame
    {
        return Box::pin(ui_remote_patch_provider_accounts(
            host,
            machine,
            client_request_id,
            driver,
            edit,
        ))
        .await;
    }
    let (mutating, surface) = panel::prepare_settings(machine, &mut frame)?;
    ui_remote_machine_rpc(
        host,
        machine,
        PeerRpcBody::UiSettings {
            frame: Box::new(frame),
        },
        mutating,
        surface,
    )
    .await
}

/// Route a person's Add project frame (`browse_directory`, `open_project_folder`, `create_project`)
/// addressed to another machine of this fleet to that machine (lane RP, owner P0 2026-12-07). The
/// peer must advertise [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_ADD_PROJECT]; an older one is refused
/// here with `remote_outdated` before anything is sent. Never runs the frame on this host.
pub(crate) async fn ui_remote_projects(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
) -> Result<Value, goat2_contracts::CommandError> {
    let mutating = crate::ws::remote_projects::is_mutating_projects_frame(&frame);
    // A projects feed reads one snapshot per request (ui_remote_panels.projects/1).
    let feed = goat2_host_peer::remote_projects::clear_projects_feed_machine(&mut frame);
    if !feed && !crate::ws::remote_projects::clear_projects_machine(&mut frame) {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "Unsupported remote project request",
        ));
    }
    let label = panel::label(machine);
    let mut client =
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
            .await
            .map_err(|error| panel::project_connection_error(label, feed, error))?;
    if client.peer_device_id != machine.node_id {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    if !(if feed {
        client.supports_ui_remote_projects
    } else {
        client.supports_ui_remote_add_project
    }) {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(panel::project_outdated(label, feed));
    }
    if let Some(ended) = caller_authority_ended() {
        return Err(ended);
    }
    let (response, _, _) = Box::pin(send_peer_rpc(
        client,
        PeerRpcBody::UiProjects {
            frame: Box::new(frame),
        },
    ))
    .await
    .map_err(|error| panel::project_send_error(label, mutating, error))?;
    panel::decode_reply(label, "project", response)
}

/// Route a target-side partial provider instance patch (`enabled` and/or `code_mode`) to the bound
/// peer so target-authoritative `driver`, `acpAgentId`, `displayName`, and secrets are preserved.
pub async fn ui_remote_patch_provider_instance(
    host: &Host,
    machine: &MachineRef,
    client_request_id: String,
    instance_id: goat2_contracts::ProviderInstanceId,
    enabled: Option<bool>,
    code_mode: Option<goat2_contracts::ProviderCodeMode>,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    ui_remote_settings_rpc(
        host,
        machine,
        PeerRpcBody::UiPatchProviderInstance {
            client_request_id,
            instance_id,
            enabled,
            code_mode,
        },
        true,
        RemoteMachineSurface::Settings,
    )
    .await
}

/// Send one account edit to the machine that owns the accounts. A machine without
/// [goat2_host_peer::peer::MESH_CAP_MULTI_ACCOUNT_SETTINGS] is refused as remote_outdated before anything is
/// sent. The answer is that machine's CommandValue, with providerAccounts.
pub async fn ui_remote_patch_provider_accounts(
    host: &Host,
    machine: &MachineRef,
    client_request_id: String,
    driver: String,
    edit: goat2_contracts::ProviderAccountEdit,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    ui_remote_settings_rpc(
        host,
        machine,
        PeerRpcBody::UiPatchProviderAccounts {
            client_request_id,
            driver,
            edit,
        },
        true,
        RemoteMachineSurface::ProviderAccounts,
    )
    .await
}

pub(super) async fn ui_remote_settings_rpc(
    host: &Host,
    machine: &MachineRef,
    body: PeerRpcBody,
    mutating: bool,
    surface: RemoteMachineSurface,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    ui_remote_machine_rpc(host, machine, body, mutating, surface).await
}

/// Route a machine-scoped provider step (`provider_install_*`, `provider_auth_*`, the ACP
/// registry frames) to the owning peer (`PeerRpcBody::UiProviderFlow`). The owner runs it with its
/// own CLI, credential store and install folder; only the step's state comes back. An owner without
/// [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PROVIDER_FLOWS] is refused before anything is sent.
/// A `provider_auth_respond` carries what the person typed: it is sent once and never logged.
pub(crate) async fn ui_remote_provider_flow(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    let mutating = goat2_host_peer::remote_settings::is_mutating_provider_flow_frame(&frame);
    if !goat2_host_peer::remote_settings::clear_provider_flow_machine(&mut frame) {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "Unsupported remote provider request",
        ));
    }
    ui_remote_machine_rpc(
        host,
        machine,
        PeerRpcBody::UiProviderFlow {
            frame: Box::new(frame),
        },
        mutating,
        RemoteMachineSurface::ProviderFlows,
    )
    .await
}

pub(super) async fn ui_remote_machine_rpc(
    host: &Host,
    machine: &MachineRef,
    body: PeerRpcBody,
    mutating: bool,
    surface: RemoteMachineSurface,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    let label = panel::label(machine);
    let mut client =
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
            .await
            .map_err(|error| panel::connection_error(label, Some(surface), error))?;
    if client.peer_device_id != machine.node_id {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    if !surface.supported(&client) {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: surface.outdated_message(label),
            retryable: false,
            details: None,
        });
    }
    let actual_machine = client.peer_machine.clone();
    if let Some(ended) = caller_authority_ended() {
        return Err(ended);
    }
    let mut allowed = host.inner.mesh.remote_dispatch().rpc_timeout();
    if surface == RemoteMachineSurface::CodexImport {
        // Reading a large Codex home takes longer than a settings step. A little below the
        // client's own limits (60 s for the list, 180 s for a batch).
        allowed = Duration::from_secs(if mutating { 170 } else { 55 });
        client.deadline = tokio::time::Instant::now() + allowed;
    }
    let answer_by = client.deadline;
    let (response, _, _) = Box::pin(send_peer_rpc(client, body))
        .await
        .map_err(|error| {
            let timeout = (tokio::time::Instant::now() >= answer_by).then_some(allowed);
            panel::settings_send_error(label, surface, mutating, error, timeout)
        })?;
    panel::decode_reply(label, "settings", response).map(|value| (value, actual_machine))
}
