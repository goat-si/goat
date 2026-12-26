//! The caller side of send, wait, stop and interrupt for threads on another machine. Cancels that a launch still
//! owes its peer stay in goat2-host-core (`remote_control.rs` there), which retries them.

use goat2_host_bot::bot::board_collab;

use super::*;

/// What a message to another machine is when a bot takes part: its place in the bots' exchange, and what its card can send
/// once more.
struct ToBot {
    from: ThreadId,
    /// None for an outside client, which is no bot's.
    run: Option<goat2_contracts::RunId>,
    call: String,
    about: board_collab::About,
    mode: Option<InputMode>,
    /// None with attachments: they are not kept.
    text: Option<String>,
}

impl ToBot {
    fn new(caller: &Caller, args: &ThreadSendArgs) -> Self {
        let outside = goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_some();
        let files = args.attachments.as_ref().is_some_and(|a| !a.is_empty());
        Self {
            from: caller.thread_id.clone(),
            run: (!outside).then(|| caller.run_id.clone()),
            call: (args.client_request_id.clone()).unwrap_or_else(|| new_id("call")),
            about: board_collab::about(&args.text, args.purpose, args.subject.as_deref()),
            mode: args.mode.clone(),
            text: (!files).then(|| args.text.clone()),
        }
    }

    fn delivery(&self) -> String {
        format!("mcp:{}:send:{}", self.from, self.call)
    }

    fn hand_off(
        &self,
        host: &Host,
        to: &board_collab::RemoteTarget<'_>,
    ) -> Result<
        Option<(
            board_collab::Prepared,
            Option<goat2_host_peer::rpc::PeerExchange>,
        )>,
        board_collab::Refusal,
    > {
        let Some(run) = &self.run else {
            return Ok(None);
        };
        board_collab::prepare_remote(host, &self.from, run, to, &self.delivery(), &self.about)
    }

    fn keep(&self, host: &Host) {
        if let Some(text) = &self.text {
            let delivery = self.delivery();
            board_collab::keep_text(host, &self.from, &delivery, text, self.mode.as_ref());
        }
    }

