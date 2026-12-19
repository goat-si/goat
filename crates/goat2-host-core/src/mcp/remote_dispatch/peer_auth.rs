//! Peer authorization, agent files and agent attachment preparation.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// Strictly verify that `(peer.node_id, caller_thread_id)` is authorized to access `thread_id` on
/// this host. Never leaks whether an unauthorized thread exists.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(super) fn authorize_peer_thread_with_ceiling(
    host: &Host,
    peer: &Peer,
    caller_thread_id: &ThreadId,
    thread_id: &ThreadId,
) -> Result<(ThreadCard, RuntimeMode), Box<SurfaceResult>> {
    let binding_ceiling = {
        let guard = host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard
            .persisted
            .origin_bindings
            .get(thread_id.as_str())
            .filter(|b| {
                b.origin_peer_node_id == peer.node_id && &b.origin_thread_id == caller_thread_id
            })
            .map(|b| b.runtime_mode_ceiling.clone())
    };
    let Some(binding_ceiling) = binding_ceiling else {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_authorized",
            "Peer caller is not authorized to access this thread",
            false,
        )));
    };
    let card = host.inner.store.card(thread_id).ok_or_else(|| {
        Box::new(SurfaceResult::err(
            ErrorCode::NotFound,
            "thread_not_found",
            "remote thread not found",
            false,
        ))
    })?;
    Ok((card, binding_ceiling))
}

pub(super) fn authorize_peer_thread(
    host: &Host,
    peer: &Peer,
    caller_thread_id: &ThreadId,
    thread_id: &ThreadId,
) -> Result<ThreadCard, Box<SurfaceResult>> {
    authorize_peer_thread_with_ceiling(host, peer, caller_thread_id, thread_id)
        .map(|(card, _)| card)
}

/// Returns the stricter (less permissive) of `binding` and `caller`. Unknown runtime modes fail
/// closed to `ApprovalRequired`.
pub(super) fn strictest_runtime_mode(
    binding: RuntimeMode,
    caller: Option<RuntimeMode>,
) -> RuntimeMode {
    let Some(caller) = caller else {
        return binding;
    };
    let binding_exceeds_caller = crate::bot::routing::exceeds(&caller, &binding);
    let caller_exceeds_binding = crate::bot::routing::exceeds(&binding, &caller);
    match (binding_exceeds_caller, caller_exceeds_binding) {
        (true, true) => RuntimeMode::ApprovalRequired,
        (true, false) => caller,
        (false, _) => binding,
    }
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(super) fn authorize_bound_peer(
    host: &Host,
    peer: &Peer,
    caller: &ThreadId,
) -> Result<(), SurfaceResult> {
    if valid_id_token(caller.as_str())
        && host
            .inner
            .mesh
            .remote_dispatch()
            .current_dialer()
            .is_some_and(|dialer| dialer.is_bound_peer(&peer.node_id))
    {
        Ok(())
    } else {
        Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_authorized",
            "Peer caller is not an authorized bound mesh member",
            false,
        ))
    }
}

