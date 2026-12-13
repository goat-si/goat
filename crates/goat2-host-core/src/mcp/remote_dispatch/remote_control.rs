//! Send, wait, stop, interrupt and cancel for threads launched on another machine.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// Remote `thread.send` routed over Pen 2.
pub async fn thread_send_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    args: ThreadSendArgs,
    admitted: Option<Result<Vec<crate::assets::agent_files::AdmittedFile>, SurfaceResult>>,
) -> SurfaceResult {
    if matches!(args.mode, Some(InputMode::Unknown(_))) {
        return crate::core::peer_exec::thread_send_refusal(crate::core::actor::unknown_send_mode());
    }
    if let Err(err) = precheck_thread_send(&args) {
        return err;
    }
    // The peer cannot see the sender's interaction mode, so a thread in Plan mode sends nothing
    // remote (the router's Plan fence refuses thread.send too; this covers a mode change since).
    if goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_none()
        && host.is_thread_in_plan_mode(&caller.thread_id)
    {
        return crate::core::plan_mode_read_only_error("thread.send");
    }
    // Check caller run liveness and drop fence_lock BEFORE network I/O (P0-1).
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    let caller_runtime_mode = match remote_send_ceiling(host, caller) {
        Ok(mode) => mode,
        Err(e) => return e,
    };
    let mut client =
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), peer_host).await {
            Ok(client) => client,
            Err(err) => return err,
        };
    // A machine that cannot apply the caller's runtime mode takes no message from it, a thread the
    // caller launched there included: its launch binding may be broader than the caller is now
    // (GOAT 1 SshRemoteDispatch.ts:1807-1811 @9a305e95e5b refuses every write to such a host).
    if !client.supports_send_mode {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Update GOAT 2 on {}: it cannot apply this thread's runtime mode to a message, so nothing was sent",
                client.peer_name
            ),
            false,
        );
    }
    // The handshake can take a while: the caller must still be live and in the same mode right
    // before the message leaves (GOAT 1 reruns its authorization there, SshRemoteDispatch.ts:1775-1790).
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    // Under that last fence: the Pool's main bot sends only under its confirmed brain fence.
    let stamp = match caller_brain_stamp(host, caller) {
        Ok(stamp) => stamp,
        Err(e) => return e,
    };
    if let Err(e) = client.stamp(stamp).await {
        return e;
    }
    match remote_send_ceiling(host, caller) {
        Ok(now) if now == caller_runtime_mode => {}
        Ok(now) => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "caller_changed",
                format!(
                    "This thread's runtime mode changed from {} to {} during the call; nothing was sent to {}.",
                    caller_runtime_mode.as_str(),
                    now.as_str(),
                    client.peer_name
                ),
                false,
            );
        }
        Err(e) => return e,
    }
    // Nor may it have turned to Plan mode meanwhile: the router refused a Plan caller only when the
    // call came in (GOAT 1: a remote write needs a caller in default interaction mode, checked again
    // right before the request, HostToolAuthorization.ts:23-28, SshRemoteDispatch.ts:1775-1790).
    if host.is_caller_in_plan_mode(caller) {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "caller_changed",
            format!(
                "This thread switched to Plan mode during the call; nothing was sent to {}.",
                client.peer_name
            ),
            false,
        );
    }
    let verified_reply_to = if let Some(ref peer_id) = args.reply_to {
        let Some(outside_client) =
            goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller)
        else {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "replyTo is only supported for outside MCP clients",
                false,
            );
        };
        match host.inner.mcp.external_mailboxes().verify_peer_for_token(
            &outside_client.token_id,
            peer_id,
            crate::core::external_mailbox::now_unix_ms(),
        ) {
            Ok(meta) => Some(meta),
            Err(e) => {
                return SurfaceResult::Error {
                    error: e.into_surface_error(),
                };
            }
        }
    } else {
        None
    };
    let wire_text = if let Some(ref meta) = verified_reply_to {
        let banner =
            crate::core::external_mailbox::format_external_provenance(&meta.peer_id, &meta.label);
        format!("{banner}\n{}", args.text)
    } else {
        args.text
    };
    // An agent's files (lane AT): carried on this stream right before the message.
    let files = match admitted {
        None => AgentFiles::default(),
        Some(admitted) => {
            let key = args
                .client_request_id
                .clone()
                .unwrap_or_else(|| new_id("call"));
            match carry_agent_files(
                host,
                &mut client,
                caller,
                caller_runtime_mode.clone(),
                goat2_host_peer::rpc::AgentAttachmentOp::Send {
                    thread_id: args.thread_id.clone(),
                },
                &key,
                args.client_request_id.is_some(),
                admitted,
            )
            .await
            {
                Ok(files) => files,
                Err(refusal) => return refusal,
            }
        }
    };
    let body = PeerRpcBody::SendThread {
        caller_thread_id: caller.thread_id.clone(),
        caller_runtime_mode: Some(caller_runtime_mode),
        thread_id: args.thread_id.clone(),
        text: wire_text,
        mode: crate::core::actor::agent_send_mode(args.mode),
        client_request_id: args.client_request_id,
        reply_to: verified_reply_to.as_ref().map(|m| m.peer_id.clone()),
        grant: files.grant,
        attachments: files.attachments,
    };
    let uncertain = || {
        SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "outcome_unknown",
            format!(
                "No valid send receipt from {peer_host}. The message may have arrived. Check thread.read on that host before sending again."
            ),
            false,
        )
    };
    let (resp, _, peer_name) = match send_peer_rpc(client, body).await {
        Ok(reply) => reply,
        Err(SurfaceResult::Error { error })
            if matches!(error.reason.as_str(), "host_unavailable" | "remote_error") =>
        {
            return uncertain();
        }
        Err(error) => return error,
    };
    if !resp.ok {
        return if resp.error.is_some() {
            resp.into_surface()
        } else {
            uncertain()
        };
    }
    let Some(Value::Object(mut receipt)) = resp.value else {
        return uncertain();
    };
    // Earlier peers only returned inputId, including on a keyed retry.
    let Some(id) = receipt
        .get("inputId")
        .and_then(Value::as_str)
        .filter(|id| valid_id_token(id))
    else {
        return uncertain();
    };
    if receipt
        .get("threadId")
        .is_some_and(|t| t != args.thread_id.as_str())
        || receipt.get("messageId").is_some_and(|m| m != id)
    {
        return uncertain();
    }
    let input_id = goat2_contracts::InputId::new(id);
    receipt.insert("messageId".into(), json!(input_id));
    receipt.insert("host".into(), json!(peer_name));
    if let Some(meta) = verified_reply_to {
        receipt.insert("replyTo".into(), json!(meta.peer_id));
        if let Some(after_seq) = receipt.get("baselineSeq").and_then(Value::as_u64) {
            host.watch_remote_for_external_mailbox(
                caller.clone(),
                peer_name,
                meta.peer_id,
                args.thread_id,
                input_id,
                after_seq,
            );
        }
    }
    SurfaceResult::ok(Value::Object(receipt))
}

