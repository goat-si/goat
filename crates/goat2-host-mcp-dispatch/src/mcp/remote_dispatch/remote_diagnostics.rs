//! Remote `host.diagnostics` (`host` names another machine): an agent reads that machine's
//! diagnostics snapshot over Pen 2 ([PeerRpcBody::HostDiagnostics], peers with
//! [goat2_host_peer::peer::MESH_CAP_REMOTE_DIAGNOSTICS]). Read only: no rescans run for another
//! machine. The owning machine redacts its answer before sending it, and this machine redacts what
//! it receives with its own secrets too.

use super::*;

/// Sends `opts` (already checked, no rescans) to `peer_host` and answers its snapshot with
/// `host` set to the machine the handshake proved.
pub async fn host_diagnostics_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    opts: crate::diagnostics::HostDiagnosticsOptions,
) -> SurfaceResult {
    let mut client =
        match open_and_handshake_peer_rpc(host.mesh_state().remote_dispatch(), peer_host).await {
            Ok(client) => client,
            Err(e) => return e,
        };
    if !client.supports_remote_diagnostics {
        // An older peer would refuse the operation as a bad frame; nothing was sent.
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Update GOAT 2 on {} to read its diagnostics from another machine",
                client.peer_name
            ),
            false,
        );
    }
    // A read: it changes nothing on the peer, so it carries no brain fence.
    if let Err(e) = client.stamp(BrainStamp::NotGated).await {
        return e;
    }
    let body = PeerRpcBody::HostDiagnostics {
        caller_thread_id: caller.thread_id.clone(),
        include_logs: Some(opts.include_logs),
        log_limit: Some(opts.log_limit),
        min_log_level: opts.min_log_level.map(|level| level.as_str().to_owned()),
        log_category: opts.log_category,
    };
    match send_peer_rpc(client, body).await {
        Ok((resp, _, peer_name)) if resp.ok => {
            let mut value = resp.value.unwrap_or_else(|| json!({}));
            crate::control::redact_host_value(host, &mut value);
            if let Some(obj) = value.as_object_mut() {
                obj.insert("host".to_owned(), json!(peer_name));
            }
            SurfaceResult::ok(value)
        }
        Ok((resp, _, _)) => resp.into_surface(),
        Err(e) => e,
    }
}

/// Peer side of [host_diagnostics_remote]: the asking machine was authorized for agent dispatch
/// on this one (`/mesh/rpc` access); `caller_thread_id` is only logged. The snapshot is the local
/// one without rescans, redacted with this machine's secrets before it leaves.
pub(super) async fn handle_remote_diagnostics(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    include_logs: Option<bool>,
    log_limit: Option<usize>,
    min_log_level: Option<String>,
    log_category: Option<String>,
) -> SurfaceResult {
    let min_log_level = match min_log_level {
        None => None,
        Some(raw) => match serde_json::from_value::<crate::diagnostics::HostLogLevel>(json!(raw)) {
            Ok(level) => Some(level),
            Err(_) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "minLogLevel must be debug, info, warn or error",
                    false,
                );
            }
        },
    };
    let opts = match Host::host_diagnostics_options(
        include_logs,
        log_limit,
        min_log_level,
        log_category,
        false,
        false,
    ) {
        Ok(opts) => opts,
        Err(e) => return e,
    };
    tracing::info!(target: "goat2_host_core::mcp::remote_dispatch", peer = %peer.name, caller = %caller_thread_id, "diagnostics read by another machine");
    let mut result = host.host_diagnostics_value(opts).await;
    match &mut result {
        SurfaceResult::Ok { value, .. } => crate::control::redact_host_value(host, value),
        SurfaceResult::Error { error } => {
            error.message = crate::control::redact_host_text(host, &error.message);
        }
        SurfaceResult::NeedsHuman { .. } => {}
    }
    result
}