/// The thread a peer's write (`thread.send`, `thread.organize`) reaches here and the runtime
/// mode ceiling it runs under: the thread's launcher on that peer (launch binding ceiling, never
/// above `caller_runtime_mode`), or, only for a full peer (`RemoteThreads`), any thread at most
/// `caller_runtime_mode` (`ApprovalRequired` when absent). The bool is true for the launcher.
/// An agent's admitted files carried to the peer behind `client` for `op` (lane AT): the grant and
/// the owner's uploads for the operation that follows on the same stream, or none when the owner
/// says the operation already happened. A peer without [goat2_host_peer::peer::MESH_CAP_REMOTE_ATTACHMENTS]
/// is refused with nothing sent. A keyed call whose files cannot be admitted now still gets its
/// first answer when the operation already happened (the owner is asked with an empty manifest).
#[allow(clippy::too_many_arguments)] // reason: one remote operation's identity, as its callers hold it
pub(super) async fn carry_agent_files(
    host: &Host,
    client: &mut PeerRpcClient,
    caller: &Caller,
    caller_runtime_mode: RuntimeMode,
    op: goat2_host_peer::rpc::AgentAttachmentOp,
    key: &str,
    keyed: bool,
    admitted: Result<Vec<crate::assets::agent_files::AdmittedFile>, SurfaceResult>,
) -> Result<AgentFiles, SurfaceResult> {
    let name = client.peer_name.clone();
    if !client.supports_agent_attachments {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Update GOAT 2 on {name} to send it attachments: it cannot take them yet, so nothing was sent"
            ),
            false,
        ));
    }
    let (files, refusal) = match admitted {
        Ok(files) => (files, None),
        Err(refusal) if keyed => (Vec::new(), Some(refusal)),
        Err(refusal) => return Err(refusal),
    };
    let forwarded = crate::mcp::remote_attachments::forward_agent_files(
        host,
        client,
        &name,
        &caller.thread_id,
        caller_runtime_mode,
        op,
        key,
        files,
    )
    .await;
    // The transfer had its own deadlines; the operation gets a full one of its own.
    client.deadline = tokio::time::Instant::now() + host.inner.mesh.remote_dispatch().rpc_timeout();
    match forwarded {
        Ok(None) => Ok(AgentFiles::default()),
        Ok(Some(_)) if refusal.is_some() => Err(refusal.expect("refusal")),
        Ok(Some((grant, attachments))) => Ok(AgentFiles {
            grant: Some(grant),
            attachments,
        }),
        Err(error) => Err(SurfaceResult::Error {
            error: crate::api::SurfaceError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            },
        }),
    }
}

/// An agent's files with an operation (lane AT, docs/design/agent-attachments.md): the grant they
/// were uploaded under and the owner's uploads the operation names.
#[derive(Debug, Clone, Default)]
pub struct AgentFiles {
    pub grant: Option<String>,
    pub attachments: Vec<goat2_contracts::ChatAttachment>,
}

/// The grant an operation's files were uploaded under, checked against this very operation: the
/// same Pen-proved peer, calling thread, operation and key, one upload per manifest entry, each made
/// under the grant's keys. `None` without files.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the peer handlers' refusal type
pub(super) fn granted_files(
    host: &Host,
    peer: &Peer,
    caller_thread_id: &ThreadId,
    op: &goat2_host_peer::rpc::AgentAttachmentOp,
    key: Option<&str>,
    files: &AgentFiles,
) -> Result<Option<(String, crate::mcp::remote_attachments::Grant)>, SurfaceResult> {
    use goat2_host_peer::rpc::AgentAttachmentOp;
    if files.attachments.is_empty() {
        return Ok(None);
    }
    let refused = || {
        SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "attachment_not_granted",
            "these attachments were not prepared for this call; send it again",
            false,
        )
    };
    let Some(id) = files.grant.as_deref() else {
        return Err(refused());
    };
    let Some(grant) = host
        .inner
        .mesh
        .remote_dispatch()
        .attachment_receiver()
        .grant(&peer.node_id, id)
    else {
        return Err(refused());
    };
    // A launch's grant is its key's (each attempt has its own correlation id).
    let same_op = match (&grant.op, op) {
        (AgentAttachmentOp::Launch { .. }, AgentAttachmentOp::Launch { .. }) => true,
        (granted, asked) => granted == asked,
    };
    if &grant.caller != caller_thread_id
        || !same_op
        || key.is_some_and(|k| k != grant.key)
        || !crate::mcp::remote_attachments::granted(host, &grant, &files.attachments)
    {
        return Err(refused());
    }
    Ok(Some((id.to_owned(), grant)))
}