/// GOAT 1's answer margin for a remote wait: a peer that times out answers `still_running`; only
/// silence past the wait plus this margin is unavailability (HostThreadsMcpService.ts:100, :760
/// @916b5ccc1b2).
pub(super) const REMOTE_WAIT_ANSWER_MARGIN: Duration = Duration::from_secs(60);

/// Remote `thread.wait` over Pen 2, answered by the peer that holds the thread: a reply wait
/// (`MESH_CAP_REMOTE_WAIT_REPLY`) or a run-end wait (`MESH_CAP_REMOTE_WAIT_RUN`), else refused unsent.
pub async fn thread_wait_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    mut args: ThreadWaitArgs,
) -> SurfaceResult {
    // A remote wait reads another machine: the caller's run must still be live, as for a remote
    // read (GOAT 1 HostToolAuthorization.ts:21-22 runs for reads too).
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    let mut client =
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), peer_host).await {
            Ok(client) => client,
            Err(err) => return err,
        };
    let missing = if args.reply_mode() {
        (!client.supports_wait_reply).then_some("wait for a reply")
    } else {
        (!client.supports_wait_run).then_some("wait for a run to end")
    };
    if let Some(what) = missing {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "GOAT 2 on {} cannot {what} yet: update it, or read the thread there with thread.read and host",
                client.peer_name
            ),
            false,
        );
    }
    let max = host.inner.opts.max_wait;
    let wait = args
        .timeout_ms
        .map_or(max, |ms| Duration::from_millis(ms).min(max));
    let target = args.thread_id.clone();
    args.host = None;
    args.timeout_ms = Some(wait.as_millis() as u64);
    let body = PeerRpcBody::WaitThread {
        caller_thread_id: caller.thread_id.clone(),
        args,
    };
    let deadline = tokio::time::Instant::now() + wait + REMOTE_WAIT_ANSWER_MARGIN;
    let (_guard, promotion) = host.register_inflight_wait(
        &caller.thread_id,
        &caller.run_id,
        crate::core::wait_promotion::InflightWaitKind::Remote,
        None,
    );
    // Give up the run slot while the peer waits, as a local wait does.
    let parked = host.park_caller(caller);
    let covered =
        host.completion_wake_covered(&caller.thread_id, &target, Some(&client.peer_node_id));
    let req_id = new_id("rpc");
    let (answer, promoted) = {
        let rpc = rpc_round_trip_with_id(&mut client, body, deadline, req_id.clone(), None);
        tokio::pin!(rpc);
        tokio::select! {
            biased;
            answer = &mut rpc => (Some(answer), None),
            signal = promotion => match signal {
                Ok(signal) => (None, Some(signal)),
                Err(_) => (Some(rpc.await), None),
            },
        }
    };
    let mut close_answer = None;
    if promoted.is_some() {
        let close = async {
            if client.socket.send(Message::Close(None)).await.is_err() {
                return;
            }
            while let Some(frame) = client.socket.next().await {
                match frame {
                    Ok(Message::Text(text)) => {
                        if let Ok(response) = serde_json::from_str::<PeerRpcResponse>(&text)
                            && response.req_id == req_id
                            && response.ok
                        {
                            close_answer = response.value;
                        }
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => {}
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_millis(500), close).await;
    }
    if let Some(parked) = parked {
        parked.resume().await;
    }
    if let Some(signal) = promoted {
        if !covered && let Some(mut result) = close_answer {
            let outcome = result.get("outcome").and_then(|v| v.as_str());
            if matches!(outcome, Some("replied" | "needs_human"))
                || (outcome == Some("failed")
                    && result.get("runOutcome").and_then(|v| v.as_str()) == Some("failed"))
                || (result.get("released").and_then(|v| v.as_str()) == Some("completed")
                    && matches!(outcome, Some("completed" | "failed")))
            {
                if let Some(obj) = result.as_object_mut() {
                    obj.insert("host".into(), json!(client.peer_name));
                }
                host.wake_wait_completion(&caller.thread_id, &target, result)
                    .await;
            }
        }
        let value = json!({
            "released": "promoted_to_background",
            "backgroundReason": "queued_follow_up",
            "triggerInputId": signal.trigger_input_id,
            "threadId": target,
            "wakesOnCompletion": covered,
            "next": if covered { "Answer the person's new message now; its result will wake this thread when it finishes." } else { "This wait moved to the background and will not wake this thread by itself; call thread.wait again later if you still need the result." },
        });
        return SurfaceResult::ok(value);
    }
    let answer = answer.expect("promotion returned above");
    let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
    match answer {
        Ok(resp) if resp.ok => {
            let mut value = resp.value.unwrap_or_else(|| json!({}));
            if let Some(obj) = value.as_object_mut() {
                obj.insert("host".to_owned(), json!(client.peer_name));
            }
            SurfaceResult::ok(value)
        }
        Ok(resp) => resp.into_surface(),
        Err(err) => err,
    }
}

/// Remote `thread.stop` routed over Pen 2 (`MESH_CAP_REMOTE_STOP`): stops the current run of a
/// thread the caller launched on that machine and sends the thread nothing, unlike an
/// interrupt-mode `thread.send`, which also starts a turn with its text. GOAT 1 stops remote work
/// the same way, with the remote host's `goat_thread_interrupt` (ChannelRemoteWorkers.ts:2674
/// @ 916b5ccc1b2).
pub async fn thread_stop_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    thread_id: ThreadId,
) -> SurfaceResult {
    let body = PeerRpcBody::StopThread {
        caller_thread_id: caller.thread_id.clone(),
        thread_id,
        caller_runtime_mode: None,
    };
    stop_remote(host, caller, peer_host, body).await
}

/// Remote `thread.interrupt` routed over Pen 2 (`MESH_CAP_REMOTE_STOP`): interrupts `runId` of a
/// thread the caller launched on that machine; a run that already ended is left alone.
pub async fn thread_interrupt_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    args: crate::api::ThreadInterruptArgs,
) -> SurfaceResult {
    if args.stop_cascade {
        return stop_cascade_remote(host, caller, peer_host, args).await;
    }
    // An outside MCP client carries its runtime-mode ceiling to the owning machine, which checks it
    // against the thread's current mode in the thread's actor (local: interrupt_thread_with_ceiling).
    let ceiling = match goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller) {
        None => None,
        Some(client) => match client.runtime_mode_ceiling() {
            Some(ceiling) => Some(ceiling),
            None => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This tool changes the environment, and this MCP client was approved for read-only access.",
                    false,
                );
            }
        },
    };
    let body = PeerRpcBody::InterruptThread {
        caller_thread_id: caller.thread_id.clone(),
        thread_id: args.thread_id,
        run_id: args.run_id,
        reason: args.reason,
        ceiling,
        caller_runtime_mode: None,
    };
    stop_remote(host, caller, peer_host, body).await
}

