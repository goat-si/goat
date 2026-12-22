//! Reply watches, the reply inbox, mailboxes and turn diffs: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

impl McpSurface {
    /// The [McpHost::thread_replies_watch] effect.
    pub(super) fn mcp_thread_replies_watch(
        &self,
        caller: &Caller,
        thread_id: &ThreadId,
    ) -> Result<tokio::sync::mpsc::Receiver<()>, Box<SurfaceError>> {
        if let Some(denied) = history_denial(self, caller, thread_id) {
            return Err(Box::new(denied));
        }
        use tokio::sync::broadcast::error::RecvError;
        if self.is_shutting_down() {
            return Err(Box::new(SurfaceError::new(
                ErrorCode::Unavailable,
                "host_shutting_down",
                "host is shutting down",
                false,
            )));
        }
        let card = self.readable_local_thread(thread_id).map_err(|e| {
            Box::new(match *e {
                SurfaceResult::Error { error } => error,
                _ => SurfaceError::new(
                    ErrorCode::Internal,
                    "internal",
                    "cannot watch the thread",
                    false,
                ),
            })
        })?;
        let (mut live, _) = self.watch(&card.id);
        // One slot: changes in a burst coalesce into one update, and a slow listener never
        // backs up the thread's broadcast.
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tx.closed() => return,
                    msg = live.recv() => match msg {
                        Ok(crate::api::ThreadLive::Line(line))
                            if matches!(
                                line.event,
                                LogEvent::RunStarted(_)
                                    | LogEvent::RunFinished(_)
                                    | LogEvent::RequestOpened(_)
                                    | LogEvent::RequestResolved(_)
                            ) =>
                        {
                            let _ = tx.try_send(());
                        }
                        Ok(_) => {}
                        // Missed lines may hold a change: say so, the reader rereads.
                        Err(RecvError::Lagged(_)) => {
                            let _ = tx.try_send(());
                        }
                        Err(RecvError::Closed) => return,
                    },
                }
            }
        });
        self.track(&task);
        if self.is_shutting_down() {
            task.abort();
            return Err(Box::new(SurfaceError::new(
                ErrorCode::Unavailable,
                "host_shutting_down",
                "host is shutting down",
                false,
            )));
        }
        Ok(rx)
    }

    /// The [McpHost::thread_replies_inbox] effect.
    pub(super) async fn mcp_thread_replies_inbox(
        &self,
        caller: &Caller,
        args: crate::api::ThreadRepliesInboxArgs,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none() {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "thread.replies_inbox is for outside MCP clients: a thread gets its children's results as wakes and waits for other replies with thread.wait",
            );
        }
        let now = self.inbox_now();
        let read = self.mcp_state().with_reply_inbox(|inbox| {
            inbox.read(
                caller.thread_id.as_str(),
                args.after_delivery_id.as_deref(),
                args.limit.map_or(50, |n| n as usize),
                now,
            )
        });
        let read = match read {
            Ok(read) => read,
            Err(crate::api::BadCursor) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "afterDeliveryId is not a delivery id this host gave out: pass a nextAfterDeliveryId or deliveryId as it was returned, or leave it out to read from the start",
                );
            }
        };
        match serde_json::to_value(read) {
            Ok(value) => SurfaceResult::ok(value),
            Err(e) => internal(e),
        }
    }

    /// The [McpHost::mailbox_register] effect.
    pub(super) async fn mcp_mailbox_register(
        &self,
        caller: &Caller,
        args: crate::api::MailboxRegisterArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.register is only for outside MCP clients",
            );
        };
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .mcp_state()
            .external_mailboxes()
            .register_async(
                client.token_id.clone(),
                args.label,
                args.session_hint,
                args.ttl_sec,
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    /// The [McpHost::mailbox_send] effect.
    pub(super) async fn mcp_mailbox_send(
        &self,
        caller: &Caller,
        args: crate::api::MailboxSendArgs,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_some() {
            return SurfaceResult::err(
                ErrorCode::Unauthenticated,
                "thread_credential_required",
                "mailbox.send requires a live GOAT thread",
                false,
            );
        }
        let mut grant_candidates = vec![caller.thread_id.as_str().to_owned()];
        if let Some(card) = self.store().card(&caller.thread_id)
            && let Some(parent) = card.parent
        {
            grant_candidates.push(parent.thread_id.as_str().to_owned());
        }
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .mcp_state()
            .external_mailboxes()
            .send_async(
                args.peer_id,
                caller.thread_id.as_str().to_owned(),
                "local".to_owned(),
                args.kind.unwrap_or_default(),
                args.text,
                args.in_reply_to_input_id,
                args.client_request_id,
                Some(grant_candidates),
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    /// The [McpHost::mailbox_read] effect.
    pub(super) async fn mcp_mailbox_read(
        &self,
        caller: &Caller,
        args: crate::api::MailboxReadArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.read is only for outside MCP clients",
            );
        };
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .mcp_state()
            .external_mailboxes()
            .read_async(
                client.token_id.clone(),
                args.peer_id,
                args.mailbox_token,
                args.after_seq.unwrap_or(0),
                args.limit,
                crate::core::external_mailbox::MAILBOX_PAGE_MAX_BYTES,
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    /// The [McpHost::mailbox_wait] effect.
    pub(super) async fn mcp_mailbox_wait(
        &self,
        caller: &Caller,
        args: crate::api::MailboxWaitArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.wait is only for outside MCP clients",
            );
        };
        match self
            .mcp_state()
            .external_mailboxes()
            .wait(
                &client.token_id,
                &args.peer_id,
                &args.mailbox_token,
                args.after_seq.unwrap_or(0),
                args.timeout_ms,
                args.limit,
                crate::core::external_mailbox::MAILBOX_PAGE_MAX_BYTES,
                crate::core::external_mailbox::now_unix_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    /// The [McpHost::refresh_send_inbox] effect.
    pub(super) async fn mcp_refresh_send_inbox(
        &self,
        caller: &Caller,
        mut result: SurfaceResult,
    ) -> SurfaceResult {
        let Some(outside_client) = outside_client_for_caller(caller) else {
            return result;
        };
        let SurfaceResult::Ok { value, .. } = &mut result else {
            return result;
        };
        let thread = value["threadId"].as_str().map(ThreadId::new);
        let input = value["inputId"].as_str().map(goat2_contracts::InputId::new);
        let baseline_seq = value["baselineSeq"].as_u64();

        // P2-2: Re-attach external mailbox auto-mirroring when a keyed `thread.send { replyTo }`
        // replays after restart, covering both local sends and remote sends (which omit `inbox`).
        if let (Some(peer_id), Some(thread_ref), Some(input_ref), Some(after_seq)) = (
            value["replyTo"].as_str(),
            thread.as_ref(),
            input.as_ref(),
            baseline_seq,
        ) {
            let now_ms = crate::core::external_mailbox::now_unix_ms();
            if self
                .mcp_state()
                .external_mailboxes()
                .verify_peer_for_token_async(
                    outside_client.token_id.clone(),
                    peer_id.to_owned(),
                    now_ms,
                )
                .await
                .is_ok()
            {
                match crate::mcp::remote_dispatch::resolve_target_host(self, value["host"].as_str())
                {
                    Ok(Some(peer_host)) => {
                        crate::mcp::remote_dispatch::watch_remote_for_external_mailbox(
                            self,
                            caller.clone(),
                            peer_host,
                            peer_id.to_owned(),
                            thread_ref.clone(),
                            input_ref.clone(),
                            after_seq,
                        );
                    }
                    Ok(None) if self.readable_local_thread(thread_ref).is_ok() => {
                        let _ = self
                            .mcp_state()
                            .external_mailboxes()
                            .grant_reply_async(
                                thread_ref.as_str().to_owned(),
                                peer_id.to_owned(),
                                now_ms,
                            )
                            .await;
                        self.watch_for_external_mailbox(
                            peer_id.to_owned(),
                            thread_ref.clone(),
                            input_ref.clone(),
                            after_seq,
                        );
                    }
                    Ok(None) | Err(_) => {}
                }
            }
        }

        // Only a local send's answer has `inbox` (a send with `host` has none).
        if value.get("inbox").is_none() {
            return result;
        }
        let (Some(thread), Some(input)) = (thread, input) else {
            return result;
        };
        let state = if self.readable_local_thread(&thread).is_ok() {
            self.inbox_state(caller, &thread, &input, value)
        } else {
            "unavailable"
        };
        value["inbox"] = json!(state);
        result
    }

    /// The [McpHost::thread_turn_diff] effect.
    pub(super) async fn mcp_thread_turn_diff(
        &self,
        caller: &Caller,
        args: crate::api::ThreadTurnDiffArgs,
    ) -> SurfaceResult {
        if let Err(denied) = crate::core::cross_thread_access::authorize_history_access(
            self,
            caller,
            &args.thread_id,
            false,
            false,
        )
        .await
        {
            return denied.into();
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(card) => card,
            Err(e) => return *e,
        };
        if args.from_turn_count > args.to_turn_count {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                "fromTurnCount must be at most toTurnCount.",
            );
        }
        if args.from_turn_count == 0 && args.to_turn_count == 0 {
            return SurfaceResult::ok(json!({"threadId": args.thread_id, "fromTurnCount": 0,
                "toTurnCount": 0, "diff": "", "truncated": false}));
        }
        let (patch, source_truncated) = match self
            .forge_state()
            .checkpoints()
            .turn_range_patch(
                &args.thread_id,
                card.resolved_cwd(),
                args.from_turn_count,
                args.to_turn_count,
                args.ignore_whitespace.unwrap_or(true),
            )
            .await
        {
            Ok(patch) => patch,
            Err(e) => {
                return err(
                    ErrorCode::Unavailable,
                    "orchestration_error",
                    format!("Unable to read the thread's diff: {e}"),
                );
            }
        };
        // v1 `readBudget.ts:43-56`: cap JSON-escaped bytes, preserving UTF-8 boundaries.
        let mut value = json!({"threadId": args.thread_id, "fromTurnCount": args.from_turn_count,
            "toTurnCount": args.to_turn_count, "diff": "", "truncated": false});
        let budget =
            (256 * 1024usize).saturating_sub(serde_json::to_vec(&value).expect("JSON value").len());
        let mut used = 0;
        let mut end = 0;
        for (at, ch) in patch.char_indices() {
            let size = serde_json::to_string(&ch.to_string())
                .expect("string")
                .len()
                - 2;
            if used + size > budget {
                break;
            }
            used += size;
            end = at + ch.len_utf8();
        }
        value["diff"] = json!(&patch[..end]);
        value["truncated"] = json!(source_truncated || end < patch.len());
        SurfaceResult::ok(value)
    }
}
