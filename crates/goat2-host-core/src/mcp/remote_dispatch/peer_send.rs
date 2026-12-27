//! Peer-side organize, resend and send, and organize receipts.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// Peer side of `thread_organize_remote`: the remote-send rule picks the thread and its ceiling
/// ([remote_write_target]); the change runs through the same ceiling-checked paths an outside MCP
/// client's organize uses, so a runtime-mode raise racing it is refused atomically. A repeat of
/// the same clientRequestId answers the recorded result without applying it again.
pub(super) async fn handle_remote_organize(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    input: goat2_contracts::ThreadOrganizeInput,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    use crate::thread_actions::OrganizeOp;
    use goat2_contracts::ThreadOrganizeInput as In;
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let (Some(thread_id), Some(key), None) = (
        input.thread_id().cloned(),
        input
            .client_request_id()
            .map(|k| k.as_str().to_owned())
            .filter(|k| valid_id_token(k)),
        input.host(),
    ) else {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "a peer organize names its thread and a valid clientRequestId, and no other host",
            false,
        );
    };
    // Resolve each endpoint independently. Workers need both launch bindings, which
    // may have different ceilings. Check before looking up even a completed receipt.
    let target = |id: &ThreadId| {
        remote_write_target(
            host,
            peer,
            &caller_thread_id,
            Some(caller_runtime_mode.clone()),
            id,
            access,
        )
    };
    let (card, ceiling, _) = match target(&thread_id) {
        Ok(target) => target,
        Err(e) => return *e,
    };
    let receipt_key = format!("{}:{}:organize:{key}", peer.node_id, caller_thread_id);
    let fingerprint = match serde_json::to_vec(&input) {
        Ok(bytes) => format!("{:x}", Sha256::digest(bytes)),
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "invalid organize request",
                false,
            );
        }
    };
    // mark_unread changes nothing here, so it needs no key.
    enum Act {
        Op(OrganizeOp),
        DisplayParent(Option<(ThreadId, RuntimeMode)>),
        Detach,
        SetProject(Option<goat2_contracts::ProjectId>),
        Direct(goat2_contracts::ThreadOrganizeInput),
    }
    let archiving = matches!(input, In::Archive { .. });
    let act = match input {
        In::Reparent {
            parent_thread_id, ..
        } => match target(&parent_thread_id) {
            Ok((parent, limit, _)) => Act::DisplayParent(Some((parent.id, limit))),
            Err(e) => return *e,
        },
        In::Unparent { .. } => Act::DisplayParent(None),
        In::Detach { .. } => Act::Detach,
        In::SetProject { project_id, .. } => Act::SetProject(project_id),
        In::Settle { .. } => Act::Op(OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        }),
        In::Unsettle { .. } => Act::Op(OrganizeOp::Unsettle),
        In::Snooze { snoozed_until, .. } => Act::Op(OrganizeOp::Snooze {
            snoozed_until: snoozed_until.0,
        }),
        In::Unsnooze { .. } => Act::Op(OrganizeOp::Unsnooze),
        In::MarkUnread { .. } => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "not_available",
                "mark_unread is not available in this host build yet",
                false,
            );
        }
        other => Act::Direct(other),
    };
    let reserved = match reserve_organize_receipt(host, &receipt_key, fingerprint) {
        Ok(reserved) => reserved,
        Err(answer) => return *answer,
    };
    // Again after the receipt was written: the sender's brain fence may have run out (#6312).
    let svc = host.inner.mesh.remote_dispatch();
    svc.pause_point("remote_organize_reserved").await;
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return finish_organize_receipt(host, reserved, &card.id, refused);
    }
    let settled =
        |done: Result<goat2_contracts::ThreadCard, crate::core::actor::Refusal>| match done {
            Ok(card) => SurfaceResult::ok(json!({ "sequence": card.applied_seq })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        };
    let result = match act {
        Act::Detach => settled(host.detach_thread(&card.id, Some(ceiling.clone())).await),
        Act::SetProject(project) => settled(
            Box::pin(host.set_thread_project(&card.id, project.as_ref(), Some(ceiling.clone())))
                .await,
        ),
        Act::DisplayParent(parent) => host.set_thread_parent(
            &card.id,
            parent.as_ref().map(|(id, _)| id),
            Some(&ceiling),
            parent.as_ref().map(|(_, limit)| limit),
        ),
        Act::Direct(action) => host.apply_outside_client_organize(&card.id, action, &ceiling),
        Act::Op(op) => settled(
            host.organize_with_ceiling(&card.id, op, ceiling.clone())
                .await,
        ),
    };
    // An archived thread asks nobody to resend any more (as a local archive).
    if archiving && matches!(result, SurfaceResult::Ok { .. }) {
        host.drop_resends_on_archive(
            &card.id,
            &peer_caller_label(peer, &caller_thread_id),
            ceiling.clone(),
        )
        .await;
    }
    finish_organize_receipt(host, reserved, &card.id, result)
}

