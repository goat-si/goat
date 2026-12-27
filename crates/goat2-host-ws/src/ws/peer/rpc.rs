//! `/mesh/rpc`: peer RPC requests, their bad-frame diagnostics and the mutating-op check.

use super::*;
use goat2_host_core::mcp::remote_dispatch::FleetHubGrant;
use goat2_host_kit::remote_audit::{
    RemoteAuditInput, RemoteAuditOutcome, RemoteAuditSurface, record_remote_audit_best_effort,
};

fn audit_rpc_event(
    host: &dyn WsHost,
    access: &PeerAccess,
    node_id: &str,
    meta: goat2_host_peer::audit::PeerRpcAuditMeta,
    outcome: RemoteAuditOutcome,
    error_code: Option<&str>,
) {
    if let Some(data_dir) = host.audit_data_dir() {
        record_remote_audit_best_effort(
            &data_dir,
            RemoteAuditInput {
                surface: meta.surface,
                caller_node_id: node_id.to_owned(),
                caller_role: goat2_host_peer::audit::peer_role_label(access.member_role(node_id))
                    .to_owned(),
                action: meta.action,
                target_thread_id: meta.target_thread_id,
                target_project_id: meta.target_project_id,
                outcome,
                error_code: error_code.map(str::to_owned),
            },
        );
    }
}

fn simple_rpc_meta(action: &str) -> goat2_host_peer::audit::PeerRpcAuditMeta {
    goat2_host_peer::audit::PeerRpcAuditMeta {
        surface: RemoteAuditSurface::PeerRpc,
        action: action.to_owned(),
        target_thread_id: None,
        target_project_id: None,
    }
}

pub(super) async fn upgrade_rpc(
    State(app): State<PeerApp>,
    ConnectInfo(PeerConnection {
        addr: PeerAddr(peer),
        delivery,
    }): ConnectInfo<PeerConnection>,
    headers: axum::http::HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
        && !app
            .access
            .peer_may(&peer.node_id, PeerCapability::ControlThreads)
        && !app
            .access
            .peer_may(&peer.node_id, PeerCapability::ManageSettings)
    {
        audit_rpc_event(
            app.host.as_ref(),
            &app.access,
            &peer.node_id,
            simple_rpc_meta("rpc_upgrade"),
            RemoteAuditOutcome::Denied,
            Some("capability_denied"),
        );
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    // The Noise key the Pen session proved for this caller (a member's delivery of this host's own service only):
    // `opencodex_child_link` binds its forward to exactly that identity.
    let proven_noise: Option<Arc<str>> = delivery
        .as_ref()
        .filter(|d| d.self_id == app.access.self_id() && d.stream == goat2_host_peer::pen::SERVICE)
        .and_then(|d| d.caller())
        .filter(|caller| caller.node_id == peer.node_id)
        .map(|caller| Arc::from(caller.noise_pub.as_str()));
    let hub = if headers.contains_key(FLEET_HUB_HEADER) {
        let mut values = headers.get_all(FLEET_HUB_HEADER).iter();
        let Some(scope) = values
            .next()
            .and_then(|h| h.to_str().ok())
            .filter(|s| s.len() == 64 && values.next().is_none())
        else {
            audit_rpc_event(
                app.host.as_ref(),
                &app.access,
                &peer.node_id,
                simple_rpc_meta("fleet_hub_upgrade"),
                RemoteAuditOutcome::Error,
                Some("invalid_hub_header"),
            );
            return axum::http::StatusCode::BAD_REQUEST.into_response();
        };
        let Some(delivery) = delivery else {
            audit_rpc_event(
                app.host.as_ref(),
                &app.access,
                &peer.node_id,
                simple_rpc_meta("fleet_hub_upgrade"),
                RemoteAuditOutcome::Denied,
                Some("missing_delivery"),
            );
            return axum::http::StatusCode::FORBIDDEN.into_response();
        };
        let Some(grant) =
            FleetHubGrant::negotiate(app.host.as_ref(), &app.access, &peer, &delivery, scope).await
        else {
            audit_rpc_event(
                app.host.as_ref(),
                &app.access,
                &peer.node_id,
                simple_rpc_meta("fleet_hub_upgrade"),
                RemoteAuditOutcome::Denied,
                Some("hub_negotiation_denied"),
            );
            return axum::http::StatusCode::FORBIDDEN.into_response();
        };
        Some(grant)
    } else {
        None
    };
    let max = if hub.is_some() {
        // The bounded payload plus its envelope, including an escaped request id.
        goat2_host_peer::rpc::FLEET_HUB_MAX_BYTES + 4096
    } else {
        goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES
    };
    ws.max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |socket| Box::pin(rpc_connection(socket, app, peer, hub, proven_noise)))
}