/// Whether a peer's keyed send already reached `thread` (either key spelling, as the send's own
/// dedupe reads it).
pub(super) async fn remote_send_delivered(
    host: &Host,
    thread: &ThreadId,
    peer: &Peer,
    caller_thread_id: &ThreadId,
    key: &str,
) -> Result<bool, SurfaceResult> {
    let rest = format!("{}:{}:send:{key}", peer.node_id, caller_thread_id);
    let spellings = [
        format!("remote:{rest}"),
        format!(
            "{FOREIGN}:{rest}",
            FOREIGN = crate::core::actor::FOREIGN_PEER_SEND
        ),
    ];
    let store = host.inner.store.clone();
    let tid = thread.clone();
    match tokio::task::spawn_blocking(move || store.read_after(&tid, 0)).await {
        Ok(Ok(lines)) => Ok(lines.iter().any(|l| {
            matches!(&l.event, LogEvent::InputAccepted(i) if spellings.contains(&i.client_request_id))
        })),
        // Unreadable: nothing is staged on a guess (fail closed, retryable).
        _ => Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "log_unreadable",
            "the thread's log could not be read; try again",
            true,
        )),
    }
}

/// `agent_attachment_prepare` on the owner: the caller is authorized for `op` as the operation
/// itself would authorize it; `done` when the operation already happened, else a grant for these
/// files.
#[allow(clippy::too_many_arguments)] // reason: one wire op's fields, as the other peer handlers
pub(super) async fn handle_agent_attachment_prepare(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    op: goat2_host_peer::rpc::AgentAttachmentOp,
    key: String,
    manifest: Vec<goat2_host_peer::rpc::AgentAttachmentManifestEntry>,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    use goat2_host_peer::rpc::{AgentAttachmentOp, AgentAttachmentPrepared};
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let sha_ok = |s: &str| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    // A report's key is its clientRequestId (or sequence) behind a `key:`/`seq:` prefix.
    let key_ok = match &op {
        AgentAttachmentOp::Report { .. } => key
            .strip_prefix("key:")
            .or_else(|| key.strip_prefix("seq:"))
            .is_some_and(valid_id_token),
        _ => valid_id_token(&key),
    };
    if !key_ok
        || manifest.len() > crate::assets::agent_files::AGENT_ATTACHMENTS_MAX
        || manifest.iter().any(|m| {
            m.name.trim().is_empty()
                || m.name.chars().count() > 255
                || !sha_ok(&m.sha256)
                || m.size_bytes == 0
                || m.size_bytes > goat2_contracts::limits::ATTACHMENT_FILE_MAX_BYTES
        })
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid attachment manifest",
            false,
        );
    }
    let (target, done) = match &op {
        AgentAttachmentOp::Send { thread_id } => {
            let (card, _, _) = match remote_write_target(
                host,
                peer,
                &caller_thread_id,
                Some(caller_runtime_mode),
                thread_id,
                access,
            ) {
                Ok(target) => target,
                Err(e) => return *e,
            };
            let done =
                match remote_send_delivered(host, &card.id, peer, &caller_thread_id, &key).await {
                    Ok(done) => done,
                    Err(refusal) => return refusal,
                };
            (Some(card.id), done)
        }
        AgentAttachmentOp::Launch { correlation_id } => {
            if !valid_id_token(correlation_id) {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "invalid correlationId",
                    false,
                );
            }
            let dedupe = format!("{}:{}:launch:{key}", peer.node_id, caller_thread_id);
            // A launch under this key names its files: others are a mismatch, for a reservation
            // too (PR 2 review r2). A finished one is done; a reservation takes the files again.
            let receipt = host
                .inner
                .mesh
                .remote_dispatch()
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .persisted
                .launch_receipts
                .get(&dedupe)
                .map(|r| (receipt_pending(r), r.attachments.clone()));
            if let Some((pending, stored)) = &receipt
                && (*pending || !manifest.is_empty())
                && *stored != manifest_digest(&manifest)
            {
                return SurfaceResult::err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId already used with other attachments",
                    false,
                );
            }
            (None, receipt.is_some_and(|(pending, _)| !pending))
        }
        AgentAttachmentOp::Report {
            correlation_id,
            remote_thread_id,
        } => {
            // The report's own thread, for a dispatch of this peer, as delivery checks it.
            let not_authorized = || {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "not_authorized",
                    "Remote peer is not authorized for this report",
                    false,
                )
            };
            if remote_thread_id != &caller_thread_id || !valid_id_token(correlation_id) {
                return not_authorized();
            }
            let dispatched = host
                .inner
                .mesh
                .remote_dispatch()
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .persisted
                .dispatched
                .get(correlation_id)
                .cloned();
            let Some(dispatched) = dispatched.filter(|d| {
                d.remote_peer_node_id == peer.node_id
                    && d.remote_thread_id
                        .as_ref()
                        .is_none_or(|bound| bound == remote_thread_id)
            }) else {
                return not_authorized();
            };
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
            // An origin that takes no reports gets no files (answered as suppressed); an inbox
            // report with files wakes it with them (B-14).
            let done = if dispatched.report_delivery == ReportDeliveryMode::None {
                true
            } else {
                let wanted = format!("remote-report:{correlation_id}:{key}");
                let store = host.inner.store.clone();
                let origin = dispatched.origin_thread_id.clone();
                match tokio::task::spawn_blocking(move || store.read_after(&origin, 0)).await {
                    Ok(Ok(lines)) => lines.iter().any(|l| {
                        matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id == wanted)
                    }),
                    _ => {
                        return SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "log_unreadable",
                            "the thread's log could not be read; try again",
                            true,
                        );
                    }
                }
            };
            (Some(dispatched.origin_thread_id), done)
        }
    };
    let answer = |prepared: AgentAttachmentPrepared| {
        SurfaceResult::ok(serde_json::to_value(prepared).unwrap_or_default())
    };
    if done || manifest.is_empty() {
        return answer(AgentAttachmentPrepared { done, grant: None });
    }
    let grant = crate::mcp::remote_attachments::Grant::new(
        peer.node_id.clone(),
        caller_thread_id,
        op,
        key,
        manifest,
        target,
    );
    match host
        .inner
        .mesh
        .remote_dispatch()
        .attachment_receiver()
        .issue(grant)
    {
        Some(id) => answer(AgentAttachmentPrepared {
            done: false,
            grant: Some(id),
        }),
        None => SurfaceResult::err(
            ErrorCode::ResourceExhausted,
            "busy",
            "this machine is taking other attachments from yours; try again in a moment",
            true,
        ),
    }
}

