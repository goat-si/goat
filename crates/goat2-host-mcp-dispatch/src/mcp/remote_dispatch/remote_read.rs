//! The caller side of organize, resend and read for threads on another machine.

use super::*;

/// Remote `thread.organize` routed over Pen 2 ([MESH_CAP_REMOTE_ORGANIZE]): organizes a
/// thread on the machine that owns it. The caller's runtime mode goes along
/// and the owning machine refuses a thread above it, atomically with the change; there a worker
/// member reaches only the threads it launched (the rule for a remote `thread.send`). GOAT 1 had
/// no remote organize (`thread.organize` is `hostRoutable: false`, agentSurface/entries/thread.ts:884-915
/// @ 916b5ccc1b2); its remote `thread.delete` takes `host` for a thread the caller launched
/// there (entries/lifecycle.ts:77).
pub async fn thread_organize_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    input: goat2_contracts::ThreadOrganizeInput,
) -> SurfaceResult {
    use goat2_contracts::ThreadOrganizeInput as In;
    let input = input.without_host();
    if input.thread_id().is_none() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "Pass threadId with host: the id of the thread on that machine.",
            false,
        );
    }
    if input.client_request_id().is_none() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId is required",
            false,
        );
    }
    if matches!(input, In::MarkUnread { .. }) {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_available",
            "mark_unread is not available in this host build yet",
            false,
        );
    }
    // Check caller run liveness and drop fence_lock BEFORE network I/O (as thread_send_remote).
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    let caller_runtime_mode = match remote_send_ceiling(host, caller) {
        Ok(mode) => mode,
        Err(e) => return e,
    };
    let mut client =
        match open_and_handshake_peer_rpc(host.mesh_state().remote_dispatch(), peer_host).await {
            Ok(client) => client,
            Err(err) => return err,
        };
    let outdated = |name: &str| {
        SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Update GOAT 2 on {name} to organize its threads from another machine. Nothing was changed there."
            ),
            false,
        )
    };
    if !client.supports_remote_organize {
        return outdated(&client.peer_name);
    }
    let capability_fence = if matches!(input, In::Reparent { .. }) {
        #[cfg(any(test, feature = "test-support"))]
        host.mesh_state()
            .remote_dispatch()
            .pause_point("before-reparent-history")
            .await;
        match history_fence(host, caller).await {
            Ok(fence) => fence,
            Err(refused) => return refused,
        }
    } else {
        None
    };
    // The handshake and history fence can both wait: the caller must still be live, in the same mode and out of
    // Plan mode right before the request leaves (as thread_send_remote).
    if let Err(e) = super::remote_queue::recheck_caller(host, caller, &caller_runtime_mode).await {
        return e;
    }
    // Under the last fence above: the Pool's main bot organizes only under its confirmed brain
    // fence, and only on a peer that checks it again.
    let stamp = match caller_brain_stamp(host, caller) {
        Ok(stamp) => stamp,
        Err(e) => return e,
    };
    if let Err(e) = client.stamp(stamp).await {
        return e;
    }
    let moving = matches!(
        input,
        In::Reparent { .. } | In::Unparent { .. } | In::Detach { .. } | In::SetProject { .. }
    );
    let body = PeerRpcBody::OrganizeThread {
        caller_thread_id: caller.thread_id.clone(),
        caller_runtime_mode,
        input,
    };
    // A failure after sending is host_unavailable: the caller's key then stays taken and replays
    // outcome_unknown, so the same key never reaches the peer twice.
    let sent = send_peer_rpc_releasing(client, body, capability_fence).await;
    // Peers predating these actions can advertise organize but reject the new enum at decode.
    if moving
        && let Ok((response, _, name)) = &sent
        && !response.ok
        && response
            .error
            .as_ref()
            .is_some_and(|e| e.code == ErrorCode::InvalidRequest && e.reason == "bad_frame")
    {
        return outdated(name);
    }
    finish_peer_rpc_with_host(sent)
}