/// `thread.interrupt` with `stopCascade` on this machine, as GOAT 1 stops a whole thread
/// (`OrchestratorMcpService.ts:3615-3651` @ 916b5ccc1b2): cancelled as `task.cancel` does (run
/// ended, start withdrawn, queue held), then the threads it started or launched here.
pub async fn stop_cascade_here(
    host: &Host,
    id: &ThreadId,
    reason: Option<String>,
) -> SurfaceResult {
    let outcome = match cancel_and_hold(host, id, reason.clone(), None).await {
        Ok(outcome) => outcome,
        Err(r) => {
            let e = crate::api::command_error(r.code, r.message);
            return SurfaceResult::err(e.code, e.reason, e.message, e.retryable);
        }
    };
    let (stopped, failed) = cancel_descendants(host, id, &reason, None).await;
    let mut out = json!({
        "threadId": id, "runId": outcome.stopped_run_id, "stopCascade": true,
        "status": cascade_status(outcome.stopped_run_id.is_some()), "childrenStopped": stopped,
    });
    if !failed.is_empty() {
        out["childrenNotStopped"] = json!(failed);
    }
    SurfaceResult::ok(out)
}

/// GOAT 1's statuses for a whole-thread stop (`OrchestratorMcpService.ts:3647-3650`).
fn cascade_status(stopped_a_run: bool) -> &'static str {
    if stopped_a_run {
        "interrupt_requested"
    } else {
        "no_active_run"
    }
}

