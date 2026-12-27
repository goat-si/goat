//! Peer-side read, wait, status, stop, cancel and interrupt.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

pub(super) async fn handle_remote_list(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    mut args: ThreadListArgs,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads)) {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_authorized",
            "Peer caller is not authorized to list threads",
            false,
        );
    }
    if args.host.is_some() || args.all_hosts == Some(true) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "peer lists cannot target another host",
            false,
        );
    }
    // The remote caller is not a local thread; default to browsing all projects.
    if args.project_id.is_none() && args.all_projects.is_none() {
        args.all_projects = Some(true);
    }
    let caller = Caller {
        thread_id: caller_thread_id,
        run_id: RunId::new("peer-list"),
        process_generation: 0,
        kind: ThreadKind::Bot,
    };
    host.thread_list_with_peer_scope(None, &caller, Some(&peer.node_id), args)
        .await
}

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
    if args.host.is_some() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "peer reads cannot target another host",
            false,
        );
    }
    let card = match peer_readable_card(host, peer, &caller_thread_id, &args.thread_id, access) {
        Ok(card) => card,
        Err(e) => return *e,
    };
    args.host = None;
    let caller = Caller {
        thread_id: card.id,
        run_id: RunId::new("peer-read"),
        process_generation: 0,
        kind: card.kind,
    };
    match host.mcp_tools() {
        Ok(tools) => tools.thread_read(&caller, args).await,
        Err(refused) => refused,
    }
}

/// The one rule of a remote `thread.read`, `thread.status` and `thread.wait`: the thread's launcher,
/// else any thread here for a full peer (`RemoteThreads`), as GOAT 1 (OrchestratorMcpService.ts:3604-3612 @9a305e95e5b).
pub(super) fn peer_readable_card(
    host: &Host,
    peer: &Peer,
    caller_thread_id: &ThreadId,
    thread_id: &ThreadId,
    access: Option<&PeerAccess>,
) -> Result<ThreadCard, Box<SurfaceResult>> {
    authorize_bound_peer(host, peer, caller_thread_id).map_err(Box::new)?;
    let full_peer =
        access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads));
    match authorize_peer_thread(host, peer, caller_thread_id, thread_id) {
        Err(_) if full_peer => host.store().card(thread_id).ok_or_else(|| {
            let message = "remote thread not found";
            Box::new(SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                message,
                false,
            ))
        }),
        bound_or_refused => bound_or_refused,
    }
}

/// Peer side of a remote reply or run-end wait, under [peer_readable_card]; it ends at its bounded
/// timeout or when the caller's stream closes (the RPC task is dropped).
pub(super) async fn handle_remote_wait(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    args: ThreadWaitArgs,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if args.host.is_some() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "peer waits cannot target another host",
            false,
        );
    }
    match peer_readable_card(host, peer, &caller_thread_id, &args.thread_id, access) {
        Ok(card) if args.reply_mode() => host.reply_wait_on(&card, &args).await,
        Ok(card) => {
            // Matches no thread here: nothing is parked, promoted or owned (as the read's caller).
            let caller = Caller {
                thread_id: ThreadId::new(format!("peer-wait:{}", peer.node_id)),
                run_id: RunId::new("peer-wait"),
                process_generation: 0,
                kind: card.kind.clone(),
            };
            let may_follow = |c: &ThreadCard| {
                peer_readable_card(host, peer, &caller_thread_id, &c.id, access).is_ok()
            };
            host.run_wait_on(&caller, card, &args, &may_follow).await
        }
        Err(e) => *e,
    }
}

/// Peer side of a remote `thread.status`, under [peer_readable_card].
pub(super) fn handle_remote_status(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    thread_id: ThreadId,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    match peer_readable_card(host, peer, &caller_thread_id, &thread_id, access) {
        Ok(card) => SurfaceResult::ok(status_json(host, card)),
        Err(e) => *e,
    }
}

