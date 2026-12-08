//! Organize, resend and read for remote threads, and remote thread context for batches.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// Remote `thread.organize` routed over Pen 2 ([MESH_CAP_REMOTE_ORGANIZE]): pins, snoozes,
/// settles or archives a thread on the machine that owns it. The caller's runtime mode goes along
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
    if matches!(
        input,
        goat2_contracts::ThreadOrganizeInput::MarkUnread { .. }
    ) {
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
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), peer_host).await {
            Ok(client) => client,
            Err(err) => return err,
        };
    if !client.supports_remote_organize {
        // An older peer would refuse the operation as a bad frame; nothing was sent.
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Update GOAT 2 on {} to organize its threads from another machine; nothing was changed there",
                client.peer_name
            ),
            false,
        );
    }
    // The handshake can take a while: the caller must still be live, in the same mode and out of
    // Plan mode right before the request leaves (as thread_send_remote).
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    match remote_send_ceiling(host, caller) {
        Ok(now) if now == caller_runtime_mode => {}
        Ok(now) => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "caller_changed",
                format!(
                    "This thread's runtime mode changed from {} to {} during the call; nothing was changed on {}.",
                    caller_runtime_mode.as_str(),
                    now.as_str(),
                    client.peer_name
                ),
                false,
            );
        }
        Err(e) => return e,
    }
    if host.is_plan_mode(caller).await || host.caller_in_plan_mode(caller).await {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "caller_changed",
            format!(
                "This thread switched to Plan mode during the call; nothing was changed on {}.",
                client.peer_name
            ),
            false,
        );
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
    let body = PeerRpcBody::OrganizeThread {
        caller_thread_id: caller.thread_id.clone(),
        caller_runtime_mode,
        input,
    };
    // A failure after sending is host_unavailable: the caller's key then stays taken and replays
    // outcome_unknown, so the same key never reaches the peer twice.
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
        Err(err) => err,
    }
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
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), peer_host).await {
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
    if let Err(e) = verify_caller_active(host, caller).await {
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
    if host.is_plan_mode(caller).await || host.caller_in_plan_mode(caller).await {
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
        Err(err) => err,
    }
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
    // A read carries no brain fence (only agent writes do).
    match call_peer_rpc(
        host.inner.mesh.remote_dispatch(),
        peer_host,
        body,
        BrainStamp::NotGated,
    )
    .await
    {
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
        Err(err) => err,
    }
}

pub(super) const REMOTE_THREAD_CONTEXT_READ_LIMIT: u32 = 100;
pub(super) const REMOTE_THREAD_CONTEXT_MAX_CHARS_PER_ITEM: u32 = 1_500;
pub(super) const REMOTE_THREAD_CONTEXT_MAX_CHARS_PER_THREAD: usize = 8_000;
pub(super) const REMOTE_THREAD_CONTEXT_MAX_TOTAL_CHARS: usize = 24_000;
pub(super) const REMOTE_THREAD_CONTEXT_MAX_REASON_CHARS: usize = 240;
pub(super) const REMOTE_THREAD_CONTEXT_RPC_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn sanitize_context_reason(raw: &str) -> String {
    let collapsed = raw
        .chars()
        .map(|c| {
            if c == '\r' || c == '\n' || c == '\t' {
                ' '
            } else {
                c
            }
        })
        .filter(|c| !c.is_control())
        .collect::<String>();
    let trimmed = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() {
        return "remote read failed".to_owned();
    }
    clamp_chars(&trimmed, REMOTE_THREAD_CONTEXT_MAX_REASON_CHARS)
}

pub(super) fn format_remote_read_content(
    value: &Value,
    max_chars: usize,
) -> (Option<String>, String) {
    let title = value
        .get("card")
        .and_then(|c| c.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut entries: Vec<String> = Vec::new();
    let mut last_user_text: Option<String> = None;
    if let Some(raw_lines) = value.get("lines").and_then(Value::as_array) {
        for raw_line in raw_lines {
            let Ok(line) = serde_json::from_value::<goat2_contracts::LogLine>(raw_line.clone())
            else {
                continue;
            };
            match line.event {
                LogEvent::InputAccepted(input) => {
                    let text = input.text.trim();
                    if !text.is_empty() {
                        last_user_text = Some(text.to_owned());
                        entries.push(format!("User: {text}"));
                    }
                }
                LogEvent::ItemCompleted(ic) => match ic.item.body {
                    goat2_contracts::TurnItemBody::UserMessage { text, .. } => {
                        let text = text.trim();
                        if !text.is_empty() && last_user_text.as_deref() != Some(text) {
                            last_user_text = Some(text.to_owned());
                            entries.push(format!("User: {text}"));
                        }
                    }
                    goat2_contracts::TurnItemBody::AssistantMessage { text, .. } => {
                        let text = text.trim();
                        if !text.is_empty() {
                            last_user_text = None;
                            entries.push(format!("Assistant: {text}"));
                        }
                    }
                    goat2_contracts::TurnItemBody::ProposedPlan { markdown, .. } => {
                        let text = markdown.trim();
                        if !text.is_empty() {
                            last_user_text = None;
                            entries.push(format!("Proposed plan: {text}"));
                        }
                    }
                    _ => {}
                },
                LogEvent::UserNotified(n) => {
                    let text = n.text.trim();
                    if !text.is_empty() {
                        last_user_text = None;
                        entries.push(format!("Assistant: {text}"));
                    }
                }
                LogEvent::ChildReported(r) => {
                    let text = r.summary.trim();
                    if !text.is_empty() {
                        last_user_text = None;
                        entries.push(format!("Child report: {text}"));
                    }
                }
                _ => {}
            }
        }
    }

    if entries.is_empty()
        && let Some(excerpt) = value
            .get("card")
            .and_then(|c| c.get("latestAnswerExcerpt"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        entries.push(format!("Latest excerpt: {excerpt}"));
    }

    if entries.is_empty() {
        return (title, "(no messages yet)".to_owned());
    }

    // Keep the most recent entries within the character budget.
    let mut kept_rev: Vec<String> = Vec::new();
    let mut used_chars = 0usize;
    let mut truncated = false;
    for entry in entries.into_iter().rev() {
        let entry_chars = entry.chars().count();
        let sep = usize::from(!kept_rev.is_empty());
        if used_chars + sep + entry_chars <= max_chars {
            used_chars += sep + entry_chars;
            kept_rev.push(entry);
        } else {
            if kept_rev.is_empty() && max_chars > 0 {
                kept_rev.push(clamp_chars(&entry, max_chars));
            }
            truncated = true;
            break;
        }
    }
    kept_rev.reverse();
    let mut body = String::new();
    if truncated {
        body.push_str("[earlier messages omitted]\n");
    }
    body.push_str(&kept_rev.join("\n"));
    (title, body)
}

pub(super) async fn fetch_one_remote_thread_context(
    host: &Host,
    caller_thread_id: &ThreadId,
    machine: &MachineRef,
    thread_id: &str,
    max_chars: usize,
) -> crate::screen::ResolvedRemoteThreadContext {
    let Some(target_device_id) = resolve_target_machine(host, machine) else {
        return crate::screen::ResolvedRemoteThreadContext::Local;
    };
    let label = {
        let trimmed = machine.name.trim();
        if trimmed.is_empty() {
            target_device_id.clone()
        } else {
            trimmed.to_owned()
        }
    };
    let svc = &host.inner.mesh.remote_dispatch();
    let Some(dialer) = svc.current_dialer() else {
        return crate::screen::ResolvedRemoteThreadContext::Unavailable {
            machine_name: label,
            machine_node_id: target_device_id,
            reason: "this machine is not connected to a Pen mesh".to_owned(),
        };
    };
    let dial_target = dialer
        .resolve_ui_device(&target_device_id)
        .unwrap_or_else(|| target_device_id.clone());
    let timeout = REMOTE_THREAD_CONTEXT_RPC_TIMEOUT.min(svc.timeout());
    let read_fut = async {
        let mut client = open_and_handshake_peer_rpc(svc, &dial_target).await?;
        if client.peer_device_id != target_device_id {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return Err(SurfaceResult::err(
                ErrorCode::Unavailable,
                "identity_changed",
                "remote machine identity did not match",
                false,
            ));
        }
        send_peer_rpc(
            client,
            PeerRpcBody::ReadThreadOptions {
                caller_thread_id: caller_thread_id.clone(),
                args: ThreadReadArgs {
                    thread_id: ThreadId::new(thread_id),
                    host: None,
                    before: None,
                    limit: Some(REMOTE_THREAD_CONTEXT_READ_LIMIT),
                    view: Some("messages".to_owned()),
                    tail: None,
                    after_position: None,
                    run_limit: None,
                    max_chars_per_item: Some(REMOTE_THREAD_CONTEXT_MAX_CHARS_PER_ITEM),
                },
            },
        )
        .await
    };

    match tokio::time::timeout(timeout, read_fut).await {
        Ok(Ok((resp, _, peer_name))) if resp.ok => {
            let effective_name = if !machine.name.trim().is_empty() {
                machine.name.trim().to_owned()
            } else if !peer_name.trim().is_empty() {
                peer_name.trim().to_owned()
            } else {
                target_device_id.clone()
            };
            let value = resp.value.unwrap_or_else(|| json!({}));
            let (title, content) = format_remote_read_content(&value, max_chars);
            crate::screen::ResolvedRemoteThreadContext::Content {
                machine_name: effective_name,
                machine_node_id: target_device_id,
                title,
                content,
            }
        }
        Ok(Ok((resp, _, _))) => {
            let reason = match resp.error {
                Some(err) if err.code == ErrorCode::PermissionDenied => {
                    "peer is not authorized for cross-host thread reads (not a full peer)"
                        .to_owned()
                }
                Some(err) if err.code == ErrorCode::NotFound => {
                    "thread not found on remote machine".to_owned()
                }
                Some(err) => sanitize_context_reason(&err.message),
                None => "remote peer returned an error".to_owned(),
            };
            crate::screen::ResolvedRemoteThreadContext::Unavailable {
                machine_name: label,
                machine_node_id: target_device_id,
                reason,
            }
        }
        Ok(Err(surface_err)) => {
            let reason = match surface_err {
                SurfaceResult::Error { error } => sanitize_context_reason(&error.message),
                _ => "peer is unreachable".to_owned(),
            };
            crate::screen::ResolvedRemoteThreadContext::Unavailable {
                machine_name: label,
                machine_node_id: target_device_id,
                reason,
            }
        }
        Err(_) => crate::screen::ResolvedRemoteThreadContext::Unavailable {
            machine_name: label,
            machine_node_id: target_device_id,
            reason: "timed out contacting peer".to_owned(),
        },
    }
}

/// Resolves remote `@thread` composer context records (those with `machine: Some(_)`) for each
/// trusted input in a turn batch through L1 S5's cross-host peer read (`ReadThreadOptions`).
///
/// Always fails closed: unreachable peers, non-full peers, identity mismatches, or missing remote
/// threads become [`crate::screen::ResolvedRemoteThreadContext::Unavailable`] and NEVER fall back
/// to a local thread with the same id. Records without `machine` are untouched.
pub(crate) async fn resolve_remote_thread_contexts_for_batch(
    host: &Host,
    caller_thread_id: &ThreadId,
    batch_records: &[&[goat2_contracts::ComposerContextRecord]],
) -> Vec<HashMap<String, crate::screen::ResolvedRemoteThreadContext>> {
    let has_remote = batch_records.iter().any(|records| {
        records.iter().any(|r| {
            matches!(
                r,
                goat2_contracts::ComposerContextRecord::Thread {
                    machine: Some(_),
                    ..
                }
            )
        })
    });
    if !has_remote {
        return vec![HashMap::new(); batch_records.len()];
    }

    let mut cache: HashMap<(String, String), crate::screen::ResolvedRemoteThreadContext> =
        HashMap::new();
    let mut remaining_budget = REMOTE_THREAD_CONTEXT_MAX_TOTAL_CHARS;
    let mut out = Vec::with_capacity(batch_records.len());

    for records in batch_records {
        let mut per_input = HashMap::new();
        for record in *records {
            let goat2_contracts::ComposerContextRecord::Thread {
                mention_id,
                thread_id,
                machine: Some(machine),
                ..
            } = record
            else {
                continue;
            };
            if per_input.contains_key(mention_id.as_str()) {
                continue;
            }
            let cache_key = (machine.node_id.clone(), thread_id.clone());
            let resolved = if let Some(cached) = cache.get(&cache_key) {
                cached.clone()
            } else {
                let per_thread_budget =
                    REMOTE_THREAD_CONTEXT_MAX_CHARS_PER_THREAD.min(remaining_budget.max(256));
                let fetched = fetch_one_remote_thread_context(
                    host,
                    caller_thread_id,
                    machine,
                    thread_id,
                    per_thread_budget,
                )
                .await;
                if let crate::screen::ResolvedRemoteThreadContext::Content { content, .. } =
                    &fetched
                {
                    remaining_budget = remaining_budget.saturating_sub(content.chars().count());
                }
                cache.insert(cache_key, fetched.clone());
                fetched
            };
            per_input.insert(mention_id.clone(), resolved);
        }
        out.push(per_input);
    }
    out
}