/// Maximum time a `/mesh/rpc` socket write may block before closing the stalled peer stream.
pub(super) const PEER_RPC_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BadPeerRpcDiagnostic {
    pub(super) req_id: Option<String>,
    pub(super) op: Option<&'static str>,
    pub(super) frame_type: Option<String>,
    pub(super) reason: &'static str,
}

pub(super) const KNOWN_PEER_RPC_OPS: &[&str] = &[
    "ui_new_thread_options",
    "ui_list_refs",
    "ui_start_thread",
    "ui_thread_control",
    "ui_thread_panel",
    "ui_settings",
    "ui_projects",
    "ui_patch_provider_instance",
    "ui_patch_provider_accounts",
    "ui_provider_flow",
    "opencodex_child_sync",
    "opencodex_child_link",
    "fleet_update_report",
    "fleet_update_apply",
    "fleet_hub",
    "machine_drain",
    "machine_decommission",
    "machine_forget",
    "ui_attachment_offer",
    "ui_attachment_chunk",
    "ui_asset_open",
    "ui_asset_read",
    "agent_attachment_prepare",
    "agent_attachment_offer",
    "agent_attachment_chunk",
    "artifact_open",
    "artifact_read",
    "artifact_put_begin",
    "artifact_put_chunk",
    "ui_artifact_read",
    "launch_thread",
    "send_thread",
    "read_thread",
    "read_thread_options",
    "list_threads",
    "status_thread",
    "wait_thread",
    "stop_thread",
    "cancel_thread",
    "interrupt_thread",
    "organize_thread",
    "resend_thread",
    "decision_list",
    "decision_read",
    "decision_answer",
    "deliver_origin_report",
    "remote_app",
    "board_call",
    "board_push_wake",
    "brain_fence_confirm",
];

pub(super) fn safe_peer_rpc_op(value: Option<&serde_json::Value>) -> Option<&'static str> {
    let raw = value.and_then(serde_json::Value::as_str)?;
    KNOWN_PEER_RPC_OPS.iter().copied().find(|&op| op == raw)
}

/// Structural metadata only (used for `frame.type` on known frame-carrying peer RPC ops).
pub(super) fn safe_snake_identifier(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(serde_json::Value::as_str)
        .filter(|s| {
            !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .map(str::to_owned)
}

/// Maps a `PeerRpcRequest` deserialization error to a fixed, secret-free diagnostic label.
/// Never echoes raw JSON text, field values, unknown key names, or unknown variant names.
pub(super) fn classify_peer_rpc_bad_frame_error(err: &serde_json::Error) -> &'static str {
    use serde_json::error::Category;
    match err.classify() {
        Category::Syntax | Category::Eof | Category::Io => return "invalid_json",
        Category::Data => {}
    }
    let msg = err.to_string();
    for known in [
        "unknown UI command field",
        "unsupported UI command",
        "expected UI command",
        "remove_worktree requires threadId",
        "only a side chat start is a UI command",
        "invalid answer_secret_request",
        "unknown asset URL request field",
        "unsupported asset URL request",
        "expected asset URL request",
        "asset URL request without a thread",
        "expected UI panel frame",
        "missing UI panel frame type",
        "unsupported UI panel frame",
        "peer panel frame must not carry machine",
        "peer panel frame requires threadId",
        "expected UI project frame",
        "missing UI project frame type",
        "unsupported UI project frame",
        "peer project frame must not carry machine",
        "expected UI settings frame",
        "missing UI settings frame type",
        "unsupported UI settings frame",
        "peer settings frame must not carry machine",
        "invalid UI settings frame",
        "expected provider step frame",
        "missing provider step frame type",
        "unsupported provider step frame",
        "peer provider step frame must not carry machine",
        "invalid provider step frame",
    ] {
        if msg.starts_with(known) {
            return known;
        }
    }
    if msg.starts_with("missing field ") {
        "missing_field"
    } else if msg.starts_with("unknown field ") {
        "unknown_field"
    } else if msg.starts_with("unknown variant ") {
        "unknown_variant"
    } else if msg.starts_with("invalid type:") {
        "invalid_type"
    } else if msg.starts_with("invalid value:") {
        "invalid_value"
    } else if msg.starts_with("invalid length") {
        "invalid_length"
    } else {
        "decode_failed"
    }
}

pub(super) fn inspect_bad_peer_rpc_frame(
    text: &str,
    err: Option<&serde_json::Error>,
) -> BadPeerRpcDiagnostic {
    let parsed = serde_json::from_str::<serde_json::Value>(text).ok();
    let req_id = parsed
        .as_ref()
        .and_then(|v| v.get("reqId"))
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.trim().is_empty() && id.len() <= 256)
        .map(str::to_owned);
    let body = parsed.as_ref().and_then(|v| v.get("body"));
    let op = safe_peer_rpc_op(body.and_then(|b| b.get("op")));
    let frame_type = if matches!(
        op,
        Some(
            "ui_thread_control"
                | "ui_thread_panel"
                | "ui_settings"
                | "ui_projects"
                | "ui_provider_flow"
                | "ui_asset_open"
        )
    ) {
        safe_snake_identifier(
            body.and_then(|b| b.get("frame"))
                .and_then(|f| f.get("type")),
        )
    } else {
        None
    };
    let reason = match err {
        Some(err) => classify_peer_rpc_bad_frame_error(err),
        None => "invalid_req_id",
    };
    BadPeerRpcDiagnostic {
        req_id,
        op,
        frame_type,
        reason,
    }
}