/// Peer side of `thread_stop_remote`: the thread's launcher (the bound origin thread on the
/// calling peer) stops it as before; with `callerRuntimeMode` (a [goat2_host_peer::peer::MESH_CAP_REMOTE_STOP_ANY]
/// sender) a full peer stops any thread here not above that mode, checked in the thread's actor.
/// The stop is the local `thread.stop` (queue not held, no input sent).
#[allow(clippy::too_many_arguments)] // reason: optional force-stop payload shares stop authorization
pub async fn handle_remote_stop(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    thread_id: ThreadId,
    caller_runtime_mode: Option<RuntimeMode>,
    access: Option<&PeerAccess>,
    force: Option<(Option<goat2_contracts::RunId>, Option<String>)>,
) -> SurfaceResult {
    let (card, ceiling) = match peer_control_target(
        host,
        peer,
        &caller_thread_id,
        &thread_id,
        caller_runtime_mode,
        access,
    ) {
        Ok(target) => target,
        Err(e) => return *e,
    };
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    if let Some((run_id, reason)) = force {
        if let Some(ref c) = ceiling
            && crate::bot::routing::exceeds(c, &card.engine.runtime_mode)
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "runtime_mode_ceiling",
                format!(
                    "Thread {} runs in {} mode, above caller ceiling {}.",
                    card.id,
                    card.engine.runtime_mode.as_str(),
                    c.as_str()
                ),
                false,
            );
        }
        let clamped = reason
            .map(|r| clamp_chars(r.trim(), 300))
            .filter(|r| !r.is_empty());
        let why = clamped.as_deref().map_or_else(
            || "remote force stopped".to_owned(),
            |r| format!("force stopped: {r}"),
        );
        let live = host
            .sessions_table()
            .lock()
            .ok()
            .and_then(|s| s.get(&card.id).map(|(_, sess)| sess.clone()));
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let msg = crate::core::actor::Msg::ForceStop(why.clone(), run_id.clone(), tx);
        let msg = match ceiling {
            Some(c) => crate::core::actor::Msg::Ceiling(c, Box::new(msg)),
            None => msg,
        };
        // The actor drops it unanswered once the sender's brain fence ran out (#6312).
        let msg = match goat2_host_ports::brain_deadline::call_brain_deadline() {
            Some(deadline) => crate::core::actor::Msg::Fenced(deadline, Box::new(msg)),
            None => msg,
        };
        let svc = host.mesh_state().remote_dispatch();
        svc.pause_point("remote_force_stop").await;
        if !host.send(&card.id, msg) {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                format!("thread {} not found", card.id),
                false,
            );
        }
        let mut torn_down = false;
        let answer = match tokio::time::timeout(Duration::from_millis(500), &mut rx).await {
            Ok(ans) => Some(ans),
            Err(_) => {
                // As the local force stop: only the thread's live session, only while the named run
                // still runs, and only inside the sender's brain fence, the fence checked last right
                // before each step.
                let targeted = |sess: &Arc<dyn crate::engine::EngineSession>| {
                    still_targeted(host, &card.id, run_id.as_ref(), sess)
                        && crate::bot::pool_brain::call_deadline_refusal().is_none()
                };
                if let Some(sess) = live.as_ref().filter(|sess| targeted(sess)) {
                    let _ = tokio::time::timeout(Duration::from_secs(2), sess.force_shutdown(&why))
                        .await;
                    if targeted(sess) {
                        let _ = tokio::time::timeout(Duration::from_secs(2), sess.shutdown()).await;
                    }
                    torn_down = true;
                }
                tokio::time::timeout(Duration::from_secs(5), &mut rx)
                    .await
                    .ok()
            }
        };
        // Dropped unanswered after the fence ran out, and not torn down: nothing was stopped.
        if !torn_down
            && matches!(answer, Some(Err(_)))
            && let Some(refused) = crate::bot::pool_brain::call_deadline_refusal()
        {
            return refused;
        }
        let status = match answer {
            Some(Ok(stopped)) if stopped || torn_down => {
                goat2_contracts::ThreadForceStopStatus::Stopped
            }
            Some(Ok(false)) => goat2_contracts::ThreadForceStopStatus::AlreadyStopped,
            _ => goat2_contracts::ThreadForceStopStatus::Pending,
        };
        let audit = goat2_contracts::ThreadForceStopAudit {
            audit_id: new_id("fs"),
            at: now_rfc3339(),
            thread_id: card.id.clone(),
            by: format!("peer:{}:{}", peer.node_id, caller_thread_id),
            reason: clamped,
            status: status.clone(),
            had_run: card.active_run_id.is_some(),
            had_session: live.is_some() || card.active_run_id.is_some(),
            stopped_run_id: (status == goat2_contracts::ThreadForceStopStatus::Stopped)
                .then_some(card.active_run_id)
                .flatten(),
        };
        if let Ok(store) =
            goat2_host_store::thread_groups::ThreadGroupStore::open(&host.options().data_dir)
        {
            let _ = store.append_force_stop_audit(&audit);
        }
        return SurfaceResult::ok(json!({ "threadId": card.id, "status": status, "audit": audit }));
    }
    // Never queued behind a start in flight (Host::stop_thread), except under a caller's ceiling,
    // which only the thread's actor can check.
    let stopped = match ceiling {
        Some(ceiling) => {
            goat2_host_ports::remote_symmetry::with_call_ceiling(
                ceiling,
                host.stop_thread(&card.id, false),
            )
            .await
        }
        None => host.stop_thread(&card.id, false).await,
    };
    match stopped {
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

/// The thread a peer's stop or interrupt reaches here. Without a caller mode (an older sender):
/// only a thread it launched here, no ceiling (as before). With one: the thread a remote send
/// reaches ([remote_write_target]) and its ceiling (the launch binding's and the caller's, or the
/// caller's for a full peer), checked again in the thread's actor.
#[allow(clippy::type_complexity)] // reason: one target and its optional ceiling, as the two handlers use them
fn peer_control_target(
    host: &Host,
    peer: &Peer,
    caller_thread_id: &ThreadId,
    thread_id: &ThreadId,
    caller_runtime_mode: Option<RuntimeMode>,
    access: Option<&PeerAccess>,
) -> Result<(ThreadCard, Option<RuntimeMode>), Box<SurfaceResult>> {
    authorize_bound_peer(host, peer, caller_thread_id).map_err(Box::new)?;
    let Some(mode) = caller_runtime_mode else {
        return authorize_peer_thread(host, peer, caller_thread_id, thread_id).map(|c| (c, None));
    };
    let (card, ceiling, _) =
        remote_write_target(host, peer, caller_thread_id, Some(mode), thread_id, access)?;
    Ok((card, Some(ceiling)))
}

/// Peer side of [cancel_dispatched]: the launcher cancels a thread it launched here as
/// `task.cancel` does locally (actor `cancel_task`: a running run ends interrupted with `reason`
/// and `stopped_by`, a start under way does not happen, the queue is held for a typed cancel).
pub async fn handle_remote_cancel(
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
                    .mesh_state()
                    .remote_dispatch()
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
    // Never queued behind a start in flight (`begin_run` awaiting the engine): that start is
    // cancelled out of band and the actor's part follows unawaited (Host::cancel_task).
    let outcome = match cancel_and_hold(host, &card.id, reason.clone(), stopped_by.clone()).await {
        Ok(outcome) => outcome,
        Err(r) => {
            let e = crate::api::command_error(r.code, r.message);
            return SurfaceResult::err(e.code, e.reason, e.message, e.retryable);
        }
    };
    let capability_reason = || {
        reason
            .clone()
            .unwrap_or_else(|| "Stopped: bot capabilities changed".into())
    };
    if stopped_by == Some(goat2_contracts::StoppedBy::CapabilitiesChanged)
        && let Err(r) = host
            .stop_for_capability_change(&card.id, capability_reason())
            .await
    {
        let e = crate::api::command_error(r.code, r.message);
        return SurfaceResult::err(e.code, e.reason, e.message, e.retryable);
    }
    // Its own work on this machine goes too: the threads it started or launched here, and theirs
    // (GOAT 1 asks for stopCascade, ChannelRemoteWorkers.ts:2673-2686).
    let (stopped, failed) = cancel_descendants(host, &card.id, &reason, stopped_by.clone()).await;
    for child in &stopped {
        if stopped_by == Some(goat2_contracts::StoppedBy::CapabilitiesChanged)
            && let Err(r) = host
                .stop_for_capability_change(child, capability_reason())
                .await
        {
            let e = crate::api::command_error(r.code, r.message);
            return SurfaceResult::err(e.code, e.reason, e.message, e.retryable);
        }
    }
    let mut out = json!({
        "threadId": card.id,
        "cancelled": outcome.cancelled,
        "status": outcome.status,
        "stoppedRunId": outcome.stopped_run_id,
        "descendants": stopped.len() + failed.len(),
        "childrenStopped": stopped,
    });
    if !failed.is_empty() {
        out["childrenNotStopped"] = json!(failed);
    }
    SurfaceResult::ok(out)
}

/// Peer side of `thread_interrupt_remote`: interrupts `run_id` (or, from a
/// [goat2_host_peer::peer::MESH_CAP_REMOTE_STOP_ANY] sender, the active run) of the thread
/// [peer_control_target] reaches (the local `thread.interrupt`; a run that already ended answers
/// `already_finished`). An outside client's ceiling and a full peer's caller mode are both checked
/// in the thread's actor.
#[allow(clippy::too_many_arguments)] // reason: one wire op's fields, as the other peer handlers
pub async fn handle_remote_interrupt(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    thread_id: ThreadId,
    run_id: Option<RunId>,
    reason: Option<String>,
    ceiling: Option<RuntimeMode>,
    caller_runtime_mode: Option<RuntimeMode>,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    let named_run_ok = run_id.as_ref().map_or(caller_runtime_mode.is_some(), |r| {
        valid_id_token(r.as_str())
    });
    if !named_run_ok || reason.as_ref().is_some_and(|r| r.chars().count() > 2000) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid runId or a reason over 2000 characters",
            false,
        );
    }
    let (card, peer_ceiling) = match peer_control_target(
        host,
        peer,
        &caller_thread_id,
        &thread_id,
        caller_runtime_mode,
        access,
    ) {
        Ok(target) => target,
        Err(e) => return *e,
    };
    let args = crate::api::InterruptArgs {
        thread_id: card.id.clone(),
        run_id,
        reason,
        stopped_by: None,
        stop_cascade: false,
        client_request_id: None,
    };
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    let ceiling = match (ceiling, peer_ceiling) {
        (Some(client), Some(peer)) => Some(strictest_runtime_mode(client, Some(peer))),
        (one, other) => one.or(other),
    };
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

/// Whether the engine may be torn down from outside a busy actor, by the local force stop's rule
/// (goat2-host-mcp-dispatch `thread_groups::still_targeted`): `session` is still the thread's live
/// session and the named run, if any, still runs and is not ending.
fn still_targeted(
    host: &Host,
    id: &ThreadId,
    run: Option<&goat2_contracts::RunId>,
    session: &Arc<dyn crate::engine::EngineSession>,
) -> bool {
    let runs_it = |run: &goat2_contracts::RunId| {
        host.runtime_of(id)
            .is_some_and(|rt| !rt.stopping && rt.active_run.as_ref() == Some(run))
    };
    let live = host.sessions_table().lock().ok();
    let now = live.and_then(|s| s.get(id).map(|(_, now)| now.clone()));
    run.is_none_or(runs_it) && now.is_some_and(|now| Arc::ptr_eq(&now, session))
}
