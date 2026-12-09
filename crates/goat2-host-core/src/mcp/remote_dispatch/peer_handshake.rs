//! Opening and handshaking a `/mesh/rpc` peer stream (phase 1, before anything is sent).
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 6); items keep their `remote_dispatch::` paths.

use super::*;

/// Phase 1 (pre-send): open Pen 2 stream, upgrade WS to `/mesh/rpc`, and validate `MeshHello` +
/// `remote_dispatch/1` capability under one single deadline.
///
/// Any error returned here proves NOTHING ran on the remote peer (`peer_unreachable` /
/// `remote_outdated`), so keyed callers cleanly release their `clientRequestId`.
pub(super) async fn open_and_handshake_peer_rpc(
    svc: &RemoteDispatchService,
    host_name: &str,
) -> Result<PeerRpcClient, SurfaceResult> {
    let dialer = svc.current_dialer().ok_or_else(|| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "peer_unreachable",
            format!("Peer host '{host_name}' is unavailable (no Pen 2 dialer configured)"),
            true,
        )
    })?;
    let deadline = tokio::time::Instant::now() + svc.timeout();
    let opened = tokio::time::timeout_at(deadline, dialer.open_rpc_stream(host_name))
        .await
        .map_err(|_| {
            SurfaceResult::err(
                ErrorCode::Unavailable,
                "peer_unreachable",
                format!(
                    "{host_name} did not answer in time: it may be asleep or offline, or its Pen link is down"
                ),
                true,
            )
        })?
        .map_err(RemoteDialError::into_surface)?;

    let peer_node_id = opened.peer_node_id;
    let peer_name = opened.peer_name;
    let expect_device = opened.expect_device;

    let (mut socket, _) = tokio::time::timeout_at(
        deadline,
        tokio_tungstenite::client_async_with_config(
            format!("ws://goat2{PEER_RPC_PATH}"),
            opened.stream,
            Some(ws_config()),
        ),
    )
    .await
    .map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "peer_unreachable",
            format!("GOAT 2 on {peer_name} is not answering: it may be stopped or restarting"),
            true,
        )
    })?
    .map_err(|e| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "peer_unreachable",
            format!(
                "GOAT 2 on {peer_name} is not answering: it may be stopped or restarting ({e})"
            ),
            true,
        )
    })?;

    let hello = tokio::time::timeout_at(
        deadline,
        read_hello(&mut socket, &HelloCheck { expect_device }),
    )
    .await
    .map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "peer_unreachable",
            format!("Timed out waiting for MeshHello from peer '{peer_name}'"),
            true,
        )
    })?
    .map_err(|e| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "peer_unreachable",
            format!("Peer '{peer_name}' handshake failed: {e}"),
            true,
        )
    })?;
    if !hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_REMOTE_DISPATCH)
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), socket.close(None)).await;
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!("Peer '{peer_name}' does not advertise {MESH_CAP_REMOTE_DISPATCH}"),
            false,
        ));
    }

    let supports_lineage = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_REMOTE_DISPATCH_LINEAGE);
    let supports_ui_start = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_UI_START_THREAD);
    let supports_ui_new_thread_options = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_UI_NEW_THREAD_OPTIONS);
    let supports_ui_list_refs = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_UI_LIST_REFS);
    let supports_ui_thread_control = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_UI_THREAD_CONTROL);
    let supports_ui_remote_panels = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_UI_REMOTE_PANELS);
    let supports_ui_remote_settings = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_UI_REMOTE_SETTINGS);
    let supports_ui_mark_read = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_UI_MARK_READ);
    let supports_ui_attachments = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_UI_ATTACHMENTS);
    let supports_ui_thread_commands = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_THREAD_COMMANDS);
    let supports_ui_secret_answers = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_SECRET_ANSWERS);

    Ok(PeerRpcClient {
        socket,
        peer_node_id,
        peer_device_id: hello.machine.node_id.clone(),
        capabilities: hello.hello.capabilities.clone(),
        peer_machine: hello.machine,
        peer_name,
        supports_lineage,
        supports_session_caps: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_REMOTE_DISPATCH_SESSION_CAPS),
        supports_bot_work_kind: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_REMOTE_DISPATCH_BOT_WORK_KIND),
        supports_brain_fence: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE),
        brain: BrainStamp::Unstamped,
        supports_interaction_mode: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_REMOTE_DISPATCH_INTERACTION),
        supports_send_mode: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_REMOTE_SEND_MODE),
        supports_remote_stop: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_REMOTE_STOP),
        supports_remote_cancel: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_REMOTE_CANCEL),
        supports_remote_organize: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_REMOTE_ORGANIZE),
        supports_remote_resend: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_REMOTE_RESEND),
        supports_remote_decisions: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_REMOTE_DECISIONS),
        supports_remote_diagnostics: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_REMOTE_DIAGNOSTICS),
        supports_ui_start,
        supports_ui_start_interaction: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_UI_START_INTERACTION),
        supports_opencodex_child_sync: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_OPENCODEX_CHILD_SYNC),
        supports_fleet_update_report: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_FLEET_UPDATE_REPORT),
        supports_fleet_update_apply: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_FLEET_UPDATE_APPLY),
        supports_machine_drain: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_MACHINE_DRAIN),
        supports_machine_decommission: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_MACHINE_DECOMMISSION),
        supports_machine_forget: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_MACHINE_FORGET),
        supports_ui_new_thread_options,
        supports_ui_list_refs,
        supports_ui_thread_control,
        supports_ui_thread_artifacts: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_THREAD_ARTIFACTS),
        supports_ui_remote_panels,
        supports_ui_review_hunks: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REVIEW_HUNKS),
        supports_ui_issue_get: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_ISSUE_GET),
        supports_ui_issue_comments: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_ISSUE_COMMENTS),
        supports_ui_issue_search: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_ISSUE_SEARCH),
        supports_ui_issue_write: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_ISSUE_WRITE),
        supports_ui_remote_pr_worktree: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PR_WORKTREE),
        supports_ui_remote_pr_deployments: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PR_DEPLOYMENTS),
        supports_ui_remote_pr_templates: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PR_TEMPLATES),
        supports_ui_remote_repository_parent: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_REPOSITORY_PARENT),
        supports_ui_remote_create_pr_fork: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_CREATE_PR_FORK),
        supports_ui_remote_settings,
        supports_ui_remote_add_project: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_ADD_PROJECT),
        supports_ui_remote_projects: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PROJECTS),
        supports_ui_mcp_apps: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_MCP_APPS),
        supports_ui_remote_provider_setup: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PROVIDER_SETUP),
        supports_ui_remote_provider_flows: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PROVIDER_FLOWS),
        supports_ui_remote_storage: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_STORAGE),
        supports_ui_remote_skills_mcp: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_SKILLS_MCP),
        supports_ui_remote_mcp_edit: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_MCP_EDIT),
        supports_ui_watch_policy: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_WATCH_POLICY),
        supports_ui_remote_source_control: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_SOURCE_CONTROL),
        supports_ui_remote_computer_use: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_COMPUTER_USE),
        supports_ui_remote_devices: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_DEVICES),
        supports_ui_remote_phone_relay: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PHONE_RELAY),
        supports_ui_remote_fleet_routing: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_FLEET_ROUTING),
        supports_ui_remote_memory: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_MEMORY),
        supports_ui_remote_bots: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_BOTS),
        supports_ui_remote_secrets: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_SECRETS),
        supports_ui_mark_read,
        supports_ui_attachments,
        supports_ui_thread_commands,
        supports_bot_model_policy: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_contracts::BOT_MODEL_POLICY_CAPABILITY),
        supports_ui_thread_interaction: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_THREAD_INTERACTION),
        supports_ui_delete_archive: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_UI_DELETE_ARCHIVE),
        supports_ui_secret_answers,
        supports_ui_remote_skills: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOTE_SKILLS),
        supports_ui_assets: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_ASSETS),
        supports_ui_artifacts: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_ARTIFACTS),
        supports_ui_side_chat_fork: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_SIDE_CHAT_FORK),
        supports_ui_more_thread_commands: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_MORE_THREAD_COMMANDS),
        supports_ui_thread_workspace: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_THREAD_WORKSPACE),
        supports_ui_remove_worktree: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_REMOVE_WORKTREE),
        supports_ui_merge_receipts: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_MERGE_RECEIPTS),
        supports_ui_worktree_scripts: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_UI_WORKTREE_SCRIPTS),
        supports_wait_reply: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_REMOTE_WAIT_REPLY),
        supports_wait_run: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_REMOTE_WAIT_RUN),
        supports_agent_attachments: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_REMOTE_ATTACHMENTS),
        supports_report_attachments: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_REMOTE_REPORT_ATTACHMENTS),
        supports_artifacts: hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_REMOTE_ARTIFACTS),
        deadline,
    })
}
