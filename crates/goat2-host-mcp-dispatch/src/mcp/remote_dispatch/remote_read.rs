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
    let outdated_msg = |name: &str| {
        format!(
            "Update GOAT 2 on {name} to organize its threads from another machine. Nothing was changed there."
        )
    };
    let moving = matches!(
        input,
        In::Reparent { .. } | In::Unparent { .. } | In::Detach { .. } | In::SetProject { .. }
    );
    let reparenting = matches!(input, In::Reparent { .. });
    // Exact C4 fence order in dispatch_stamped_peer_rpc: verify_caller_active + ceiling before
    // I/O, handshake + supports_remote_organize, history_fence (if Reparent), then recheck_caller
    // + caller_brain_stamp right before send_peer_rpc_releasing. A failure after sending stays
    // host_unavailable so the caller's key replays outcome_unknown.
    let sent = dispatch_moded_peer_rpc(
        host,
        caller,
        peer_host,
        |c| c.supports_remote_organize,
        outdated_msg,
        |caller_runtime_mode| async move {
            let capability_fence = if reparenting {
                #[cfg(any(test, feature = "test-support"))]
                host.mesh_state()
                    .remote_dispatch()
                    .pause_point("before-reparent-history")
                    .await;
                history_fence(host, caller).await?
            } else {
                None
            };
            Ok((
                PeerRpcBody::OrganizeThread {
                    caller_thread_id: caller.thread_id.clone(),
                    caller_runtime_mode,
                    input,
                },
                capability_fence,
            ))
        },
    )
    .await
    .into_result();
    // Peers predating these actions can advertise organize but reject the new enum at decode.
    if moving
        && let Ok((response, _, name)) = &sent
        && !response.ok
        && response
            .error
            .as_ref()
            .is_some_and(|e| e.code == ErrorCode::InvalidRequest && e.reason == "bad_frame")
    {
        return remote_outdated(outdated_msg(name));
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
    // A failure after sending is host_unavailable: the caller's key then stays taken and replays
    // outcome_unknown, so the same key never reaches the peer twice.
    dispatch_moded_peer_rpc(
        host,
        caller,
        peer_host,
        |c| c.supports_remote_resend,
        |name| {
            format!(
                "Update GOAT 2 on {name} to answer its threads' Retry or drop from another machine; nothing was sent there"
            )
        },
        |caller_runtime_mode| async move {
            Ok((
                PeerRpcBody::ResendThread {
                    caller_thread_id: caller.thread_id.clone(),
                    caller_runtime_mode,
                    thread_id: args.thread_id,
                    choice: args.choice,
                    client_request_id: args.client_request_id,
                },
                None,
            ))
        },
    )
    .await
    .finish_with_host()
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
    mut args: ThreadReadArgs,
) -> SurfaceResult {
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
    // A read carries no brain fence (only agent writes do).
    dispatch_stamped_peer_rpc(
        host,
        caller,
        peer_host,
        |_| true,
        |_| String::new(),
        PeerRpcMode::Read,
        |_| async move { Ok((body, history_fence(host, caller).await?)) },
    )
    .await
    .finish_with_host()
}