/// [Host::cancel_task] with the queue held, as a Stop holds it: a plain cancel holds a running
/// thread's queue only for a named stopper.
pub(super) async fn cancel_and_hold(
    host: &Host,
    id: &ThreadId,
    reason: Option<String>,
    stopped_by: Option<goat2_contracts::StoppedBy>,
) -> Result<crate::core::actor::CancelTaskOutcome, crate::core::actor::Refusal> {
    host.cancel_task_with(id, reason, stopped_by, true).await
}

/// [cancel_and_hold] for each thread `root` started or launched here: (stopped, not stopped).
pub(super) async fn cancel_descendants(
    host: &Host,
    root: &ThreadId,
    reason: &Option<String>,
    stopped_by: Option<goat2_contracts::StoppedBy>,
) -> (Vec<ThreadId>, Vec<ThreadId>) {
    let (mut stopped, mut failed) = (Vec::new(), Vec::new());
    for child in descendants_here(host, root) {
        match cancel_and_hold(host, &child, reason.clone(), stopped_by.clone()).await {
            Ok(_) => stopped.push(child),
            Err(_) => failed.push(child),
        }
    }
    (stopped, failed)
}

/// `thread.interrupt` with `stopCascade` and `host`: the owning machine cancels the thread and
/// its own threads there ([task_cancel_remote]). A machine without remote cancel gets the plain
/// interrupt and the answer says `stopCascade: false` (GOAT 1 `ChannelRemoteWorkers.ts:2683-2700`).
async fn stop_cascade_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    args: crate::api::ThreadInterruptArgs,
) -> SurfaceResult {
    let (id, reason) = (args.thread_id, args.reason);
    match task_cancel_remote(host, caller, peer_host, id.clone(), reason.clone()).await {
        RemoteCancelOutcome::Answered(SurfaceResult::Ok { value, .. }) => {
            let stopped_a_run = !value["stoppedRunId"].is_null();
            let mut out = json!({
                "threadId": id, "runId": value["stoppedRunId"], "status": cascade_status(stopped_a_run),
                "stopCascade": true, "host": value["host"],
            });
            for key in ["childrenStopped", "childrenNotStopped"] {
                if let Some(children) = value.get(key) {
                    out[key] = children.clone();
                }
            }
            SurfaceResult::ok(out)
        }
        RemoteCancelOutcome::NotSent(SurfaceResult::Error { error })
            if error.reason == "remote_outdated" =>
        {
            tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch", peer = %peer_host, "this peer cannot cancel remote work; interrupting the thread's run only");
            let caller_thread_id = caller.thread_id.clone();
            let body = PeerRpcBody::InterruptThread {
                caller_thread_id,
                thread_id: id,
                run_id: None,
                reason,
                ceiling: None,
                caller_runtime_mode: None,
            };
            stop_remote(host, caller, peer_host, body).await
        }
        RemoteCancelOutcome::Answered(r)
        | RemoteCancelOutcome::NotSent(r)
        | RemoteCancelOutcome::Unknown(r) => r,
    }
}

