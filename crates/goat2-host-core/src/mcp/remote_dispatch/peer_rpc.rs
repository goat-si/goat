//! Peer RPC calls over this host's dialer and target host resolution. The client itself is goat2-host-peer's.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// [goat2_host_peer::client::open_peer_rpc] over this host's dialer and RPC timeout.
pub async fn open_and_handshake_peer_rpc(
    svc: &RemoteDispatchService,
    host_name: &str,
) -> Result<PeerRpcClient, SurfaceResult> {
    open_scoped_peer_rpc(svc, host_name, None).await
}

pub(super) async fn open_scoped_peer_rpc(
    svc: &RemoteDispatchService,
    host_name: &str,
    hub_scope: Option<&str>,
) -> Result<PeerRpcClient, SurfaceResult> {
    let mut client =
        open_peer_rpc(svc.current_dialer(), svc.timeout(), host_name, hub_scope).await?;
    client.workspace_data = svc.workspace_data.get().cloned();
    Ok(client)
}

pub async fn call_peer_rpc(
    svc: &RemoteDispatchService,
    host_name: &str,
    body: PeerRpcBody,
    stamp: BrainStamp,
) -> Result<(PeerRpcResponse, String, String), SurfaceResult> {
    let mut client = open_and_handshake_peer_rpc(svc, host_name).await?;
    client.stamp(stamp).await?;
    send_peer_rpc(client, body).await
}

// ------------------------------------------------------------------ Host target classification

/// Returns `Ok(None)` when the target is this local host, `Ok(Some(trimmed))` when targeting a
/// remote peer, or `Err(SurfaceResult)` if an explicit host string is empty/blank.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub fn resolve_target_host(
    host: &Host,
    requested: Option<&str>,
) -> Result<Option<String>, SurfaceResult> {
    let Some(raw) = requested else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "host must not be blank",
            false,
        ));
    }
    if let Some(me) = crate::api::WsHost::this_machine(host)
        && (me.node_id == trimmed || me.name == trimmed)
    {
        return Ok(None);
    }
    Ok(Some(trimmed.to_owned()))
}

/// Resolves `requested` if present, else auto-resolves an omitted `host` from `caller`'s own
/// dispatched remote launch bindings (local threads always win; multi-peer ambiguity fails closed).
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP dispatch error type across remote_dispatch
pub fn resolve_target_host_for_thread(
    host: &Host,
    caller: &Caller,
    thread_id: &ThreadId,
    requested: Option<&str>,
) -> Result<Option<String>, SurfaceResult> {
    if requested.is_some() {
        return resolve_target_host(host, requested);
    }
    let is_local = thread_id == &caller.thread_id || host.inner.store.card(thread_id).is_some();
    let svc = host.inner.mesh.remote_dispatch();
    let guard = svc.state.lock().unwrap_or_else(|p| p.into_inner());
    let inferred = goat2_host_ports::mcp::remote_dispatch::auto_resolve_dispatched_peer(
        &caller.thread_id,
        thread_id,
        is_local,
        guard.persisted.dispatched.values(),
    )?;
    drop(guard);
    match inferred {
        Some(peer_node_id) => resolve_target_host(host, Some(&peer_node_id)),
        None => Ok(None),
    }
}

/// Returns `None` when `machine` names this local host (`node_id`), or `Some(machine.node_id)`
/// when targeting a remote peer. Matching strictly on `node_id` avoids silently misrouting a
/// remote peer whose display `name` happens to equal this host's name.
pub fn resolve_target_machine(host: &Host, machine: &MachineRef) -> Option<String> {
    if let Some(me) = crate::api::WsHost::this_machine(host)
        && me.node_id == machine.node_id
    {
        return None;
    }
    Some(machine.node_id.clone())
}

pub(crate) async fn local_device_id(host: &Host) -> Option<String> {
    WsHost::this_machine(host)
        .map(|m| m.node_id)
        .or_else(|| {
            std::fs::read_to_string(
                host.inner
                    .opts
                    .data_dir
                    .join(goat2_fleet::identity::DEVICE_ID_FILE),
            )
            .ok()
            .and_then(|s| {
                let id = s.trim_matches(goat2_contracts::is_ecmascript_whitespace);
                (!id.is_empty()).then(|| id.to_owned())
            })
        })
        .or(host.control_plane().health_snapshot().await.machine_id)
}
