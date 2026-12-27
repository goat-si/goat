//! The origin.report MCP handler.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// `origin.report` MCP handler: routes report to the remote origin peer over Pen 2, or to a local
/// launcher thread when launched locally.
pub async fn origin_report(host: &Host, caller: &Caller, args: OriginReportArgs) -> SurfaceResult {
    if let Err(err) = precheck_origin_report(&args) {
        return err;
    }
    let summary = args.summary.trim().to_owned();
    // Verify caller run liveness and drop fence_lock BEFORE network I/O (P0-1).
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    let stamp = match caller_brain_stamp(host, caller) {
        Ok(stamp) => stamp,
        Err(e) => return e,
    };

    // Attachments (lane AT PR 3): their paths fix a keyed report as its status and summary do. A
    // keyed report runs one at a time (with files or without) through its receipt, which is
    // reserved before anything is delivered and answers a retry before a file is read.
    let paths = args.attachments.clone().filter(|a| !a.is_empty());
    let _report_guard = match &args.client_request_id {
        Some(key) => match crate::mcp::agent_attachments::guard(
            host,
            &format!("report:{}:{key}", caller.thread_id),
        ) {
            Ok(guard) => Some(guard),
            Err(refusal) => return refusal,
        },
        None => None,
    };
    let dispatch = host.mesh_state().remote_dispatch();
    let (remote_origin_peer, reserved) = {
        let guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        let remote = guard
            .persisted
            .origin_bindings
            .get(caller.thread_id.as_str());
        let mut reserved = false;
        if let Some(key) = args.client_request_id.as_deref() {
            let receipt = match remote {
                Some(b) => b.report_receipts.get(key).map(|r| (r, b.report_delivery)),
                None => guard
                    .persisted
                    .local_launches
                    .get(caller.thread_id.as_str())
                    .and_then(|b| b.report_receipts.get(key).map(|r| (r, b.report_delivery))),
            };
            if let Some((receipt, delivery)) = receipt {
                match report_replay(receipt, delivery, args.status, &summary, &paths) {
                    Some(answer) => return answer,
                    None => reserved = true,
                }
            }
        }
        (
            remote.map(|binding| binding.origin_peer_node_id.clone()),
            reserved,
        )
    };
    // Files that cannot be read now refuse a new report; a reserved one may already have been
    // delivered with them, so its retry still asks (the origin answers done, or the refusal stands).
    let admitted = match &paths {
        Some(_) => {
            match crate::mcp::agent_attachments::admit_for_caller(host, caller, paths.as_deref())
                .await
            {
                Ok(files) => Ok(files),
                Err(refusal) if reserved => Err(refusal),
                Err(refusal) => return refusal,
            }
        }
        None => Ok(Vec::new()),
    };
    // A remote origin that cannot take files with a report is refused before the sequence moves.
    let mut files_client = None;
    if paths.is_some()
        && let Some(node) = &remote_origin_peer
    {
        let mut client = match open_and_handshake_peer_rpc(dispatch, node).await {
            Ok(client) => client,
            Err(error) => return error,
        };
        if !client.supports_report_attachments {
            let name = client.peer_name.clone();
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "remote_outdated",
                format!(
                    "Update GOAT 2 on {name} to send it files with a report: it cannot take them yet, so nothing was sent"
                ),
                false,
            );
        }
        if let Err(error) = client.stamp(stamp.clone()).await {
            return error;
        }
        files_client = Some(client);
    }

    // 1. Check remote origin binding first.
    let remote_step = {
        let mut guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(binding) = guard
            .persisted
            .origin_bindings
            .get_mut(caller.thread_id.as_str())
        {
            let seq = match reserve_report(
                &mut binding.report_receipts,
                binding.report_delivery,
                &args,
                &summary,
                &paths,
                || {
                    binding.next_report_seq += 1;
                    binding.next_report_seq
                },
            ) {
                Ok(seq) => seq,
                Err(answer) => return answer,
            };
            let cloned = binding.clone();
            // Persist the sequence (and a keyed report's reservation) before anything is sent, so
            // unkeyed reports never collide after a restart (P1-5) and a keyed one is recoverable.
            if let Err(refusal) = persist_report_step(host, &guard.persisted, &args) {
                return refusal;
            }
            Some((cloned, seq))
        } else {
            None
        }
    };

    if let Some((binding, sequence)) = remote_step {
        let mut body = PeerRpcBody::DeliverOriginReport {
            correlation_id: binding.correlation_id.clone(),
            remote_thread_id: caller.thread_id.clone(),
            run_id: Some(caller.run_id.clone()),
            sequence: Some(sequence),
            status: args.status,
            summary: summary.clone(),
            source: OriginReportSource::Agent,
            idempotency_key: args.client_request_id.clone(),
            grant: None,
            attachments: Vec::new(),
        };
        let sent = match files_client {
            Some(mut client) => {
                let Some(card) = host.store().card(&caller.thread_id) else {
                    return SurfaceResult::err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        "calling thread not found",
                        false,
                    );
                };
                // The owner's key for this report, as its wake's request key spells it.
                let report_key = args
                    .client_request_id
                    .as_deref()
                    .map(|k| format!("key:{k}"))
                    .unwrap_or_else(|| format!("seq:{sequence}"));
                let files = match carry_agent_files(
                    host,
                    &mut client,
                    caller,
                    card.engine.runtime_mode.clone(),
                    goat2_host_peer::rpc::AgentAttachmentOp::Report {
                        correlation_id: binding.correlation_id.clone(),
                        remote_thread_id: caller.thread_id.clone(),
                    },
                    &report_key,
                    args.client_request_id.is_some(),
                    admitted,
                )
                .await
                {
                    Ok(files) => files,
                    Err(refusal) => return refusal,
                };
                if let PeerRpcBody::DeliverOriginReport {
                    grant, attachments, ..
                } = &mut body
                {
                    *grant = files.grant;
                    *attachments = files.attachments;
                }
                send_peer_rpc(client, body).await
            }
            // The binding came after the files were checked: nothing is sent without them.
            None if paths.is_some() => {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "This thread's origin changed while its report was prepared; try again.",
                    true,
                );
            }
            None => call_peer_rpc(dispatch, &binding.origin_peer_node_id, body, stamp).await,
        };
        let uncertain = || {
            SurfaceResult::err(
                ErrorCode::UnknownOutcome,
                "outcome_unknown",
                "The origin did not confirm this report. Check the launcher before reporting again.",
                false,
            )
        };
        let (resp, _, _) = match sent {
            Ok(ok) => ok,
            // A new unkeyed call consumes a new sequence and could wake the launcher twice.
            Err(SurfaceResult::Error { error })
                if args.client_request_id.is_none()
                    && matches!(error.reason.as_str(), "host_unavailable" | "remote_error") =>
            {
                return uncertain();
            }
            Err(err) => return err,
        };
        if !resp.ok {
            return if resp.error.is_some() {
                resp.into_surface()
            } else {
                uncertain()
            };
        }
        // Only a matching acknowledgement can settle this reservation. Keep the same
        // sequence available for a keyed retry if a peer returns an incomplete answer.
        // The origin takes a wake or inbox report (B-14) and answers delivered.
        let expected = binding.report_delivery != ReportDeliveryMode::None;
        if !resp.value.as_ref().is_some_and(|ack| {
            ack["delivered"].as_bool() == Some(expected)
                && ack["originThreadId"] == binding.origin_thread_id.as_str()
        }) {
            return uncertain();
        }
        // Only a report that woke the origin settles the run: a failed end after one it did not
        // take or filed in its inbox still wakes it.
        if is_terminal_report(args.status) && binding.report_delivery == ReportDeliveryMode::Wake {
            dispatch.record_terminal_report(&caller.thread_id, &caller.run_id);
        }
        if let Some(key) = args.client_request_id {
            let mut guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(b) = guard
                .persisted
                .origin_bindings
                .get_mut(caller.thread_id.as_str())
            {
                b.report_receipts.insert(
                    key,
                    OriginReportReceipt {
                        status: args.status,
                        summary: summary.clone(),
                        sequence,
                        correlation_id: binding.correlation_id.clone(),
                        delivery: "origin".to_owned(),
                        attachments: paths,
                        pending: false,
                    },
                );
                dispatch.persist_locked(&guard.persisted);
            }
        }
        return SurfaceResult::ok(json!({
            "recorded": true,
            "delivered": expected,
            "delivery": "origin",
            "correlationId": binding.correlation_id,
            "sequence": sequence,
            "status": args.status,
        }));
    }

    // 2. Check local launcher binding.
    let local_step = {
        let mut guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(binding) = guard
            .persisted
            .local_launches
            .get_mut(caller.thread_id.as_str())
        {
            let seq = match reserve_report(
                &mut binding.report_receipts,
                binding.report_delivery,
                &args,
                &summary,
                &paths,
                || {
                    binding.next_report_seq += 1;
                    binding.next_report_seq
                },
            ) {
                Ok(seq) => seq,
                Err(answer) => return answer,
            };
            let cloned = binding.clone();
            if let Err(refusal) = persist_report_step(host, &guard.persisted, &args) {
                return refusal;
            }
            Some((cloned, seq))
        } else {
            None
        }
    };

    if let Some((binding, sequence)) = local_step {
        // B-14: an inbox launch's report goes to the launcher's board and wakes nobody; one with
        // files, or one the board cannot take, wakes it as `wake` would (nothing is lost).
        let inbox = binding.report_delivery == ReportDeliveryMode::Inbox;
        let (key, pair) = (
            format!("report:{}:{sequence}", binding.correlation_id),
            (&binding.launcher_thread_id, &caller.thread_id),
        );
        let part = crate::bot::capabilities::board_partition(host, &caller.thread_id);
        let inboxed = inbox
            && paths.is_none()
            && host
                .board()
                .post_report(pair, part, args.status, &summary, &key)
                .await;
        // A launcher that takes no wake gets no files either (nothing is uploaded).
        if binding.report_delivery == ReportDeliveryMode::Wake || (inbox && !inboxed) {
            let local_label = crate::api::WsHost::this_machine(host)
                .map(|m| m.name)
                .unwrap_or_else(|| "local".to_owned());
            let framed = frame_remote_report_block(
                &local_label,
                &binding.correlation_id,
                caller.thread_id.as_str(),
                Some(sequence),
                args.status,
                &summary,
                OriginReportSource::Agent,
            );
            let req_key = args
                .client_request_id
                .as_deref()
                // Keyed and unkeyed wakes never share a key (a clientRequestId `seq:2` is not
                // sequence 2), as the remote spellings `key:`/`seq:` keep them apart (PR 3 review r2).
                // Embedding `:run:{caller.run_id}` makes local child-wake provenance durable across
                // restarts and `DispatchedInputRuns` eviction (#4917).
                .map(|k| {
                    format!(
                        "local-report:{}:run:{}:key:{k}",
                        binding.correlation_id, caller.run_id
                    )
                })
                .unwrap_or_else(|| {
                    format!(
                        "local-report:{}:run:{}:seq:{sequence}",
                        binding.correlation_id, caller.run_id
                    )
                });
            // A reserved report's wake may already be in the launcher's log (its answer was lost),
            // possibly written before upgrade (`local-report:{corr}:key:{k}`) or from an earlier run.
            let delivered = if reserved {
                let run_prefix = format!("local-report:{}:run:", binding.correlation_id);
                let legacy_key = args
                    .client_request_id
                    .as_deref()
                    .map(|k| format!("local-report:{}:key:{k}", binding.correlation_id));
                match host.whole_log(&binding.launcher_thread_id).await {
                    Ok(lines) => lines.into_iter().any(|l| match l.event {
                        LogEvent::InputAccepted(i) => {
                            i.client_request_id == req_key
                                || legacy_key
                                    .as_deref()
                                    .is_some_and(|legacy| i.client_request_id == legacy)
                                || args.client_request_id.as_deref().is_some_and(|k| {
                                    i.client_request_id
                                        .strip_prefix(&run_prefix)
                                        .and_then(|after| after.split_once(":key:"))
                                        .is_some_and(|(run_part, key_part)| {
                                            !run_part.is_empty()
                                                && !run_part.contains(':')
                                                && key_part == k
                                        })
                                })
                        }
                        _ => false,
                    }),
                    Err(refusal) => return *refusal,
                }
            } else {
                false
            };
            if !delivered {
                // The files go into the launcher's thread under this report's keys (a keyed retry
                // finds the uploads it made).
                let files = match admitted {
                    Ok(files) if files.is_empty() => Vec::new(),
                    Ok(files) => {
                        let scope = format!("agent:{}:{req_key}", caller.thread_id);
                        match crate::mcp::agent_attachments::upload_into(
                            host,
                            Some(&binding.launcher_thread_id),
                            files,
                            &scope,
                        )
                        .await
                        {
                            Ok(files) => files,
                            Err(refusal) => return refusal,
                        }
                    }
                    Err(refusal) => return refusal,
                };
                let wake = NewInput {
                    context_records: Vec::new(),
                    caller_run: None,
                    from: InputSource::Child {
                        thread_id: caller.thread_id.clone(),
                    },
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    text: framed,
                    attachments: Vec::new(),
                    mode: None,
                    client_request_id: req_key,
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                };
                host.screen_state().record_pending_dispatched_input(
                    &binding.launcher_thread_id,
                    &wake.client_request_id,
                    &caller.thread_id,
                    &caller.run_id,
                    host.store().last_seq(&caller.thread_id),
                );
                dispatch
                    .pause_point(&format!("local-report-admit:{}", binding.correlation_id))
                    .await;
                // Checked and enqueued under the launcher's wake admission lock: once a detach
                // answered, no report reaches the old launcher. Only files keep it to the end.
                let admission = dispatch.wake_admission(&binding.launcher_thread_id);
                let admitted = admission.lock().await;
                if (dispatch.local_launch(&caller.thread_id))
                    .is_none_or(|b| b.correlation_id != binding.correlation_id)
                {
                    return no_origin();
                }
                let sent = if files.is_empty() {
                    let sent = crate::core::commands::ask_send(
                        host,
                        &binding.launcher_thread_id,
                        |tx| crate::core::actor::Msg::Wake(wake, tx),
                        |_| {},
                    );
                    drop(admitted);
                    match sent {
                        Ok(reply) => reply.await,
                        Err(refusal) => Err(refusal),
                    }
                    .map_err(crate::mcp::agent_attachments::DeliverError::Refused)
                } else {
                    crate::mcp::agent_attachments::deliver(
                        host,
                        &binding.launcher_thread_id,
                        wake,
                        files,
                        crate::mcp::agent_attachments::Delivery::Wake,
                    )
                    .await
                };
                match sent {
                    Ok(_) => {}
                    Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => {
                        return refusal;
                    }
                    Err(crate::mcp::agent_attachments::DeliverError::Refused(r)) => {
                        return SurfaceResult::err(
                            ErrorCode::Internal,
                            "internal",
                            r.message,
                            true,
                        );
                    }
                }
            }
        }
        if is_terminal_report(args.status) {
            // As for a remote origin: only a report the launcher received settles its run.
            if binding.report_delivery == ReportDeliveryMode::Wake || (inbox && !inboxed) {
                dispatch.record_terminal_report(&caller.thread_id, &caller.run_id);
            }
            dispatch.settle_awaited(host, &binding.correlation_id);
        }
        let delivery = if inboxed { "inbox" } else { "launcher" };
        if let Some(key) = args.client_request_id {
            let mut guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(b) = guard
                .persisted
                .local_launches
                .get_mut(caller.thread_id.as_str())
            {
                b.report_receipts.insert(
                    key,
                    OriginReportReceipt {
                        status: args.status,
                        summary,
                        sequence,
                        correlation_id: binding.correlation_id.clone(),
                        delivery: delivery.to_owned(),
                        attachments: paths,
                        pending: false,
                    },
                );
                dispatch.persist_locked(&guard.persisted);
            }
        }
        return SurfaceResult::ok(json!({
            "recorded": true,
            "delivered": binding.report_delivery != ReportDeliveryMode::None,
            "delivery": delivery,
            "correlationId": binding.correlation_id,
            "sequence": sequence,
            "status": args.status,
        }));
    }

    no_origin()
}

fn no_origin() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::NotFound,
        "thread_not_found",
        "This thread has no remote origin or local launcher binding",
        false,
    )
}

/// Writes the report's step (its sequence, a keyed report's reservation) to disk; a keyed report
/// that cannot be recorded is refused before it is sent.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub(super) fn persist_report_step(
    host: &Host,
    persisted: &PersistedState,
    args: &OriginReportArgs,
) -> Result<(), SurfaceResult> {
    if args.client_request_id.is_none() {
        host.mesh_state()
            .remote_dispatch()
            .persist_locked(persisted);
        return Ok(());
    }
    host
        .mesh_state().remote_dispatch()
        .persist_checked(persisted)
        .map_err(|error| {
            tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch", %error, "keyed origin report not recorded");
            SurfaceResult::err(
                ErrorCode::Unavailable,
                "not_available",
                "This machine could not record the report, so nothing was sent; try again.",
                true,
            )
        })
}
