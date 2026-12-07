//! Peer-side read, wait, status, stop, cancel and interrupt.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

pub(super) async fn handle_remote_read(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    thread_id: ThreadId,
    before: Option<u64>,
    limit: Option<u32>,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    handle_remote_read_options(
        host,
        peer,
        caller_thread_id,
        ThreadReadArgs {
            thread_id,
            host: None,
            before,
            limit,
            view: None,
            tail: None,
            after_position: None,
            run_limit: None,
            max_chars_per_item: None,
        },
        access,
    )
    .await
}

pub(super) async fn handle_remote_read_options(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    mut args: ThreadReadArgs,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    if args.host.is_some() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "peer reads cannot target another host",
            false,
        );
    }
    let card = match authorize_peer_thread(host, peer, &caller_thread_id, &args.thread_id) {
        Ok(card) => card,
        Err(e) => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads)) {
                return *e;
            }
            let Some(card) = host.inner.store.card(&args.thread_id) else {
                return SurfaceResult::err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "remote thread not found",
                    false,
                );
            };
            card
        }
    };
    args.host = None;
    let caller = Caller {
        thread_id: card.id,
        run_id: RunId::new("peer-read"),
        process_generation: 0,
        kind: card.kind,
    };
    host.thread_read(&caller, args).await
}

/// Peer side of a remote reply wait (`MESH_CAP_REMOTE_WAIT_REPLY`): the same authorization as a remote
/// `thread.read` (the launcher, or any thread of a full peer with `RemoteThreads`), so the reply
/// text it returns is what that caller could read anyway.
pub(super) async fn handle_remote_wait(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    args: ThreadWaitArgs,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    if args.host.is_some() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "peer waits cannot target another host",
            false,
        );
    }
    if !args.reply_mode() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "a peer wait needs afterSeq, inputId or returnReply",
            false,
        );
    }
    let card = match authorize_peer_thread(host, peer, &caller_thread_id, &args.thread_id) {
        Ok(card) => card,
        Err(e) => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads)) {
                return *e;
            }
            let Some(card) = host.inner.store.card(&args.thread_id) else {
                return SurfaceResult::err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "remote thread not found",
                    false,
                );
            };
            card
        }
    };
    host.reply_wait_on(&card, &args).await
}

/// Peer side of a remote `thread.status`: the launcher, or any thread of a full peer
/// (`RemoteThreads`), as for a remote read. GOAT 1 answers a status for any thread of the machine
/// (OrchestratorMcpService.ts:3604-3612 @9a305e95e5b); worker and voter members keep their limits.
pub(super) fn handle_remote_status(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    thread_id: ThreadId,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let card = match authorize_peer_thread(host, peer, &caller_thread_id, &thread_id) {
        Ok(c) => c,
        Err(e) => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads)) {
                return *e;
            }
            match host.inner.store.card(&thread_id) {
                Some(card) => card,
                None => {
                    return SurfaceResult::err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        "remote thread not found",
                        false,
                    );
                }
            }
        }
    };
    SurfaceResult::ok(status_json(host, card))
}

/// Peer side of `thread_stop_remote`: only the thread's launcher (the bound origin thread on
/// the calling peer, as for status and launcher sends) may stop it; the stop is the local
/// `thread.stop` (queue not held, no input sent).
pub(super) async fn handle_remote_stop(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    thread_id: ThreadId,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let card = match authorize_peer_thread(host, peer, &caller_thread_id, &thread_id) {
        Ok(c) => c,
        Err(e) => return *e,
    };
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    match ask(host, &card.id, |tx| Msg::Stop {
        hold: false,
        reply: Some(tx),
    })
    .await
    {
        Ok(run) => SurfaceResult::ok(json!({ "threadId": card.id, "stoppedRunId": run })),
        // The actor took the stop and ended before it answered (`ask`: "the thread's actor
        // stopped"): the run may have stopped, so the caller checks before stopping again (an
        // unfenced repeat can stop a later run).
        Err(r) if r.code == crate::api::Reason::Internal => SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            format!(
                "The stop may have run ({}); read the thread's status before stopping again",
                r.message
            ),
            false,
        ),
        Err(r) => {
            let e = crate::api::command_error(r.code, r.message);
            SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
        }
    }
}