/// Remote `thread.resend` routed over Pen 2 ([MESH_CAP_REMOTE_RESEND]): answers the "The engine
/// could not start. Retry or drop?" of a thread on the machine that owns it. The caller's runtime
/// mode goes along and the owning machine refuses a thread above it, in the thread's actor; there
/// a worker member reaches only the threads it launched (the rule for a remote `thread.send`).
/// An older peer is never sent the op: it answers remote_outdated and nothing changes there.
pub async fn thread_resend_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    args: crate::api::ThreadResendArgs,
) -> SurfaceResult {
    if !valid_id_token(&args.client_request_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId is required",
            false,
        );
    }
    // Check caller run liveness and drop fence_lock BEFORE network I/O (as thread_send_remote).
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    let caller_runtime_mode = match remote_send_ceiling(host, caller) {
        Ok(mode) => mode,
        Err(e) => return e,
    };
    let mut client =
        match open_and_handshake_peer_rpc(host.mesh_state().remote_dispatch(), peer_host).await {
            Ok(client) => client,
            Err(err) => return err,
        };
    if !client.supports_remote_resend {
        // An older peer would refuse the operation as a bad frame; nothing was sent.
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Update GOAT 2 on {} to answer its threads' Retry or drop from another machine; nothing was sent there",
                client.peer_name
            ),
            false,
        );
    }
    // The handshake can take a while: the caller must still be live, in the same mode and out of
    // Plan mode right before the request leaves (as thread_organize_remote).
    if let Err(e) = super::remote_queue::recheck_caller(host, caller, &caller_runtime_mode).await {
        return e;
    }
    // Under the last fence above: the Pool's main bot resends or drops only under its confirmed
    // brain fence, and only on a peer that checks it again.
    let stamp = match caller_brain_stamp(host, caller) {
        Ok(stamp) => stamp,
        Err(e) => return e,
    };
    if let Err(e) = client.stamp(stamp).await {
        return e;
    }
    let body = PeerRpcBody::ResendThread {
        caller_thread_id: caller.thread_id.clone(),
        caller_runtime_mode,
        thread_id: args.thread_id,
        choice: args.choice,
        client_request_id: args.client_request_id,
    };
    // A failure after sending is host_unavailable: the caller's key then stays taken and replays
    // outcome_unknown, so the same key never reaches the peer twice.
    finish_peer_rpc_with_host(send_peer_rpc(client, body).await)
}

async fn history_fence(
    host: &Host,
    caller: &Caller,
) -> Result<Option<tokio::sync::OwnedRwLockReadGuard<()>>, SurfaceResult> {
    crate::bot::capabilities::remote_cross_thread_write_fence(
        host,
        caller,
        false,
        "capability_denied",
        "This thread cannot read other conversation history.",
    )
    .await
}

/// Remote `thread.read` routed over Pen 2.
pub async fn thread_read_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    args: ThreadReadArgs,
) -> SurfaceResult {
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    let mut args = args;
    args.host = None;
    let body = if args.view.is_none()
        && args.tail.is_none()
        && args.after_position.is_none()
        && args.run_limit.is_none()
        && args.max_chars_per_item.is_none()
    {
        PeerRpcBody::ReadThread {
            caller_thread_id: caller.thread_id.clone(),
            thread_id: args.thread_id,
            before: args.before,
            limit: args.limit,
        }
    } else {
        PeerRpcBody::ReadThreadOptions {
            caller_thread_id: caller.thread_id.clone(),
            args,
        }
    };
    let mut client =
        match open_and_handshake_peer_rpc(host.mesh_state().remote_dispatch(), peer_host).await {
            Ok(client) => client,
            Err(err) => return err,
        };
    if let Err(e) = client.stamp(BrainStamp::NotGated).await {
        return e;
    }
    let capability_fence = match history_fence(host, caller).await {
        Ok(fence) => fence,
        Err(refused) => return refused,
    };
    // A read carries no brain fence (only agent writes do).
    finish_peer_rpc_with_host(send_peer_rpc_releasing(client, body, capability_fence).await)
}