/// What one remote cancel attempt did ([cancel_dispatched]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CancelAttempt {
    /// The peer cancelled the thread (and the threads it started there).
    Cancelled,
    /// The peer has no launch with that correlation id (yet).
    NotLaunched,
    /// An older peer only stopped the thread's current run; its queue may start another.
    StoppedOnly,
}

/// How long a launch with no answer may still turn up on its peer before a cancel that finds
/// nothing there counts as done.
pub const LAUNCH_ANSWER_GRACE_MS: i64 = 10 * 60_000;

/// A host-initiated cancel of a thread this host started on another machine, sent as its launcher
/// (`d.origin_thread_id`), whose run need not be live: a bot whose tools narrowed (lane
/// goat2_p7_host_events S1; GOAT 1 cancels a bot's remote tasks too,
/// `channelBotToolRevocation.ts:17-41`, through `goat_thread_interrupt` with stopCascade,
/// `ChannelRemoteWorkers.ts:2655-2686` @ 916b5ccc1b2). A peer with [MESH_CAP_REMOTE_CANCEL]
/// cancels it as `task.cancel` does (typed stop, start withdrawn, queue held, its own threads
/// there too), by its remote id or, when the launch's answer never came, by the launch's
/// correlation id; an older peer only stops its current run. Err says why it did not reach the
/// machine.
///
/// [MESH_CAP_REMOTE_CANCEL]: goat2_host_peer::peer::MESH_CAP_REMOTE_CANCEL
pub(crate) async fn cancel_dispatched(
    host: &Host,
    d: &DispatchedThread,
    reason: &str,
    stopped_by: Option<goat2_contracts::StoppedBy>,
) -> Result<CancelAttempt, String> {
    let surface_text = |r: SurfaceResult| match r {
        SurfaceResult::Error { error } => error.message,
        other => format!("{other:?}"),
    };
    let svc = &host.inner.mesh.remote_dispatch();
    let mut client = open_and_handshake_peer_rpc(svc, &d.remote_peer_node_id)
        .await
        .map_err(surface_text)?;
    // Host-origin (the queued cancel of a revoked bot's remote work, its run need not be live):
    // no bot's write, so no brain fence; a cancel only takes work away.
    client
        .stamp(BrainStamp::NotGated)
        .await
        .map_err(surface_text)?;
    let legacy = svc
        .legacy_cancel_for_tests
        .load(std::sync::atomic::Ordering::SeqCst);
    if client.supports_remote_cancel && !legacy {
        let body = PeerRpcBody::CancelThread {
            caller_thread_id: d.origin_thread_id.clone(),
            thread_id: d.remote_thread_id.clone(),
            correlation_id: d
                .remote_thread_id
                .is_none()
                .then(|| d.correlation_id.clone()),
            reason: Some(reason.to_owned()),
            stopped_by,
        };
        return match send_peer_rpc(client, body).await {
            Ok((resp, _, _)) if resp.ok => {
                let not_launched = resp
                    .value
                    .as_ref()
                    .and_then(|v| v.get("status"))
                    .and_then(Value::as_str)
                    == Some("not_launched");
                Ok(if not_launched {
                    CancelAttempt::NotLaunched
                } else {
                    CancelAttempt::Cancelled
                })
            }
            Ok((resp, _, _)) => Err(surface_text(resp.into_surface())),
            Err(err) => Err(surface_text(err)),
        };
    }
    if !client.supports_remote_stop {
        return Err(format!(
            "{} runs a GOAT 2 that cannot stop threads from another machine",
            client.peer_name
        ));
    }
    let Some(thread_id) = d.remote_thread_id.clone() else {
        return Err(format!(
            "the launch on {} never answered and that GOAT 2 cannot cancel by launch",
            client.peer_name
        ));
    };
    tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch", peer = %client.peer_name, "this peer cannot cancel remote work; its current run is stopped and the stop is repeated");
    let body = PeerRpcBody::StopThread {
        caller_thread_id: d.origin_thread_id.clone(),
        thread_id,
        caller_runtime_mode: None,
    };
    match send_peer_rpc(client, body).await {
        Ok((resp, _, _)) if resp.ok => Ok(CancelAttempt::StoppedOnly),
        Ok((resp, _, _)) => Err(surface_text(resp.into_surface())),
        Err(err) => Err(surface_text(err)),
    }
}