/// Extracts a bounded, non-blank `reqId` from raw peer request JSON so parse-error replies
/// (`bad_frame` / `invalid_request`) correlate back to the caller instead of leaving it hanging.
pub(super) fn extract_peer_req_id(text: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()?
        .get("reqId")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.trim().is_empty() && id.len() <= 256)
        .map(str::to_owned)
}

/// Whether an already-admitted `/mesh/rpc` request mutates remote state and must finish settling
/// its durable dedupe/receipt record even if the peer stream disconnects before the reply is sent.
///
/// Exhaustive match (no wildcard arm) so new mutating UI RPCs cannot be accidentally aborted on
/// stream teardown.
pub(super) fn is_mutating_peer_rpc(body: &crate::mcp::remote_dispatch::PeerRpcBody) -> bool {
    use crate::mcp::remote_dispatch::PeerRpcBody;
    match body {
        PeerRpcBody::UiStartThread { .. }
        | PeerRpcBody::UiThreadControl { .. }
        | PeerRpcBody::UiPatchProviderInstance { .. }
        | PeerRpcBody::UiPatchProviderAccounts { .. }
        // A chunk hands bytes to an upload in progress: it finishes (bounded by its own timeouts)
        // so the transfer it belongs to ends with its PUT, never left waiting for its idle timeout
        // by a stream that closed under it.
        | PeerRpcBody::UiAttachmentChunk { .. }
        // An agent's chunk, likewise (lane AT).
        | PeerRpcBody::AgentAttachmentChunk { .. }
        // An artifact chunk writes into its put session's part file (lane AT PR 4): it finishes.
        | PeerRpcBody::ArtifactPutChunk { .. }
        // Holds this machine's admission until OpenCodex ends: never cut by a closing stream.
        | PeerRpcBody::OpencodexChildSync { .. }
        // An attach or detach starts or stops processes on this machine: once admitted it finishes (and cleans up after
        // itself) even if the asking machine's stream closes, so no forward is left half started.
        | PeerRpcBody::OpencodexChildLink {
            request: goat2_contracts::opencodex_child_link::OpenCodexChildLinkRequest::Attach { .. }
                | goat2_contracts::opencodex_child_link::OpenCodexChildLinkRequest::Detach { .. },
        }
        // A drain transition persists once started (#4438): a closing stream never leaves it half done.
        | PeerRpcBody::MachineDrain { .. }
        // A decommission finalize or a forget persists once started (#4437): a closing stream never leaves it half done.
        | PeerRpcBody::MachineDecommission { .. }
        | PeerRpcBody::MachineForget { .. }
        // Installs updates on this machine (an installer stopped midway can break the install): it finishes even if
        // the asking machine's stream closes.
        | PeerRpcBody::FleetUpdateApply { .. }
        // Replaces this machine's Pool replica file (one atomic write): it finishes once admitted.
        | PeerRpcBody::PoolReplicaPush { .. } => true,
        PeerRpcBody::UiThreadPanel { frame, .. } => crate::ws::remote_panel::is_mutating_panel_frame(frame),
        PeerRpcBody::UiSettings { frame } => {
            goat2_host_peer::remote_settings::is_mutating_settings_frame(frame)
        }
        // Lane RP: a peer's open or create of a project finishes even if the stream closes.
        PeerRpcBody::UiProjects { frame } => {
            goat2_host_peer::remote_projects::is_mutating_projects_frame(frame)
        }
        PeerRpcBody::UiProviderFlow { frame } => {
            goat2_host_peer::remote_settings::is_mutating_provider_flow_frame(frame)
        }
        // Input to a phone here (a swipe, a key, taking control) runs to its end even when the
        // asking stream closes, so no touch or key is left half sent; reads, waits, and multi-step
        // batches are cut on disconnect so subsequent batch steps never run after guest abort.
        PeerRpcBody::PhoneCall { request, .. } => {
            request.method.is_input()
                && request.method != goat2_contracts::remote_phone::RemotePhoneMethod::Batch
        }
        // Hub work must be cancelled with the authenticated channel.
        PeerRpcBody::FleetHub { .. }
        | PeerRpcBody::UiNewThreadOptions {}
        | PeerRpcBody::UiListRefs { .. }
        // Reads this machine's updates; an answer nobody waits for changes nothing.
        | PeerRpcBody::FleetUpdateReport { .. }
        // Reads what this machine supervises for its OpenCodex Home.
        | PeerRpcBody::OpencodexChildLink {
            request: goat2_contracts::opencodex_child_link::OpenCodexChildLinkRequest::Status {},
        }
        | PeerRpcBody::UiAttachmentOffer { .. }
        | PeerRpcBody::AgentAttachmentPrepare { .. }
        | PeerRpcBody::AgentAttachmentOffer { .. }
        | PeerRpcBody::ArtifactOpen { .. }
        | PeerRpcBody::ArtifactRead { .. }
        | PeerRpcBody::ArtifactPutBegin { .. }
        | PeerRpcBody::UiAssetOpen { .. }
        | PeerRpcBody::UiAssetRead { .. }
        | PeerRpcBody::UiArtifactRead { .. }
        | PeerRpcBody::LaunchThread { .. }
        | PeerRpcBody::SendThread { .. }
        | PeerRpcBody::ReadThread { .. }
        | PeerRpcBody::ReadThreadOptions { .. }
        | PeerRpcBody::ListThreads { .. }
        | PeerRpcBody::StatusThread { .. }
        | PeerRpcBody::WaitThread { .. }
        | PeerRpcBody::StopThread { .. }
        | PeerRpcBody::ForceStopThread { .. }
        | PeerRpcBody::PackHandoff { .. }
        | PeerRpcBody::CancelThread { .. }
        | PeerRpcBody::InterruptThread { .. }
        | PeerRpcBody::OrganizeThread { .. }
        | PeerRpcBody::ResendThread { .. }
        | PeerRpcBody::QueueRead { .. }
        | PeerRpcBody::QueueWrite { .. }
        | PeerRpcBody::ProjectRead { .. }
        | PeerRpcBody::SurfaceRead { .. }
        | PeerRpcBody::SurfaceWrite { .. }
        | PeerRpcBody::DecisionList { .. }
        | PeerRpcBody::DecisionRead { .. }
        | PeerRpcBody::DecisionAnswer { .. }
        | PeerRpcBody::HostDiagnostics { .. }
        // A desktop call whose stream closes ends with it: the caller reports an unknown outcome.
        | PeerRpcBody::RemoteApp { .. }
        | PeerRpcBody::DeliverOriginReport { .. }
        // A confirmation of this machine's own brain fence is a read: nobody waits, nothing changes.
        | PeerRpcBody::BrainFenceConfirm { .. } => false,
        // A board write commits in one store step; letting it finish keeps the asker's retry key
        // honest. A push wake always finishes, so its receipt is written once the thread has it.
        PeerRpcBody::BoardCall { call, .. } => call.writes(),
        PeerRpcBody::VaultPeer { call } => call.writes(),
        PeerRpcBody::BoardPushWake { .. } => true,
        // Finished even when the asker is gone, so the bot is told and a stop is carried out.
        PeerRpcBody::BotExchangeResult { .. } | PeerRpcBody::BotExchangeStop { .. } => true,
    }
}

