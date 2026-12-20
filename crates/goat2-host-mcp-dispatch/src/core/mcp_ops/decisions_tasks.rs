//! decision.request, task.read and task.cancel: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

impl McpSurface {
    /// The [McpHost::decision_request] effect.
    pub(super) async fn mcp_decision_request(
        &self,
        caller: &Caller,
        args: DecisionRequestArgs,
    ) -> SurfaceResult {
        const VALID_PROFILES: &[&str] =
            &["observer", "worker", "manager", "merge-manager", "owner"];
        let title = args.title.trim();
        if title.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "title must not be empty",
            );
        }
        let context_raw = args.context.trim();
        if context_raw.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "context must not be empty",
            );
        }
        if args.options.is_empty() || args.options.len() > 20 {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "options must contain between 1 and 20 items",
            );
        }
        let mut seen_ids = std::collections::HashSet::with_capacity(args.options.len());
        for option in &args.options {
            let opt_id = option.id.trim();
            if opt_id.is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "every decision option must have a non-empty id",
                );
            }
            if option.label.trim().is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "every decision option must have a non-empty label",
                );
            }
            if !seen_ids.insert(opt_id.to_owned()) {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!("duplicate decision option id '{opt_id}'"),
                );
            }
        }
        if let Some(ref rec) = args.recommended
            && !seen_ids.contains(rec.trim())
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!("recommended option '{rec}' does not match any option id"),
            );
        }
        let required_profile = match args.required_profile.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if !VALID_PROFILES.contains(&trimmed) {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!(
                            "unknown requiredProfile '{raw}'; expected one of: {}",
                            VALID_PROFILES.join(", ")
                        ),
                    );
                }
                Some(trimmed.to_owned())
            }
            None => None,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let expires_at = match args.expires_at.as_deref().map(crate::bot::asks::expiry) {
            Some(Err(message)) => {
                return err(ErrorCode::InvalidRequest, "invalid_params", message);
            }
            Some(Ok(at)) => Some(at),
            None => None,
        };
        let summary = clamp_chars(title, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let full_context = match required_profile.as_deref() {
            Some(profile) => format!("{context_raw}\n\nRequired profile: {profile}"),
            None => context_raw.to_owned(),
        };
        let expected_context = Some(clamp_chars(&full_context, REQUEST_CONTEXT_MAX_CHARS));
        let build_ok = |request_id: &RequestId, state: &str| {
            let decision_id = format!("decision:{}:{request_id}", caller.thread_id);
            let item = if state == "open" {
                self.store()
                    .card(&caller.thread_id)
                    .and_then(|c| crate::bot::decisions::items_of(self, &c, None).ok())
                    .and_then(|items| items.into_iter().find(|it| it.id == decision_id))
                    .map(|mut it| {
                        it.clamp_for_wire();
                        it
                    })
            } else {
                None
            };
            let mut payload = json!({
                "id": decision_id,
                "requestId": request_id,
                "status": state,
                "title": summary,
                "expiresAt": expires_at,
                "item": item,
            });
            if let Some(ref profile) = required_profile {
                payload["requiredProfile"] = json!(profile);
            }
            SurfaceResult::ok(payload)
        };
        let request_id = match &args.client_request_id {
            Some(key) => RequestId::new(format!(
                "dec_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "decision.request", key])
            )),
            None => RequestId::new(new_id("req")),
        };
        let matches_existing = |existing: &RequestOpened| {
            existing.summary == summary
                && existing.context == expected_context
                && existing.options.as_ref() == Some(&args.options)
                && existing.recommended == args.recommended
                && existing.expires_at == expires_at
        };
        if args.client_request_id.is_some() {
            if let Some(existing) = self.store().fold(&caller.thread_id).and_then(|f| {
                f.open_requests
                    .into_iter()
                    .find(|r| r.request_id == request_id)
            }) {
                if matches_existing(&existing) {
                    return build_ok(&request_id, "open");
                }
                return err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different decision arguments",
                );
            }
            let existing = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines.into_iter().find_map(|l| match l.event {
                    LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
                    _ => None,
                }),
                Err(e) => return *e,
            };
            if let Some(existing) = existing {
                if matches_existing(&existing) {
                    return build_ok(&request_id, "resolved");
                }
                return err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different decision arguments",
                );
            }
        }
        let opened = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: request_id.clone(),
            run_id: None,
            item_id: None,
            kind: RequestKind::Decision,
            summary: summary.clone(),
            context: expected_context,
            options: Some(args.options),
            recommended: args.recommended,
            item: None,
            origin: Some(RequestOrigin::Agent),
            expires_at: expires_at.clone(),
            secret: None,
            handoff: None,
            code_cell_approval: None,
        };
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::RequestOpened(opened.clone())],
        ) {
            return internal(e);
        }
        if caller.kind == ThreadKind::Worker {
            tokio::spawn(crate::bot::routing::opened(
                self.0.clone(),
                caller.thread_id.clone(),
                opened,
            ));
        }
        build_ok(&request_id, "open")
    }

    /// The [McpHost::task_read] effect.
    pub(super) async fn mcp_task_read(&self, caller: &Caller, args: TaskReadArgs) -> SurfaceResult {
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if remote_host.is_some() {
            let status_res = crate::mcp::remote_dispatch::thread_status(
                self,
                caller,
                crate::api::ThreadStatusArgs {
                    thread_id: args.task_id.clone(),
                    host: args.host,
                },
            )
            .await;
            return match status_res {
                SurfaceResult::Ok {
                    mut value,
                    meta,
                    images,
                } => {
                    if let Some(obj) = value.as_object_mut() {
                        obj.entry("taskId".to_owned())
                            .or_insert_with(|| json!(args.task_id));
                    }
                    SurfaceResult::Ok {
                        value,
                        meta,
                        images,
                    }
                }
                other => other,
            };
        }
        let card = match if args.task_id == caller.thread_id {
            self.readable_local_thread(&args.task_id)
        } else {
            self.own_child_or_launch(caller, &args.task_id)
        } {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let store = self.store().clone();
        let id = card.id.clone();
        let lines =
            match tokio::task::spawn_blocking(move || store.read_page(&id, u64::MAX, 20)).await {
                Ok(Ok((lines, _))) => cap_thread_read_lines(lines, THREAD_READ_PAGE_MAX_BYTES).0,
                Ok(Err(e)) => return internal(e),
                Err(e) => return internal(e),
            };
        let rt = self.runtime_of(&card.id);
        let busy = rt.as_ref().is_some_and(|r| r.busy);
        let report_json = rt.and_then(|r| r.report).map(|(outcome, summary)| {
            json!({
                "outcome": outcome,
                "summary": summary,
            })
        });
        let status = if busy {
            json!("running")
        } else {
            json!(card.status)
        };
        let fenced_card = self.with_fence(card);
        SurfaceResult::ok(json!({
            "taskId": fenced_card.id,
            "threadId": fenced_card.id,
            "status": status,
            "running": busy,
            "createdAt": fenced_card
                .created_at
                .as_ref()
                .map(|t| t.0.as_str())
                .unwrap_or(fenced_card.updated_at.as_str()),
            "card": card_json(&fenced_card),
            "lines": lines,
            "result": report_json,
        }))
    }

    /// The [McpHost::task_list] effect: strictly scoped to the calling thread's own delegated
    /// children and launches. Never exposes foreign threads or outside-client callers.
    pub(super) async fn mcp_task_list(&self, caller: &Caller, args: TaskListArgs) -> SurfaceResult {
        const DEFAULT_TASK_LIST_LIMIT: usize = 20;
        const MAX_TASK_LIST_LIMIT: usize = 50;
        const MAX_TASK_LIST_CURSOR_BYTES: usize = 512;

        if outside_client_for_caller(caller).is_some() {
            return err(
                ErrorCode::Unauthenticated,
                "thread_credential_required",
                "tasks/list acts as the calling GOAT thread and requires an agent running inside a thread.",
            );
        }
        let limit = match args.limit {
            Some(0) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "limit must be at least 1",
                );
            }
            Some(n) => (n as usize).min(MAX_TASK_LIST_LIMIT),
            None => DEFAULT_TASK_LIST_LIMIT,
        };
        let cursor = match args.cursor.as_deref() {
            None => None,
            Some(raw) => {
                if raw.is_empty() || raw.len() > MAX_TASK_LIST_CURSOR_BYTES {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_cursor",
                        "cursor is malformed or exceeds maximum length",
                    );
                }
                match decode_task_list_cursor(raw) {
                    Some(parsed) => Some(parsed),
                    None => {
                        return err(
                            ErrorCode::InvalidRequest,
                            "invalid_cursor",
                            "cursor is malformed",
                        );
                    }
                }
            }
        };

        let mut owned: Vec<ThreadCard> = self
            .store()
            .cards()
            .into_iter()
            .filter(|card| self.is_owned_child_or_launch(&caller.thread_id, card))
            .collect();
        owned.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
        if let Some((cursor_updated_at, cursor_id)) = cursor {
            owned.retain(|card| {
                card.updated_at.as_str() < cursor_updated_at.as_str()
                    || (card.updated_at.as_str() == cursor_updated_at.as_str()
                        && card.id.as_str() > cursor_id.as_str())
            });
        }
        let has_more = owned.len() > limit;
        owned.truncate(limit);
        let next_cursor = if has_more {
            owned
                .last()
                .map(|card| encode_task_list_cursor(&card.updated_at, card.id.as_str()))
        } else {
            None
        };

        let tasks: Vec<Value> = owned
            .into_iter()
            .map(|card| {
                let rt = self.runtime_of(&card.id);
                let busy = rt.as_ref().is_some_and(|r| r.busy);
                let report_json = rt.and_then(|r| r.report).map(|(outcome, summary)| {
                    json!({
                        "outcome": outcome,
                        "summary": summary,
                    })
                });
                let status = if busy {
                    json!("running")
                } else {
                    json!(card.status)
                };
                let fenced_card = self.with_fence(card);
                let created_at = fenced_card
                    .created_at
                    .as_ref()
                    .map(|t| t.0.as_str())
                    .unwrap_or(fenced_card.updated_at.as_str())
                    .to_owned();
                json!({
                    "taskId": fenced_card.id,
                    "threadId": fenced_card.id,
                    "status": status,
                    "running": busy,
                    "createdAt": created_at,
                    "updatedAt": fenced_card.updated_at,
                    "title": fenced_card.title,
                    "result": report_json,
                })
            })
            .collect();

        let mut payload = json!({ "tasks": tasks });
        if let Some(next) = next_cursor {
            payload["nextCursor"] = json!(next);
        }
        SurfaceResult::ok(payload)
    }

    /// The [McpHost::task_cancel] effect.
    pub(super) async fn mcp_task_cancel(
        &self,
        caller: &Caller,
        args: TaskCancelArgs,
    ) -> SurfaceResult {
        // A thread on another machine is cancelled there (PeerRpcBody::CancelThread); the owning
        // machine checks that the caller launched it. Every local precondition below (argument
        // checks, write approval, the clientRequestId key) runs first for both.
        let remote =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(remote) => remote,
                Err(e) => return e,
            };
        let reason = match args.reason.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "reason must not be blank",
                    );
                }
                if trimmed.encode_utf16().count() > 2000 {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "reason exceeds 2000 characters",
                    );
                }
                Some(trimmed.to_owned())
            }
            None => None,
        };
        if let Some(ref req_id) = args.client_request_id
            && (req_id.trim().is_empty() || req_id.encode_utf16().count() > 256)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "clientRequestId must be 1 to 256 non-blank characters",
            );
        }
        let local_card = match remote {
            Some(_) => None,
            None => match self.own_child_or_launch(caller, &args.task_id) {
                Ok(c) => Some(c),
                Err(e) => return *e,
            },
        };
        if let Err(result) = crate::mcp::extra_dispatch::authorize_task_cancel(self, caller).await {
            return result;
        }
        let reserved_key = if let Some(ref req_id) = args.client_request_id {
            let key = crate::mcp::keys::key_for(caller.thread_id.as_str(), "task.cancel", req_id);
            let mut key_args = json!({
                "taskId": args.task_id,
                "reason": reason,
            });
            if let Some(peer) = &remote {
                key_args["host"] = json!(peer);
            }
            let handle = Host::keys(self);
            match &handle.0 {
                crate::mcp::keys::Keys::Durable(store) => {
                    let store_c = store.clone();
                    let k_c = key.clone();
                    let a_c = key_args.clone();
                    match tokio::task::spawn_blocking(move || {
                        store_c.reserve(&k_c, &a_c, crate::mcp::keys::now_ms())
                    })
                    .await
                    {
                        Ok(Ok(crate::mcp::keys::Found::Reserved)) => Some((store.clone(), key)),
                        Ok(Ok(crate::mcp::keys::Found::Replay(prev))) => return *prev,
                        Ok(Ok(crate::mcp::keys::Found::Mismatch)) => {
                            return err(
                                ErrorCode::Conflict,
                                "idempotency_mismatch",
                                "Key already used with different arguments",
                            );
                        }
                        Ok(Ok(crate::mcp::keys::Found::Unknown)) => {
                            return err(
                                ErrorCode::UnknownOutcome,
                                "outcome_unknown",
                                "The original call did not complete",
                            );
                        }
                        Ok(Err(_)) | Err(_) => {
                            return SurfaceResult::err(
                                ErrorCode::Unavailable,
                                "storage_failed",
                                "The call could not be recorded, so nothing ran",
                                true,
                            );
                        }
                    }
                }
                crate::mcp::keys::Keys::Unavailable => {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "storage_failed",
                        "The call could not be recorded, so nothing ran",
                        true,
                    );
                }
                crate::mcp::keys::Keys::Memory => None,
            }
        } else {
            None
        };
        let Some(card) = local_card else {
            let peer = remote.unwrap_or_default();
            let outcome = crate::mcp::remote_dispatch::task_cancel_remote(
                self,
                caller,
                &peer,
                args.task_id.clone(),
                reason.clone(),
            )
            .await;
            return finish_remote_cancel_key(reserved_key, outcome).await;
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => {
                if let Some((store, key)) = reserved_key {
                    let _ = tokio::task::spawn_blocking(move || store.release(&key)).await;
                }
                return *e;
            }
        };
        // Never queued behind a child start in flight (`begin_run` awaiting the engine): that
        // start is cancelled out of band, like StopThread does.
        let result = match self.cancel_task(&card.id, reason.clone(), None).await {
            Ok(outcome) => SurfaceResult::ok(json!({
                "taskId": card.id,
                "threadId": card.id,
                "cancelled": outcome.cancelled,
                "status": outcome.status,
                "stoppedRunId": outcome.stopped_run_id,
                "reason": reason,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        };
        if let Some((store, key)) = reserved_key {
            let res_clone = result.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if res_clone.is_ok() {
                    store.complete(&key, &res_clone, crate::mcp::keys::now_ms())
                } else {
                    store.release(&key)
                }
            })
            .await;
        }
        result
    }
}