    /// The machine did not answer: the card of the exchange shows what did not go out.
    fn not_reached(&self, host: &Host, peer_host: &str, thread: &ThreadId, why: &SurfaceResult) {
        let SurfaceResult::Error { error } = why else {
            return;
        };
        let machines = (crate::api::WsHost::remote_cards(host))
            .map(|hub| hub.thread_machines(thread))
            .unwrap_or_default();
        let known = (machines.iter())
            .map(|(machine, _)| machine)
            .find(|m| m.node_id == peer_host || m.name == peer_host);
        let to = board_collab::RemoteTarget {
            node: known.map_or(peer_host, |m| m.node_id.as_str()),
            machine: peer_host,
            thread,
            // Not known until it answers. It is asked before the message goes out again.
            keeps_count: true,
        };
        if let Ok(Some((prepared, _))) = self.hand_off(host, &to) {
            self.keep(host);
            prepared.refused_there(error);
        }
    }
}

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
    let message = ToBot::new(caller, &args);
    let opened = open_and_handshake_peer_rpc(host.mesh_state().remote_dispatch(), peer_host).await;
    let mut client = match opened {
        Ok(client) => client,
        Err(err) => {
            message.not_reached(host, peer_host, &args.thread_id, &err);
            return err;
        }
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
    // The handshake can take a while: the caller must still be live, in the same mode and out of
    // Plan mode right before the message leaves (GOAT 1 SshRemoteDispatch.ts:1775-1790).
    if let Err(e) = super::remote_queue::recheck_caller(host, caller, &caller_runtime_mode).await {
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
        match host.mcp_state().external_mailboxes().verify_peer_for_token(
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
    // The peer's receipt carries ids only; the text is this machine's, so its preview is too.
    let preview = crate::core::mcp_ops::sent_message_preview(host, &args.text);
    let wire_text = if let Some(ref meta) = verified_reply_to {
        let banner =
            crate::core::external_mailbox::format_external_provenance(&meta.peer_id, &meta.label);
        format!("{banner}\n{}", args.text)
    } else {
        args.text
    };
    // A hand-off between bots counts across machines, and is checked here before anything leaves. Dropped unsent, it goes.
    let target = board_collab::RemoteTarget {
        node: &client.peer_node_id,
        machine: &client.peer_name,
        thread: &args.thread_id,
        keeps_count: client.supports(goat2_host_peer::peer::MESH_CAP_BOT_EXCHANGE),
    };
    let (mut prepared, exchange) = match message.hand_off(host, &target) {
        Ok(place) => place.map_or((None, None), |(p, e)| (Some(p), e)),
        Err(refusal) => return board_collab::surface(&refusal),
    };
    // Under its key a person can send it again from the card.
    let client_request_id = (args.client_request_id.clone())
        .or_else(|| prepared.as_ref().map(|_| message.call.clone()));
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
    // As in `launch_on_remote_peer`: the log before the fence, the lineage again under it.
    let may_vouch_inside = client.supports_inside_origin
        && crate::cua::desk::is_full_access_app_run(host, &caller.thread_id, &caller.run_id, None)
            .await;
    // Re-verify caller liveness, mode, Plan, and cross-thread eligibility right before writing the
    // RPC frame (after handshake and attachment streaming), holding `send_fence_read()` only until
    // the frame is written (A-Gate Sec P1-2, #5975).
    if let Err(e) = super::remote_queue::recheck_caller(host, caller, &caller_runtime_mode).await {
        return e;
    }
    let capability_fence = match crate::bot::capabilities::remote_cross_thread_write_fence(
        host,
        caller,
        true,
        "cross_context_capability_denied",
        "A restricted context cannot verify a remote recipient's capability ceiling.",
    )
    .await
    {
        Ok(fence) => fence,
        Err(refused) => return refused,
    };
    let body = PeerRpcBody::SendThread {
        caller_thread_id: caller.thread_id.clone(),
        caller_runtime_mode: Some(caller_runtime_mode),
        thread_id: args.thread_id.clone(),
        text: wire_text,
        mode: crate::core::actor::agent_send_mode(args.mode),
        client_request_id,
        reply_to: verified_reply_to.as_ref().map(|m| m.peer_id.clone()),
        inside_origin: may_vouch_inside
            && crate::cua::desk::is_full_access_app_thread(host, &caller.thread_id),
        grant: files.grant,
        attachments: files.attachments,
        exchange: exchange.map(Box::new),
    };
    let bots = prepared.is_some();
    let uncertain = || {
        if bots {
            message.keep(host);
        }
        SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "outcome_unknown",
            format!(
                "No valid send receipt from {peer_host}. The message may have arrived. Check thread.read on that host before sending again."
            ),
            false,
        )
    };
    // From here on, a send that ends without an answer may have arrived.
    if let Some(prepared) = &mut prepared {
        prepared.leaves();
    }
    let (resp, _, peer_name) = match send_peer_rpc_releasing(client, body, capability_fence).await {
        Ok(reply) => reply,
        Err(SurfaceResult::Error { error })
            if matches!(error.reason.as_str(), "host_unavailable" | "remote_error") =>
        {
            return uncertain();
        }
        // Nothing was written.
        Err(answer) => {
            if let (Some(prepared), SurfaceResult::Error { error }) = (prepared, &answer) {
                prepared.refused_there(error);
            }
            return answer;
        }
    };
    if !resp.ok {
        if resp.error.is_none() {
            return uncertain();
        }
        let answer = resp.into_surface();
        if let (Some(prepared), SurfaceResult::Error { error }) = (prepared, &answer) {
            message.keep(host);
            prepared.refused_there(error);
        }
        return answer;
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
    if let Some(prepared) = prepared {
        prepared.sent(&input_id);
    }
    receipt.insert("messageId".into(), json!(input_id));
    receipt.insert("host".into(), json!(peer_name));
    match preview {
        Some(preview) => receipt.insert("messagePreview".into(), json!(preview)),
        None => receipt.remove("messagePreview"),
    };
    if let Some(meta) = verified_reply_to {
        receipt.insert("replyTo".into(), json!(meta.peer_id));
        if let Some(after_seq) = receipt.get("baselineSeq").and_then(Value::as_u64) {
            watch_remote_for_external_mailbox(
                host,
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
        match open_and_handshake_peer_rpc(host.mesh_state().remote_dispatch(), peer_host).await {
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
    let capability_fence = match crate::bot::capabilities::remote_cross_thread_write_fence(
        host,
        caller,
        false,
        "capability_denied",
        "This thread cannot read remote conversation history.",
    )
    .await
    {
        Ok(fence) => fence,
        Err(refused) => {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return refused;
        }
    };
    let max = host.options().max_wait;
    let wait = args
        .timeout_ms
        .map_or(max, |ms| Duration::from_millis(ms).min(max));
    let target = args.thread_id.clone();
    // The result of a request to another bot comes by itself.
    let returns = args.reply_mode()
        && board_collab::returns_by_itself(
            host,
            &caller.thread_id,
            &target,
            args.input_id.as_ref(),
        );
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
    let covered = returns
        || host.completion_wake_covered(&caller.thread_id, &target, Some(&client.peer_node_id));
    let req_id = new_id("rpc");
    let (answer, promoted) = {
        let rpc = rpc_round_trip_with_id(
            &mut client,
            body,
            deadline,
            req_id.clone(),
            capability_fence,
        );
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
                host.background_wait(&caller.thread_id, &caller.run_id)
                    .wake(&target, result)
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
        match open_and_handshake_peer_rpc(host.mesh_state().remote_dispatch(), peer_host).await {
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
        Err(SurfaceResult::Error { error }) if !fenced && error.retryable => SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            format!(
                "The stop may have reached {peer_host} ({}); read the thread with goat_thread_status and host before stopping again, a repeat can stop a later run",
                error.message
            ),
            false,
        ),
        other => finish_peer_rpc_with_host(other),
    }
}