pub(super) async fn rpc_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    hub: Option<FleetHubGrant>,
    proven_noise: Option<Arc<str>>,
) {
    use crate::mcp::remote_dispatch::{PeerRpcRequest, PeerRpcResponse};
    let (mut sink, mut stream) = socket.split();
    // Subscribe BEFORE checking membership so a revocation between upgrade and hello cannot be missed.
    let mut members = app.access.subscribe_members();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
        && !app
            .access
            .peer_may(&peer.node_id, PeerCapability::ControlThreads)
        && !app
            .access
            .peer_may(&peer.node_id, PeerCapability::ManageSettings)
    {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, "peer rpc stream closed: this host's machine id is not known yet");
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    };
    let mut hello = hello_for_host(app.host.as_ref());
    if let Some(grant) = &hub {
        if !grant.current(app.host.as_ref()) {
            return;
        }
        hello.capabilities.push(MESH_CAP_FLEET_HUB.to_owned());
    }
    let hello = HostFrame::MeshHello { hello, machine };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    };

    // Dedicated writer task with bounded per-frame write timeout so a slow/stalled peer can never
    // block membership revocation, ping checks, or host shutdown.
    let (out_tx, mut out_rx) = mpsc::channel::<String>(MAX_PEER_RPC_IN_FLIGHT * 2 + 2);
    if out_tx.try_send(hello_text).is_err() {
        return;
    }
    let (writer_done_tx, mut writer_done_rx) = tokio::sync::oneshot::channel::<()>();
    let writer_gate = hub.clone().map(|grant| (grant, app.host.clone()));
    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if writer_gate
                .as_ref()
                .is_some_and(|(grant, host)| !grant.current(host.as_ref()))
            {
                break;
            }
            match tokio::time::timeout(
                PEER_RPC_WRITE_TIMEOUT,
                sink.send(Message::Text(text.into())),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => break,
            }
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
        let _ = writer_done_tx.send(());
    });

    let sem = Arc::new(tokio::sync::Semaphore::new(MAX_PEER_RPC_IN_FLIGHT));
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    let mut in_flight = Vec::<(tokio::task::AbortHandle, PeerCapability)>::new();

    let revoked = async {
        match &hub {
            Some(grant) => grant.revoked(app.host.as_ref()).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(revoked);
    loop {
        tokio::select! {
            _ = &mut revoked => break,
            _ = &mut writer_done_rx => break,
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        if matches!(serde_json::from_str::<ClientFrame>(&text), Ok(ClientFrame::Pong { .. })) {
                            continue;
                        }
                        let req = match serde_json::from_str::<PeerRpcRequest>(&text) {
                            Ok(req) if !req.req_id.trim().is_empty() && req.req_id.len() <= 256 => req,
                            result => {
                                let diag = inspect_bad_peer_rpc_frame(&text, result.as_ref().err());
                                tracing::warn!(target: "goat2_host_ws::ws::peer",
                                    node = %peer.node_id,
                                    op = diag.op.unwrap_or(""),
                                    frame_type = %diag.frame_type.as_deref().unwrap_or(""),
                                    reason = diag.reason,
                                    "rejected invalid peer RPC request"
                                );
                                audit_rpc_event(
                                    app.host.as_ref(),
                                    &app.access,
                                    &peer.node_id,
                                    simple_rpc_meta(diag.op.unwrap_or("bad_frame")),
                                    RemoteAuditOutcome::Error,
                                    Some("bad_frame"),
                                );
                                let resp = PeerRpcResponse::err(
                                    diag.req_id.unwrap_or_default(),
                                    crate::api::ErrorCode::InvalidRequest,
                                    "bad_frame",
                                    "Invalid peer RPC request",
                                    false,
                                );
                                if let Ok(encoded) = serde_json::to_string(&resp)
                                    && out_tx.try_send(encoded).is_err()
                                {
                                    break;
                                }
                                continue;
                            }
                        };
                        let hub_request = matches!(req.body, crate::mcp::remote_dispatch::PeerRpcBody::FleetHub { .. });
                        if hub_request != hub.is_some() || (hub_request && req.brain_fence.is_some())
                            || hub.as_ref().is_some_and(|grant| !grant.current(app.host.as_ref())) {
                            let meta = goat2_host_peer::audit::peer_rpc_audit_metadata(&req.body);
                            audit_rpc_event(
                                app.host.as_ref(),
                                &app.access,
                                &peer.node_id,
                                meta,
                                RemoteAuditOutcome::Denied,
                                Some("hub_channel_mismatch"),
                            );
                            break;
                        }
                        // Exhaustive capability classification: person-origin UI launch/discovery/
                        // control/panel/attachment/asset operations require ControlThreads,
                        // settings/provider operations require ManageSettings, fleet child sync
                        // requires RemoteUpdate, and agent-origin operations require RemoteDispatch.
                        let capability =
                            goat2_host_peer::access::required_peer_rpc_capability(&req.body);
                        let is_mutating_ui_control = is_mutating_peer_rpc(&req.body);
                        if !app
                            .access
                            .peer_may(&peer.node_id, capability)
                        {
                            let meta = goat2_host_peer::audit::peer_rpc_audit_metadata(&req.body);
                            audit_rpc_event(
                                app.host.as_ref(),
                                &app.access,
                                &peer.node_id,
                                meta,
                                RemoteAuditOutcome::Denied,
                                Some("not_allowed"),
                            );
                            // A worker still admitted to this RPC stream can receive a definite
                            // refusal. Dropping the stream makes the sender report unknown_outcome.
                            if let crate::mcp::remote_dispatch::PeerRpcBody::UiThreadControl { frame, .. } = &req.body
                                && goat2_host_peer::thread_commands::requires_manage_threads(frame)
                                && app.access.peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
                            {
                                let denied = PeerRpcResponse::err(req.req_id, crate::api::ErrorCode::PermissionDenied,
                                    "not_allowed", goat2_host_peer::thread_commands::MANAGE_THREADS_DENIED, false);
                                let Ok(encoded) = serde_json::to_string(&denied) else { break };
                                if out_tx.try_send(encoded).is_err() { break; }
                                continue;
                            }
                            // Likewise a drain change from a peer this machine does not trust with its settings
                            // (#4438): a definite refusal, so the sender reports it instead of an unknown outcome.
                            // The same for a decommission or forget request (#4437).
                            if matches!(req.body, crate::mcp::remote_dispatch::PeerRpcBody::MachineDrain { .. }
                                | crate::mcp::remote_dispatch::PeerRpcBody::MachineDecommission { .. }
                                | crate::mcp::remote_dispatch::PeerRpcBody::MachineForget { .. }
                                | crate::mcp::remote_dispatch::PeerRpcBody::OpencodexChildLink { .. }) {
                                let message = if matches!(req.body, crate::mcp::remote_dispatch::PeerRpcBody::MachineDrain { .. }) {
                                    "Only a full peer may change this machine's drain state"
                                } else if matches!(req.body, crate::mcp::remote_dispatch::PeerRpcBody::OpencodexChildLink { .. }) {
                                    "Only a full peer may link this machine to its OpenCodex Home"
                                } else {
                                    "Only a full peer may decommission this machine or change its fleet"
                                };
                                let denied = PeerRpcResponse::err(req.req_id, crate::api::ErrorCode::PermissionDenied,
                                    "not_allowed", message, false);
                                let Ok(encoded) = serde_json::to_string(&denied) else { break };
                                if out_tx.try_send(encoded).is_err() { break; }
                                continue;
                            }
                            // A desktop call from a peer this machine does not trust with live control (a worker):
                            // a definite refusal, so the caller reports it instead of an unknown outcome.
                            if matches!(req.body, crate::mcp::remote_dispatch::PeerRpcBody::RemoteApp { .. }) {
                                let denied = PeerRpcResponse::err(req.req_id, crate::api::ErrorCode::PermissionDenied,
                                    "not_allowed", "Only a full peer may drive this machine's desktop apps", false);
                                let Ok(encoded) = serde_json::to_string(&denied) else { break };
                                if out_tx.try_send(encoded).is_err() { break; }
                                continue;
                            }
                            // Board frames from a peer without dispatch trust: a definite refusal, so the
                            // sender dead-letters the wake or reports the call instead of an unknown outcome.
                            if matches!(req.body, crate::mcp::remote_dispatch::PeerRpcBody::BoardCall { .. }
                                | crate::mcp::remote_dispatch::PeerRpcBody::BoardPushWake { .. }) {
                                let denied = PeerRpcResponse::err(req.req_id, crate::api::ErrorCode::PermissionDenied,
                                    "not_allowed", "Peer may not use this machine's boards", false);
                                let Ok(encoded) = serde_json::to_string(&denied) else { break };
                                if out_tx.try_send(encoded).is_err() { break; }
                                continue;
                            }
                            tracing::info!(target: "goat2_host_ws::ws::peer",
                                node = %peer.node_id,
                                ?capability,
                                "peer lacks required capability before frame dispatch: closing rpc stream"
                            );
                            break;
                        }
                        let Ok(permit) = sem.clone().try_acquire_owned() else {
                            let meta = goat2_host_peer::audit::peer_rpc_audit_metadata(&req.body);
                            audit_rpc_event(
                                app.host.as_ref(),
                                &app.access,
                                &peer.node_id,
                                meta,
                                RemoteAuditOutcome::Error,
                                Some("too_many_requests"),
                            );
                            let resp = PeerRpcResponse::err(
                                req.req_id,
                                crate::api::ErrorCode::ResourceExhausted,
                                "too_many_requests",
                                "Too many in-flight peer RPC requests on this stream",
                                true,
                            );
                            if let Ok(encoded) = serde_json::to_string(&resp)
                                && out_tx.try_send(encoded).is_err()
                            {
                                break;
                            }
                            continue;
                        };
                        let host = app.host.clone();
                        let peer = peer.clone();
                        let access = app.access.clone();
                        let hub = hub.clone();
                        let proven_noise = proven_noise.clone();
                        let tx = out_tx.clone();
                        let handle = tokio::spawn(async move {
                            let _permit = permit;
                            // Remote desktop app calls are served on this socket (ws::remote_app), against this
                            // machine's live access fence and its own desktop engine.
                            // Admitted FleetHub calls are audited once inside `handle_peer_rpc_with_access`.
                            let resp = match req.body {
                                body @ crate::mcp::remote_dispatch::PeerRpcBody::FleetHub { .. } => {
                                    let Some(grant) = hub.as_ref() else { return; };
                                    let req = PeerRpcRequest { body, ..req };
                                    Box::pin(grant.dispatch(host.as_ref(), &peer, req)).await
                                }
                                // Served with the caller key this Pen session proved (the forward is bound to it).
                                crate::mcp::remote_dispatch::PeerRpcBody::OpencodexChildLink { request } => {
                                    let resp = Box::pin(goat2_host_ports::opencodex_child_link::serve_rpc(host.clone(), &peer, proven_noise.as_deref(), &access, req.req_id, request)).await;
                                    if let Some(data_dir) = host.audit_data_dir() {
                                        let meta = goat2_host_peer::audit::PeerRpcAuditMeta {
                                            surface: RemoteAuditSurface::PeerRpc,
                                            action: "opencodex_child_link".to_owned(),
                                            target_thread_id: None,
                                            target_project_id: None,
                                        };
                                        goat2_host_peer::audit::record_peer_rpc_audit(
                                            &data_dir,
                                            &peer.node_id,
                                            access.member_role(&peer.node_id),
                                            &meta,
                                            &resp,
                                        );
                                    }
                                    resp
                                }
                                crate::mcp::remote_dispatch::PeerRpcBody::RemoteApp { command } => {
                                    let outcome = crate::ws::remote_app::serve(host.as_ref(), &peer, command).await;
                                    let resp = match serde_json::to_value(outcome) {
                                        Ok(value) => PeerRpcResponse::ok(req.req_id, value),
                                        Err(_) => PeerRpcResponse::err(req.req_id, crate::api::ErrorCode::Internal,
                                            "internal", "Could not encode the remote app outcome", false),
                                    };
                                    if let Some(data_dir) = host.audit_data_dir() {
                                        let meta = goat2_host_peer::audit::PeerRpcAuditMeta {
                                            surface: RemoteAuditSurface::PeerRpc,
                                            action: "remote_app".to_owned(),
                                            target_thread_id: None,
                                            target_project_id: None,
                                        };
                                        goat2_host_peer::audit::record_peer_rpc_audit(
                                            &data_dir,
                                            &peer.node_id,
                                            access.member_role(&peer.node_id),
                                            &meta,
                                            &resp,
                                        );
                                    }
                                    resp
                                }
                                body => {
                                    let req = PeerRpcRequest { body, ..req };
                                    Box::pin(host.handle_peer_rpc_with_access(&peer, req, &access)).await
                                }
                            };
                            if hub.as_ref().is_some_and(|grant| !grant.current(host.as_ref())) { return; }
                            let encoded = match serde_json::to_string(&resp) {
                                Ok(s) if s.len() <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES => s,
                                Ok(_) => serde_json::to_string(&PeerRpcResponse::err(
                                    resp.req_id,
                                    crate::api::ErrorCode::Internal,
                                    "payload_too_large",
                                    "Peer RPC response exceeded maximum frame size",
                                    false,
                                ))
                                .unwrap_or_default(),
                                Err(_) => return,
                            };
                            let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, tx.send(encoded)).await;
                        }).abort_handle();
                        in_flight.retain(|(h, _)| !h.is_finished());
                        // A person command already admitted must finish its local dedupe record even
                        // if this stream closes before the reply. Otherwise a same-key retry of a
                        // stop or answer could execute twice after an uncertain outcome.
                        if !is_mutating_ui_control {
                            in_flight.push((handle, capability));
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            changed = members.changed() => {
                if changed.is_err()
                    || (!app.access.peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
                        && !app.access.peer_may(&peer.node_id, PeerCapability::ControlThreads)
                        && !app.access.peer_may(&peer.node_id, PeerCapability::ManageSettings))
                {
                    tracing::info!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, "peer left the mesh: its rpc stream is closed");
                    break;
                }
                in_flight.retain(|(handle, cap)| {
                    if app.access.peer_may(&peer.node_id, *cap) {
                        true
                    } else {
                        handle.abort();
                        false
                    }
                });
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                if let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() })
                    && out_tx.try_send(ping).is_err()
                {
                    break;
                }
            }
        }
    }
    for (h, _) in in_flight {
        h.abort();
    }
    writer.abort();
}