/// Who a peer's call acts as, in the words the thread's log keeps.
pub(super) fn peer_caller_label(peer: &Peer, caller_thread_id: &ThreadId) -> String {
    format!("thread {caller_thread_id} on {}", peer.node_id)
}

/// Peer side of `thread_resend_remote`: the remote-send rule picks the thread and its ceiling
/// ([remote_write_target]: the thread's launcher there, or for a full peer any thread, never
/// above the caller's runtime mode); the answer runs in the thread's actor under that ceiling
/// (`Host::apply_thread_resend`). The same clientRequestId answers the recorded result without
/// applying it again (the organize receipt store, its own key space).
#[allow(clippy::too_many_arguments)] // reason: one operation's fields, as its callers hold them (moved unchanged)
pub(super) async fn handle_remote_resend(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    thread_id: ThreadId,
    choice: crate::api::ResendChoice,
    client_request_id: String,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    if !valid_id_token(&client_request_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "a peer resend names a valid clientRequestId",
            false,
        );
    }
    let (card, ceiling, _launcher) = match remote_write_target(
        host,
        peer,
        &caller_thread_id,
        Some(caller_runtime_mode),
        &thread_id,
        access,
    ) {
        Ok(target) => target,
        Err(e) => return *e,
    };
    let receipt_key = format!(
        "{}:{}:resend:{client_request_id}",
        peer.node_id, caller_thread_id
    );
    let fingerprint = format!(
        "{:x}",
        Sha256::digest(format!("resend\n{}\n{}", card.id, choice.as_str()))
    );
    let reserved = match reserve_organize_receipt(host, &receipt_key, fingerprint) {
        Ok(reserved) => reserved,
        Err(answer) => return *answer,
    };
    let result = host
        .apply_thread_resend(
            &card.id,
            choice,
            ceiling,
            peer_caller_label(peer, &caller_thread_id),
        )
        .await;
    finish_organize_receipt(host, reserved, &card.id, result)
}

/// A peer organize key being applied here. Dropped without [finish_organize_receipt] (the RPC was
/// cancelled mid-change), its pending receipt stays: the key then answers unknown_outcome.
pub(super) struct OrganizeInFlight {
    host: Host,
    key: String,
}

impl Drop for OrganizeInFlight {
    fn drop(&mut self) {
        let mut state = self
            .host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        state.in_flight_organize.remove(&self.key);
    }
}

pub(super) fn receipt_store_unavailable() -> Box<SurfaceResult> {
    Box::new(SurfaceResult::err(
        ErrorCode::Unavailable,
        "receipt_store_unavailable",
        "This machine cannot record the call's clientRequestId right now, so nothing was changed; try again later",
        true,
    ))
}

/// Answers a key seen before (its recorded result, in_progress while it runs, unknown_outcome
/// when an earlier run never recorded its end, idempotency_mismatch for another action), or
/// durably reserves it as pending before anything changes: a crash after the change then leaves
/// a pending receipt, never a second change. Storage that cannot be written refuses the call.
pub(super) fn reserve_organize_receipt(
    host: &Host,
    key: &str,
    fingerprint: String,
) -> Result<OrganizeInFlight, Box<SurfaceResult>> {
    let svc = &host.inner.mesh.remote_dispatch();
    let mut state = svc.state.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(receipt) = state.persisted.organize_receipts.get(key) {
        if receipt.fingerprint != fingerprint {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::Conflict,
                "idempotency_mismatch",
                "clientRequestId already used with a different organize action",
                false,
            )));
        }
        return Err(Box::new(match &receipt.response {
            Some(response) => {
                let mut value = response.clone();
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("deduplicated".to_owned(), json!(true));
                }
                SurfaceResult::ok(value)
            }
            None if state.in_flight_organize.contains(key) => SurfaceResult::err(
                ErrorCode::Conflict,
                "in_progress",
                "This clientRequestId is still being applied on this machine; read the thread before trying again",
                true,
            ),
            None => SurfaceResult::err(
                ErrorCode::UnknownOutcome,
                "unknown_outcome",
                "An earlier call with this clientRequestId may have changed the thread before its result was recorded; read the thread with host before trying again with a new clientRequestId",
                false,
            ),
        }));
    }
    if svc.persist_blocked || svc.state_path.is_none() {
        return Err(receipt_store_unavailable());
    }
    let now = chrono::Utc::now().timestamp();
    let receipts = &mut state.persisted.organize_receipts;
    receipts.retain(|_, r| now.saturating_sub(r.at) < ORGANIZE_RECEIPT_HOLD_SECS);
    while receipts.len() >= MAX_ORGANIZE_RECEIPTS {
        let Some(oldest) = receipts
            .iter()
            .min_by_key(|(_, r)| r.at)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        receipts.remove(&oldest);
    }
    receipts.insert(
        key.to_owned(),
        OrganizeReceipt {
            fingerprint,
            response: None,
            at: now,
        },
    );
    if svc.persist_ui_locked(&state.persisted).is_err() {
        state.persisted.organize_receipts.remove(key);
        return Err(receipt_store_unavailable());
    }
    state.in_flight_organize.insert(key.to_owned());
    Ok(OrganizeInFlight {
        host: host.clone(),
        key: key.to_owned(),
    })
}