/// Settles a remote task.cancel's clientRequestId key by what the owning machine did: its answer
/// (a cancel or a refusal) is recorded or released like a local cancel's; a cancel that never left
/// releases the key; a send whose answer was lost keeps the key reserved, so a retry with that key
/// answers `outcome_unknown` and never sends a second cancel.
async fn finish_remote_cancel_key(
    reserved_key: Option<(
        std::sync::Arc<crate::mcp::keys::KeyStore>,
        crate::mcp::keys::Key,
    )>,
    outcome: crate::mcp::remote_dispatch::RemoteCancelOutcome,
) -> SurfaceResult {
    use crate::mcp::remote_dispatch::RemoteCancelOutcome;
    let (result, keep) = match outcome {
        RemoteCancelOutcome::Answered(result) | RemoteCancelOutcome::NotSent(result) => {
            (result, false)
        }
        RemoteCancelOutcome::Unknown(result) => (result, true),
    };
    if let Some((store, key)) = reserved_key
        && !keep
    {
        let res_clone = result.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if res_clone.is_ok() {
                store.complete(&key, &res_clone, crate::mcp::keys::now_ms())
            } else {
                store.release(&key)
            }
        })
        .await;
    }
    result
}

fn encode_task_list_cursor(updated_at: &str, id: &str) -> String {
    let raw = serde_json::to_vec(&(updated_at, id)).unwrap_or_default();
    let mut out = String::with_capacity(2 + raw.len() * 2);
    out.push_str("v1");
    for byte in raw {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn decode_task_list_cursor(cursor: &str) -> Option<(String, String)> {
    let hex = cursor.strip_prefix("v1")?;
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().chunks_exact(2) {
        let hi = decode_hex_nibble(pair[0])?;
        let lo = decode_hex_nibble(pair[1])?;
        bytes.push((hi << 4) | lo);
    }
    let (updated_at, id): (String, String) = serde_json::from_slice(&bytes).ok()?;
    if updated_at.is_empty() || id.is_empty() {
        return None;
    }
    Some((updated_at, id))
}

fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