#[cfg(test)]
mod fleet_hub_tests {
    use super::*;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_host_core::core::{Host, HostOptions};
    use serde_json::{Value, json};
    use tokio_tungstenite::tungstenite::{Message as Frame, client::IntoClientRequest};

    #[tokio::test]
    async fn fleet_hub_requires_negotiation_for_first_and_subsequent_requests() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let (store, _) = LaneAStore::open_unsynced(path).unwrap();
        let host = Arc::new(
            Host::open(
                HostOptions::new(
                    path.to_path_buf(),
                    1,
                    "test".into(),
                    path.display().to_string(),
                ),
                Arc::new(store),
                Arc::new(FakeEngine::new(FakeScript::default())),
                StallRecorder::open(path).unwrap(),
            )
            .unwrap(),
        );
        host.set_machine(goat2_contracts::MachineRef {
            node_id: "desktop".into(),
            name: "Desktop".into(),
        });
        let access = PeerAccess::new("local-node");
        access.set_members(BTreeSet::from(["peer".into()]));
        access.set_fleet_hub_mesh(Some("mesh"));
        let (tx, rx) = mpsc::channel(4);
        let router = peer_router(host.clone(), access, WsOptions::default());
        let server = tokio::spawn(serve_peers(rx, router));
        for prior_request in [false, true] {
            let (client, stream) = tokio::io::duplex(65536);
            tx.send((
                peer_io(Vec::new(), stream),
                Peer {
                    node_id: "peer".into(),
                    name: "Peer".into(),
                },
            ))
            .await
            .unwrap();
            let (mut ws, _) =
                tokio_tungstenite::client_async(format!("ws://peer{PEER_RPC_PATH}"), client)
                    .await
                    .unwrap();
            let hello: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert!(
                !hello["hello"]["capabilities"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v == MESH_CAP_FLEET_HUB)
            );
            if prior_request {
                ws.send(Frame::Text(
                    json!({"reqId":"prior","body":{"op":"ui_list_refs","request":{"cwd":""}}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
                let reply: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                assert_eq!(reply["reqId"], "prior");
                assert_eq!(reply["error"]["reason"], "invalid_request");
            }
            let request = json!({"reqId":"hub","body":{"op":"fleet_hub","v":1,"scope":"a".repeat(64),"request":{"kind":"describe"}}});
            ws.send(Frame::Text(request.to_string().into()))
                .await
                .unwrap();
            let reply = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next())
                .await
                .unwrap();
            assert!(matches!(
                reply,
                None | Some(Err(_)) | Some(Ok(Frame::Close(_)))
            ));
        }
        let (client, stream) = tokio::io::duplex(65536);
        tx.send((
            peer_io(Vec::new(), stream),
            Peer {
                node_id: "peer".into(),
                name: "Peer".into(),
            },
        ))
        .await
        .unwrap();
        let mut upgrade = format!("ws://peer{PEER_RPC_PATH}")
            .into_client_request()
            .unwrap();
        upgrade
            .headers_mut()
            .insert(FLEET_HUB_HEADER, "a".repeat(64).parse().unwrap());
        let outcome = tokio_tungstenite::client_async(upgrade, client).await;
        assert!(
            matches!(outcome, Err(tokio_tungstenite::tungstenite::Error::Http(ref response)) if response.status() == 403)
        );
        server.abort();
        host.shutdown().await;
    }
}
