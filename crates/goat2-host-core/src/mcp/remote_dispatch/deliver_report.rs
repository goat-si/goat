//! Delivering an origin report another machine sent to this host's launching thread.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 6); items keep their `remote_dispatch::` paths.

use super::*;
use goat2_host_peer::rpc::remote_partition;

// discipline-allow: suppression-reason moved unchanged out of remote_dispatch.rs (PART_HOT W3 slice 6); the peer report carries this many fields.
#[allow(clippy::too_many_arguments)]
pub async fn handle_deliver_origin_report(
    host: &Host,
    peer: &Peer,
    correlation_id: String,
    remote_thread_id: ThreadId,
    run_id: Option<RunId>,
    sequence: Option<u64>,
    status: OriginReportStatus,
    summary: String,
    source: OriginReportSource,
    idempotency_key: Option<String>,
    files: AgentFiles,
    full_peer: bool,
) -> SurfaceResult {
    if !valid_id_token(&correlation_id) || !valid_id_token(remote_thread_id.as_str()) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid correlationId or remoteThreadId",
            false,
        );
    }
    if idempotency_key
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "idempotencyKey must be 1 to 256 non-control characters",
            false,
        );
    }
    if run_id.as_ref().is_some_and(|r| !valid_id_token(r.as_str())) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid runId",
            false,
        );
    }

    // Strictly verify correlation_id + authenticated Pen peer.node_id + remote_thread_id against
    // our dispatched ledger (no `peer.name` fallback; persist immediately when pinning) (P0-3).
    let dispatched = {
        let mut guard = host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Some(entry) = guard.persisted.dispatched.get_mut(&correlation_id) else {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_authorized",
                "Unknown remote report correlation",
                false,
            );
        };
        if entry.remote_peer_node_id != peer.node_id {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_authorized",
                "Remote peer is not authorized for this correlation",
                false,
            );
        }
        let mut pinned = false;
        match &entry.remote_thread_id {
            Some(bound) if bound != &remote_thread_id => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "not_authorized",
                    "Remote thread does not match this correlation",
                    false,
                );
            }
            None => {
                entry.remote_thread_id = Some(remote_thread_id.clone());
                pinned = true;
            }
            Some(_) => {}
        }
        let cloned = entry.clone();
        if pinned {
            host.inner
                .mesh
                .remote_dispatch()
                .persist_locked(&guard.persisted);
        }
        cloned
    };
    // Files with the report (lane AT PR 3): uploads of the origin thread made under a grant for
    // exactly this report (this peer, its thread, this correlation and the report's key).
    let granted = if files.attachments.is_empty() {
        None
    } else {
        let report_key = idempotency_key
            .as_deref()
            .map(|k| format!("key:{k}"))
            .or_else(|| sequence.map(|s| format!("seq:{s}")));
        let op = goat2_host_peer::rpc::AgentAttachmentOp::Report {
            correlation_id: correlation_id.clone(),
            remote_thread_id: remote_thread_id.clone(),
        };
        let granted = match report_key.as_deref() {
            Some(key) => granted_files(host, peer, &remote_thread_id, &op, Some(key), &files),
            None => Err(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "attachment_not_granted",
                "these attachments were not prepared for this call; send it again",
                false,
            )),
        };
        match granted {
            Ok(Some((id, grant)))
                if grant.target.as_ref() == Some(&dispatched.origin_thread_id) =>
            {
                Some(id)
            }
            Ok(_) => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "attachment_not_granted",
                    "these attachments were not prepared for this call; send it again",
                    false,
                );
            }
            Err(refusal) => return refusal,
        }
    };
    // The report is this correlation's, from the peer that holds it: a bot's work it names is
    // settled whether or not the wake below reaches the origin thread (a result frees the lane,
    // anything else restarts its silence clock).
    crate::bot::work_ledger::remote_reported(host, &correlation_id, &remote_thread_id, status);

    if host
        .inner
        .store
        .card(&dispatched.origin_thread_id)
        .is_none()
    {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "thread_not_found",
            "origin thread no longer exists",
            false,
        );
    }
    let req_key = if let Some(k) = idempotency_key {
        format!("remote-report:{correlation_id}:key:{k}")
    } else if let Some(seq) = sequence {
        format!("remote-report:{correlation_id}:seq:{seq}")
    } else if let Some(rid) = &run_id {
        format!("remote-complete:{correlation_id}:{}", rid.as_str())
    } else {
        format!("remote-report:{correlation_id}:{}", new_id("rpt"))
    };
    let quiet = dispatched.report_delivery != ReportDeliveryMode::Wake
        && !wakes_without_delivery(source, status);
    if quiet && dispatched.report_delivery != ReportDeliveryMode::Inbox {
        return SurfaceResult::ok(json!({
            "delivered": false,
            "suppressed": true,
            "originThreadId": dispatched.origin_thread_id,
        }));
    }
    host.inner
        .mesh
        .remote_dispatch()
        .pause_point(&format!("origin-report-admit:{correlation_id}"))
        .await;

    // Deduplicate against origin thread's log.
    {
        let prior = match host
            .input_with_key(&dispatched.origin_thread_id, &req_key)
            .await
        {
            Ok(prior) => prior,
            Err(error) => return *error,
        };
        if let Some(input_id) = prior {
            if let Some(grant) = &granted {
                host.inner
                    .mesh
                    .remote_dispatch()
                    .attachment_receiver()
                    .finish(grant);
            }
            if is_terminal_report(status) {
                host.inner
                    .mesh
                    .remote_dispatch()
                    .settle_awaited(host, &correlation_id);
            }
            return SurfaceResult::ok(json!({
                "delivered": true,
                "deduplicated": true,
                "inputId": input_id,
                "originThreadId": dispatched.origin_thread_id,
            }));
        }
    }

    // B-14: an inbox launch's routine report without files goes to the launcher's board
    // (enrolling the remote thread there) and wakes nobody; else, or if the board cannot take
    // it, it wakes below. After the log check, so a report that woke the origin stays its wake.
    let origin = &dispatched.origin_thread_id;
    let parts = (
        remote_partition(full_peer),
        crate::bot::capabilities::board_partition(host, origin),
    );
    let report = (summary.as_str(), req_key.as_str());
    if quiet
        && granted.is_none()
        && host
            .board()
            .inbox_report((origin, &remote_thread_id), parts, status, report)
            .await
    {
        if is_terminal_report(status) {
            (host.inner.mesh.remote_dispatch()).settle_awaited(host, &correlation_id);
        }
        let answer = json!({"delivered": true, "delivery": "inbox", "originThreadId": origin});
        return SurfaceResult::ok(answer);
    }
    let framed = frame_remote_report_block(
        &dispatched.remote_peer_name,
        &correlation_id,
        remote_thread_id.as_str(),
        sequence,
        status,
        &summary,
        source,
    );
    let wake = NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::Child {
            thread_id: remote_thread_id,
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
    };
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    // A completed run end is admitted under the launcher's wake admission lock and checked there,
    // right before it is enqueued: the other machine still sends the run ends of a thread the
    // launcher unwatched (`thread.unwatch` with host), and once that unwatch answered, a completed
    // one never wakes the launcher.
    let admission = (source == OriginReportSource::Runtime
        && status == OriginReportStatus::Completed)
        .then(|| {
            host.inner
                .mesh
                .remote_dispatch()
                .wake_admission(&dispatched.origin_thread_id)
        });
    let admitted = match &admission {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    if admitted.is_some()
        && host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .persisted
            .unwatched_dispatches
            .contains(&correlation_id)
    {
        return SurfaceResult::ok(json!({
            "delivered": false,
            "suppressed": true,
            "originThreadId": dispatched.origin_thread_id,
        }));
    }
    host.inner
        .mesh
        .remote_dispatch()
        .pause_point(&format!("origin-report-enqueue:{correlation_id}"))
        .await;
    // Only the decision and the send to the launcher's mailbox hold the admission lock: the
    // actor's answer is awaited after it, so an unwatch never waits on a busy launcher actor. A
    // run end GOAT observed carries no files; one that does keeps the lock through its delivery.
    let delivered = if admitted.is_some() && files.attachments.is_empty() {
        let origin = &dispatched.origin_thread_id;
        let sent = crate::core::commands::ask_send(host, origin, |tx| Msg::Wake(wake, tx), |_| {});
        drop(admitted);
        match sent {
            Ok(reply) => reply.await,
            Err(refusal) => Err(refusal),
        }
        .map_err(crate::mcp::agent_attachments::DeliverError::Refused)
    } else {
        crate::mcp::agent_attachments::deliver(
            host,
            &dispatched.origin_thread_id,
            wake,
            files.attachments,
            crate::mcp::agent_attachments::Delivery::Wake,
        )
        .await
    };
    match delivered {
        Ok(InputAck { input_id, .. }) => {
            if let Some(grant) = &granted {
                host.inner
                    .mesh
                    .remote_dispatch()
                    .attachment_receiver()
                    .finish(grant);
            }
            // Settled once its wake is in the origin's log, so the origin never looks idle between.
            if is_terminal_report(status) {
                host.inner
                    .mesh
                    .remote_dispatch()
                    .settle_awaited(host, &correlation_id);
            }
            SurfaceResult::ok(json!({
                "delivered": true,
                "inputId": input_id,
                "originThreadId": dispatched.origin_thread_id,
            }))
        }
        Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => refusal,
        Err(crate::mcp::agent_attachments::DeliverError::Refused(r)) => {
            SurfaceResult::err(ErrorCode::Internal, "internal", r.message, true)
        }
    }
}