/// Try the queued remote cancels once (`force`: whatever their backoff; tests and the answer of a
/// launch that was in flight). Done: the peer cancelled it, the dispatch is gone, or a launch
/// older than [LAUNCH_ANSWER_GRACE_MS] is not on its peer. Kept with backoff: a failure, a launch
/// not on its peer yet, or an older peer that could only stop the current run (the stop is
/// repeated, so a queued follow-up that starts there is stopped again).
pub async fn run_pending_cancels(host: &Host, now_ms: i64, force: bool) {
    let svc = &host.inner.mesh.remote_dispatch();
    for (id, pending, dispatched) in svc.due_cancels(now_ms, force) {
        let Some(d) = dispatched else {
            svc.cancel_done(&id);
            continue;
        };
        match cancel_dispatched(host, &d, &pending.reason, pending.stopped_by.clone()).await {
            Ok(CancelAttempt::Cancelled) => svc.cancel_done(&id),
            Ok(CancelAttempt::NotLaunched) => {
                let launched_ms = chrono::DateTime::parse_from_rfc3339(&d.created_at)
                    .map(|t| t.timestamp_millis())
                    .unwrap_or(0);
                if now_ms.saturating_sub(launched_ms) >= LAUNCH_ANSWER_GRACE_MS {
                    svc.cancel_done(&id);
                } else {
                    svc.cancel_failed(&id, now_ms);
                }
            }
            Ok(CancelAttempt::StoppedOnly) => svc.cancel_failed(&id, now_ms),
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch", peer = %d.remote_peer_name, attempts = pending.attempts + 1, %err, "remote cancel not delivered; will retry");
                svc.cancel_failed(&id, now_ms);
            }
        }
    }
}