/// Records a peer organize's end for its key: a success is kept and replayed; a refusal drops the
/// reservation, so the same call runs again once its cause is gone (as a UI launch's refusal).
pub(super) fn finish_organize_receipt(
    host: &Host,
    reserved: OrganizeInFlight,
    thread_id: &ThreadId,
    result: SurfaceResult,
) -> SurfaceResult {
    let svc = &host.inner.mesh.remote_dispatch();
    let result = match result {
        SurfaceResult::Ok { mut value, .. } => {
            if let Some(obj) = value.as_object_mut() {
                obj.insert("threadId".to_owned(), json!(thread_id));
            }
            SurfaceResult::ok(value)
        }
        other => other,
    };
    {
        let mut state = svc.state.lock().unwrap_or_else(|p| p.into_inner());
        match &result {
            SurfaceResult::Ok { value, .. } => {
                if let Some(receipt) = state.persisted.organize_receipts.get_mut(&reserved.key) {
                    receipt.response = Some(value.clone());
                }
            }
            _ => {
                state.persisted.organize_receipts.remove(&reserved.key);
            }
        }
        // The change already happened: a failed write keeps the receipt in memory for this host
        // start, and after a restart the pending one on disk answers unknown_outcome.
        if let Err(error) = svc.persist_ui_locked(&state.persisted) {
            tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch", %error, "a peer organize receipt could not be recorded");
        }
    }
    drop(reserved);
    result
}