/// Peer side of [cancel_dispatched]: the launcher cancels a thread it launched here as
/// `task.cancel` does locally (actor `cancel_task`: a running run ends interrupted with `reason`
/// and `stopped_by`, a start under way does not happen, the queue is held for a typed cancel).
pub(super) async fn handle_remote_cancel(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    thread_id: Option<ThreadId>,
    correlation_id: Option<String>,
    reason: Option<String>,
    stopped_by: Option<goat2_contracts::StoppedBy>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    // Named by the launch's correlation id when the launcher never got the launch's answer (S1b
    // review R1 P1; GOAT 1 probes the remote binding then, ChannelRemoteWorkers.ts:2655-2670).
    let thread_id = match (thread_id, correlation_id) {
        (Some(t), _) => t,
        (None, Some(corr)) => {
            let found = {
                let guard = host
                    .inner
                    .remote_dispatch
                    .state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                guard
                    .persisted
                    .origin_bindings
                    .values()
                    .find(|b| {
                        b.correlation_id == corr
                            && b.origin_peer_node_id == peer.node_id
                            && b.origin_thread_id == caller_thread_id
                    })
                    .map(|b| b.thread_id.clone())
            };
            match found {
                Some(t) => t,
                None => {
                    return SurfaceResult::ok(
                        json!({ "cancelled": false, "status": "not_launched" }),
                    );
                }
            }
        }
        (None, None) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                "cancel_thread names no thread",
                false,
            );
        }
    };
    let card = match authorize_peer_thread(host, peer, &caller_thread_id, &thread_id) {
        Ok(c) => c,
        Err(e) => return *e,
    };
    let outcome = match ask(host, &card.id, |tx| Msg::CancelTask {
        reason: reason.clone(),
        stopped_by: stopped_by.clone(),
        reply: tx,
    })
    .await
    {
        Ok(outcome) => outcome,
        Err(r) => {
            let e = crate::api::command_error(r.code, r.message);
            return SurfaceResult::err(e.code, e.reason, e.message, e.retryable);
        }
    };
    if stopped_by == Some(goat2_contracts::StoppedBy::CapabilitiesChanged)
        && let Err(r) = ask(host, &card.id, |tx| {
            Msg::StopForCapabilityChange(
                reason
                    .clone()
                    .unwrap_or_else(|| "Stopped: bot capabilities changed".into()),
                tx,
            )
        })
        .await
    {
        let e = crate::api::command_error(r.code, r.message);
        return SurfaceResult::err(e.code, e.reason, e.message, e.retryable);
    }
    // Its own work on this machine goes too: the threads it started or launched here, and theirs
    // (GOAT 1 asks for stopCascade, ChannelRemoteWorkers.ts:2673-2686).
    let descendants = descendants_here(host, &card.id);
    for child in &descendants {
        let _ = ask(host, child, |tx| Msg::CancelTask {
            reason: reason.clone(),
            stopped_by: stopped_by.clone(),
            reply: tx,
        })
        .await;
        if stopped_by == Some(goat2_contracts::StoppedBy::CapabilitiesChanged)
            && let Err(r) = ask(host, child, |tx| {
                Msg::StopForCapabilityChange(
                    reason
                        .clone()
                        .unwrap_or_else(|| "Stopped: bot capabilities changed".into()),
                    tx,
                )
            })
            .await
        {
            let e = crate::api::command_error(r.code, r.message);
            return SurfaceResult::err(e.code, e.reason, e.message, e.retryable);
        }
    }
    SurfaceResult::ok(json!({
        "threadId": card.id,
        "cancelled": outcome.cancelled,
        "status": outcome.status,
        "stoppedRunId": outcome.stopped_run_id,
        "descendants": descendants.len(),
    }))
}

/// Threads on this machine that `root` started (local children) or launched here, and theirs,
/// breadth first (at most 16 levels deep).
pub(super) fn descendants_here(host: &Host, root: &ThreadId) -> Vec<ThreadId> {
    let cards = host.inner.store.cards();
    let mut out: Vec<ThreadId> = Vec::new();
    let mut seen: std::collections::HashSet<ThreadId> = std::collections::HashSet::new();
    seen.insert(root.clone());
    let mut frontier = vec![root.clone()];
    for _ in 0..16 {
        let mut next = Vec::new();
        for card in &cards {
            if seen.contains(&card.id) {
                continue;
            }
            let from_parent = card
                .parent
                .as_ref()
                .is_some_and(|p| frontier.contains(&p.thread_id));
            let launched = card
                .launched_by
                .as_ref()
                .is_some_and(|l| frontier.iter().any(|f| f.as_str() == l.thread_id.as_str()));
            if from_parent || launched {
                seen.insert(card.id.clone());
                next.push(card.id.clone());
            }
        }
        if next.is_empty() {
            break;
        }
        out.extend(next.iter().cloned());
        frontier = next;
    }
    out
}

/// Peer side of `thread_interrupt_remote`: the launcher interrupts one run (the local
/// `thread.interrupt`; a run that already ended answers `already_finished`).
pub(super) async fn handle_remote_interrupt(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    thread_id: ThreadId,
    run_id: RunId,
    reason: Option<String>,
    ceiling: Option<RuntimeMode>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    if !valid_id_token(run_id.as_str()) || reason.as_ref().is_some_and(|r| r.chars().count() > 2000)
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid runId or a reason over 2000 characters",
            false,
        );
    }
    let card = match authorize_peer_thread(host, peer, &caller_thread_id, &thread_id) {
        Ok(c) => c,
        Err(e) => return *e,
    };
    let args = crate::api::InterruptArgs {
        thread_id: card.id.clone(),
        run_id: Some(run_id),
        reason,
        stopped_by: None,
        stop_cascade: false,
        client_request_id: None,
    };
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    let interrupted = match ceiling {
        Some(ceiling) => {
            host.interrupt_thread_with_ceiling(args, false, ceiling)
                .await
        }
        None => host.interrupt_thread(args, false).await,
    };
    match interrupted {
        Ok(outcome) => SurfaceResult::ok(json!({
            "threadId": card.id,
            "runId": outcome.run_id,
            "status": outcome.status,
            "stopCascade": outcome.stop_cascade,
            "childrenStopped": outcome.children_stopped,
        })),
        Err(r) => {
            let e = crate::api::command_error(r.code, r.message);
            SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
        }
    }
}