/// Hook (host start): retry queued remote cancels every [CANCEL_RETRY_TICK].
pub(crate) fn start_cancel_retries(host: &Host) {
    let h = host.clone();
    let task = tokio::spawn(async move {
        let mut every = tokio::time::interval(CANCEL_RETRY_TICK);
        loop {
            every.tick().await;
            run_pending_cancels(&h, chrono::Utc::now().timestamp_millis(), false).await;
        }
    });
    host.track(&task);
}

pub async fn stop_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    mut body: PeerRpcBody,
) -> SurfaceResult {
    // Check caller run liveness and drop fence_lock BEFORE network I/O (as thread_send_remote).
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    let mode = match remote_send_ceiling(host, caller) {
        Ok(mode) => mode,
        Err(e) => return e,
    };
    let mut client =
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), peer_host).await {
            Ok(client) => client,
            Err(err) => return err,
        };
    if !client.supports_remote_stop {
        // An older peer would refuse the operation as a bad frame; nothing was sent.
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Update GOAT 2 on {} to stop its threads from another machine",
                client.peer_name
            ),
            false,
        );
    }
    // A peer that decides stops as remote sends gets the caller's mode (its full peers may then
    // stop any thread there not above it); an older one only the thread's launcher, by run.
    let any = client.supports(goat2_host_peer::peer::MESH_CAP_REMOTE_STOP_ANY);
    match &mut body {
        PeerRpcBody::StopThread {
            caller_runtime_mode,
            ..
        }
        | PeerRpcBody::ForceStopThread {
            caller_runtime_mode,
            ..
        }
        | PeerRpcBody::InterruptThread {
            caller_runtime_mode,
            ..
        } if any => {
            // The mode widens what the peer lets this caller stop: it must still hold right now.
            if let Err(e) = super::remote_queue::recheck_caller(host, caller, &mode).await {
                return e;
            }
            *caller_runtime_mode = Some(mode);
        }
        PeerRpcBody::InterruptThread { run_id: None, .. } => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "remote_outdated",
                format!(
                    "Update GOAT 2 on {} to interrupt its threads without a runId; nothing was sent there",
                    client.peer_name
                ),
                false,
            );
        }
        _ => {}
    }
    // After the handshake: the permit the fence recorded must still be good now.
    let stamp = match caller_brain_stamp(host, caller) {
        Ok(stamp) => stamp,
        Err(e) => return e,
    };
    if let Err(e) = client.stamp(stamp).await {
        return e;
    }
    // thread.stop has no run fence: a repeat after a lost answer could stop a later run, so a
    // failure after sending is an unknown outcome to check, never a plain retry. An interrupt
    // that names its run can be retried; one without a runId is a stop.
    let fenced = matches!(
        body,
        PeerRpcBody::InterruptThread {
            run_id: Some(_),
            ..
        }
    );
    match send_peer_rpc(client, body).await {
        Ok((resp, _, peer_name)) => {
            if resp.ok {
                let mut value = resp.value.unwrap_or_else(|| json!({}));
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("host".to_owned(), json!(peer_name));
                }
                SurfaceResult::ok(value)
            } else {
                resp.into_surface()
            }
        }
        Err(SurfaceResult::Error { error }) if !fenced && error.retryable => SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            format!(
                "The stop may have reached {peer_host} ({}); read the thread with goat_thread_status and host before stopping again, a repeat can stop a later run",
                error.message
            ),
            false,
        ),
        Err(err) => err,
    }
}