#[allow(clippy::too_many_arguments)] // reason: one operation's fields, as its callers hold them (moved unchanged)
pub(super) async fn handle_remote_send(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: Option<RuntimeMode>,
    thread_id: ThreadId,
    text: String,
    mode: Option<InputMode>,
    client_request_id: Option<String>,
    inside_origin: bool,
    access: Option<&PeerAccess>,
    files: AgentFiles,
    exchange: Option<&goat2_host_peer::rpc::PeerExchange>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let (card, effective_ceiling, launcher) = match remote_write_target(
        host,
        peer,
        &caller_thread_id,
        caller_runtime_mode,
        &thread_id,
        access,
    ) {
        Ok(target) => target,
        Err(e) => return *e,
    };
    // A peer thread that is not the target's launcher sends as another thread: its key prefix tells
    // the target's actor so it never undoes a person's Stop (docs/lanes/MCP-T3.md section 1).
    let prefix = if launcher {
        "remote"
    } else {
        crate::core::actor::FOREIGN_PEER_SEND
    };
    if crate::bot::registry::bot_of_thread(host, &card.id).is_some_and(|b| b.archived_at.is_some())
    {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "this bot is archived; restore it before sending messages",
            false,
        );
    }
    // A mixed-version peer can send an open enum. Reject even a replay before consulting the log.
    if matches!(mode, Some(InputMode::Unknown(_))) {
        return crate::core::peer_exec::thread_send_refusal(crate::core::actor::unknown_send_mode());
    }
    if text.trim().is_empty() && files.attachments.is_empty() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "text must not be empty unless attachments are provided",
            false,
        );
    }
    if text.len() > BLOB_THRESHOLD_BYTES {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            "text is larger than 64 KB",
            false,
        );
    }
    if client_request_id
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId must be 1 to 256 non-control characters",
            false,
        );
    }
    let key = client_request_id
        .as_deref()
        .map(|k| format!("{prefix}:{}:{}:send:{k}", peer.node_id, caller_thread_id));
    if let Some(key) = &key {
        // A retry finds its first delivery under either prefix (the sender's standing may have
        // changed, or the first delivery came from a host before the prefix existed).
        let rest = key.split_once(':').map_or("", |(_, rest)| rest);
        let spellings = [
            format!("remote:{rest}"),
            format!(
                "{FOREIGN}:{rest}",
                FOREIGN = crate::core::actor::FOREIGN_PEER_SEND
            ),
        ];
        let lines = match host.whole_log(&card.id).await {
            Ok(lines) => lines,
            Err(e) => return *e,
        };
        if let Some((input_id, seq)) = lines.into_iter().find_map(|l| match l.event {
            LogEvent::InputAccepted(i) if spellings.contains(&i.client_request_id) => {
                Some((i.input_id, l.seq))
            }
            _ => None,
        }) {
            return SurfaceResult::ok(json!({
                "threadId": card.id,
                "inputId": input_id,
                "messageId": input_id,
                "baselineSeq": seq.saturating_sub(1),
                "deduplicated": true,
            }));
        }
    }
    let (device, name) = host
        .inner
        .mesh
        .remote_dispatch()
        .current_dialer()
        .and_then(|dialer| dialer.bound_peer_identity(&peer.node_id))
        .unwrap_or_else(|| (peer.node_id.clone(), peer.name.clone()));
    let environment = if name.is_empty() || name == device {
        device
    } else {
        format!("{} ({})", name, device)
    };
    let actor = goat2_contracts::Actor::Agent;
    let sender = crate::core::instructions::MessageSender {
        raw_text: &text,
        created_by: Some(&actor),
        sender_thread_id: Some(&caller_thread_id),
        remote_environment_id: Some(&environment),
        ..Default::default()
    };
    let written = text.clone();
    let text = crate::core::instructions::with_message_sender_note(&sender, &text);
    // An agent's files (lane AT): uploaded under a grant prepared for this very send.
    let granted = match granted_files(
        host,
        peer,
        &caller_thread_id,
        &goat2_host_peer::rpc::AgentAttachmentOp::Send {
            thread_id: thread_id.clone(),
        },
        client_request_id.as_deref(),
        &files,
    ) {
        Ok(granted) => granted,
        Err(refusal) => return refusal,
    };
    let input = NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::System,
        created_by: Some(goat2_contracts::Actor::Agent),
        // A peer's thread id is not a local thread (v1 `remoteSender.ts:52-56`).
        sender_thread_id: None,
        creation_source: Some(goat2_contracts::CreationSource::Mcp),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        text,
        attachments: Vec::new(),
        mode: crate::core::actor::agent_send_mode(mode),
        client_request_id: key.unwrap_or_else(|| {
            format!(
                "{prefix}:{}:{}:send:{}",
                peer.node_id,
                caller_thread_id,
                new_id("call")
            )
        }),
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    // Only the thread's own launcher, on a machine that may drive threads here, vouches for its
    // message. Set before the input can start a run, and taken back when it is refused.
    let vouched = inside_origin
        && launcher
        && access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads));
    let input_key = input.client_request_id.clone();
    let dispatch = host.inner.mesh.remote_dispatch();
    let vouch = |vouched| {
        let mut state = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        state.vouched_sends.set(&card.id, &input_key, vouched);
    };
    // Where to look for this input's line afterwards (`baselineSeq`).
    let before_send = host.inner.store.card(&card.id).map_or(0, |c| c.applied_seq);
    // Right before the input is queued (a keyed send read the log first).
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    // Bots count what they send each other, across machines too.
    let message = crate::bot::runtime::PeerMessage {
        node: &peer.node_id,
        name: &peer.name,
        from_thread: &caller_thread_id,
        to_thread: &card.id,
        key: &input.client_request_id,
        text: &written,
        exchange,
    };
    let ticket = match host.bot_runtime().receive_exchange(host, &message) {
        Ok(ticket) => ticket,
        Err(refusal) => return refusal,
    };
    vouch(vouched);
    let delivered = crate::mcp::agent_attachments::deliver(
        host,
        &card.id,
        input,
        files.attachments,
        crate::mcp::agent_attachments::Delivery::InputWithCeiling(effective_ceiling),
    )
    .await;
    if delivered.is_err() {
        vouch(false);
    }
    match delivered {
        Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => refusal,
        Ok(InputAck {
            input_id, run_id, ..
        }) => {
            if let Some((grant, _)) = &granted {
                host.inner
                    .mesh
                    .remote_dispatch()
                    .attachment_receiver()
                    .finish(grant);
            }
            if let Some(ticket) = ticket {
                ticket.sent(&input_id);
            }
            let mut value = json!({
                "threadId": card.id,
                "inputId": input_id,
                "messageId": input_id,
                "steeredInto": run_id,
            });
            host.add_baseline(&mut value, &card.id, &input_id, before_send)
                .await;
            SurfaceResult::ok(value)
        }
        Err(crate::mcp::agent_attachments::DeliverError::Refused(r))
            if r.code == crate::api::Reason::RuntimeModeEscalationDenied =>
        {
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                r.message,
                false,
            )
        }
        Err(crate::mcp::agent_attachments::DeliverError::Refused(r)) => {
            crate::core::peer_exec::thread_send_refusal(r)
        }
    }
}