pub(super) fn remote_write_target(
    host: &Host,
    peer: &Peer,
    caller_thread_id: &ThreadId,
    caller_runtime_mode: Option<RuntimeMode>,
    thread_id: &ThreadId,
    access: Option<&PeerAccess>,
) -> Result<(ThreadCard, RuntimeMode, bool), Box<SurfaceResult>> {
    match authorize_peer_thread_with_ceiling(host, peer, caller_thread_id, thread_id) {
        Ok((card, binding_ceiling)) => {
            if crate::bot::routing::exceeds(&binding_ceiling, &card.engine.runtime_mode) {
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "target thread runtime mode {} exceeds launch binding ceiling {}",
                        card.engine.runtime_mode.as_str(),
                        binding_ceiling.as_str()
                    ),
                    false,
                )));
            }
            if let Some(ref caller_mode) = caller_runtime_mode
                && crate::bot::routing::exceeds(caller_mode, &card.engine.runtime_mode)
            {
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "target thread runtime mode {} exceeds caller runtime mode {}",
                        card.engine.runtime_mode.as_str(),
                        caller_mode.as_str()
                    ),
                    false,
                )));
            }
            let ceiling = strictest_runtime_mode(binding_ceiling, caller_runtime_mode);
            Ok((card, ceiling, true))
        }
        Err(e) => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads)) {
                return Err(e);
            }
            let Some(card) = host.inner.store.card(thread_id) else {
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "remote thread not found",
                    false,
                )));
            };
            let ceiling = caller_runtime_mode.unwrap_or(RuntimeMode::ApprovalRequired);
            if crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode) {
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    "target runtime mode exceeds the caller runtime mode",
                    false,
                )));
            }
            Ok((card, ceiling, false))
        }
    }
}
