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
    let body = PeerRpcBody::HostDiagnostics {
        caller_thread_id: caller.thread_id.clone(),
        include_logs: Some(opts.include_logs),
        log_limit: Some(opts.log_limit),
        min_log_level: opts.min_log_level.map(|level| level.as_str().to_owned()),
        log_category: opts.log_category,
    };
    // Verify caller liveness before dialing; the RPC itself is a read (no peer brain fence frame).
    match dispatch_stamped_peer_rpc(
        host,
        caller,
        peer_host,
        |c| c.supports_remote_diagnostics,
        |name| format!("Update GOAT 2 on {name} to read its diagnostics from another machine"),
        PeerRpcMode::Read,
        |_| async move { Ok((body, None)) },
    )
    .await
    .into_result()
    {
        Ok((mut resp, node, peer_name)) if resp.ok => {
            if let Some(value) = resp.value.as_mut() {
                crate::control::redact_host_value(host, value);
            }
            finish_peer_rpc_with_host(Ok((resp, node, peer_name)))
        }
        other => finish_peer_rpc_with_host(other),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn host_diagnostics_remote_refuses_ended_run_before_dialing() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            crate::core::HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "ui-token".into(),
                dir.path().display().to_string(),
            ),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(
                crate::engine::fake::FakeScript::default(),
            )),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let caller = Caller {
            thread_id: ThreadId::new("ended-thread"),
            run_id: RunId::new("ended-run"),
            process_generation: 1,
            kind: ThreadKind::User,
        };
        let opts = Host::host_diagnostics_options(Some(false), Some(10), None, None, false, false)
            .unwrap();
        let answer = host_diagnostics_remote(&host, &caller, "peer-a", opts).await;
        match answer {
            SurfaceResult::Error { error } => assert_eq!(error.reason, "no_active_run"),
            other => panic!("expected no_active_run before dialing, got {other:?}"),
        }
        host.shutdown().await;
    }
}
