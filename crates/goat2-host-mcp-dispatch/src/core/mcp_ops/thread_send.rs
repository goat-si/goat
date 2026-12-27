//! thread.send: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;
use crate::core::scope_ceiling;

/// `messagePreview` of a `thread.send` result. The host's whole redaction (registered values too) reads
/// the full text before the cut: a cut value no longer matches.
pub(crate) fn sent_message_preview(host: &Host, text: &str) -> Option<String> {
    goat2_contracts::message_preview(&McpSurface::of(host).redact_text(text))
}

impl McpSurface {
    /// Whom a delivered message reached and what it said, added to a `thread.send` result for the
    /// clients' cards. The target's title and bot are what `thread.read` shows, so a caller that may
    /// not read other threads gets the preview of its own text only. Only a bot's own chat names a
    /// bot: a card's `botId` alone also marks threads a bot started.
    async fn add_send_target(
        &self,
        caller: &Caller,
        value: &mut Value,
        target: &goat2_contracts::ThreadCard,
        preview: Option<&str>,
    ) {
        if let Some(preview) = preview {
            value["messagePreview"] = json!(preview);
        }
        if crate::core::cross_thread_access::authorize_history_access(
            self, caller, &target.id, false, false,
        )
        .await
        .is_err()
        {
            return;
        }
        value["title"] = json!(target.title);
        value["targetKind"] = json!(target.kind);
        if target.kind == ThreadKind::Bot
            && let Some(bot_id) = &target.bot_id
        {
            value["targetBotId"] = json!(bot_id);
            if let Some(bot) = self.bot(bot_id) {
                value["targetBotName"] = json!(bot.name);
            }
        }
    }

    /// Whether a person's inputs started the run. A log that cannot be read refuses.
    async fn started_by_person(&self, thread: &ThreadId, run: &goat2_contracts::RunId) -> bool {
        let (host, thread, run) = (self.0.clone(), thread.clone(), run.clone());
        tokio::task::spawn_blocking(move || {
            let origins = host.bot_state().run_origins();
            origins.started_by_person(host.store().as_ref(), &thread, &run)
        })
        .await
        .is_ok_and(|read| read.unwrap_or(false))
    }

    /// The [McpHost::thread_send] effect.
    pub(super) async fn mcp_thread_send(
        &self,
        caller: &Caller,
        args: ThreadSendArgs,
    ) -> SurfaceResult {
        self.mcp_thread_send_with_staged(caller, args, None).await
    }

    /// A thread.send whose path attachments came from the caller's staged uploads. Their original
    /// metadata is restored only after the ordinary path admission checks. The caller fence is
    /// dropped before the target actor is awaited, as cross-thread attachment delivery requires.
    pub(super) async fn mcp_thread_send_with_staged(
        &self,
        caller: &Caller,
        mut args: ThreadSendArgs,
        staged: Option<Vec<crate::api::McpAttachmentInput>>,
    ) -> SurfaceResult {
        let staged_send = staged.is_some();
        debug_assert!(!staged_send || args.host.is_none());
        let remote_host = if staged_send {
            None
        } else {
            match crate::mcp::remote_dispatch::resolve_target_host_for_thread(
                self,
                caller,
                &args.thread_id,
                args.host.as_deref(),
            ) {
                Ok(h) => h,
                Err(e) => return e,
            }
        };
        // waitForReply (lane goat2_mcp_reply_delivery S1): send without it, so the fence and any
        // child reservation end with the send, then wait for the reply to that input.
        if args.wait_for_reply == Some(true) {
            args.wait_for_reply = None;
            let host = remote_host.or_else(|| args.host.clone());
            if let Some(ref resolved) = host {
                args.host = Some(resolved.clone());
            }
            let timeout_ms = args.wait_timeout_ms.take();
            // Another bot's result goes to this wait and not to a wake: said before the send, under its key.
            args.purpose =
                (args.purpose).or(Some(goat2_contracts::BotMessagePurposeKnown::Question));
            let id = args.client_request_id.get_or_insert_with(|| new_id("call"));
            let key = format!("mcp:{}:send:{id}", caller.thread_id);
            let awaited =
                goat2_host_bot::bot::board_collab::expect_reply(self, &key, &caller.run_id);
            let sent = Box::pin(self.thread_send(caller, args)).await;
            let mut answer = self.attach_reply(caller, host, timeout_ms, sent).await;
            if let (Some(awaited), SurfaceResult::Ok { value, .. }) = (awaited, &mut answer) {
                *value = awaited.hand_over(value.take()).await;
            }
            return answer;
        }
        if args.wait_timeout_ms.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "waitTimeoutMs needs waitForReply: true",
            );
        }
        if let Some(peer_host) = remote_host {
            if outside_client_for_caller(caller).is_none() {
                if self.is_thread_in_plan_mode(&caller.thread_id)
                    && caller.kind == ThreadKind::Worker
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "read_only_worker_parent_only",
                        "A worker in Plan mode may only message its direct parent.",
                    );
                }
                if crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                    != goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES
                    && !crate::bot::capabilities::owner_interactive_remote_launch_cross_thread(
                        self,
                        &caller.thread_id,
                        &caller.run_id,
                    )
                    .await
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "cross_context_capability_denied",
                        "A restricted context cannot verify a remote recipient's capability ceiling.",
                    );
                }
                if let Err(refused) = scope_ceiling::refuse_other_machine(self, caller) {
                    return refused.into();
                }
            }
            // Attachments (lane AT): the files are this machine's, admitted against this thread's
            // boundary; the peer gets their bytes on the stream that carries the message.
            let requested = args.attachments.as_ref().is_some_and(|a| !a.is_empty());
            let admitted = if requested {
                Some(
                    crate::mcp::agent_attachments::admit_for_caller(
                        self,
                        caller,
                        args.attachments.as_deref(),
                    )
                    .await,
                )
            } else {
                None
            };
            let _attachment_guard = match (requested, &args.client_request_id) {
                (true, Some(key)) => match crate::mcp::agent_attachments::guard(
                    self,
                    &format!("send:{}:{peer_host}:{key}", caller.thread_id),
                ) {
                    Ok(guard) => Some(guard),
                    Err(refusal) => return refusal,
                },
                _ => None,
            };
            return crate::mcp::remote_dispatch::thread_send_remote(
                self, caller, &peer_host, args, admitted,
            )
            .await;
        }
        let child = match self.readable_local_thread(&args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        // The message and its files can hold private connector content. Marked before any delivery,
        // also the later one of a message a person must approve first.
        self.carry_private_output(&caller.thread_id, &child.id);
        let outside_client = outside_client_for_caller(caller);
        let verified_reply_to = if let Some(ref peer_id) = args.reply_to {
            let Some(ref client) = outside_client else {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "replyTo is only supported for outside MCP clients",
                );
            };
            match self
                .mcp_state()
                .external_mailboxes()
                .verify_peer_for_token_async(
                    client.token_id.clone(),
                    peer_id.clone(),
                    crate::core::external_mailbox::now_unix_ms(),
                )
                .await
            {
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
        let mut used_remote_launch_override = false;
        if outside_client.is_none() {
            let Some(sender) = self.store().card(&caller.thread_id) else {
                return err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "calling thread not found",
                );
            };
            // Only a run directly started by a local person counts as interactive.
            let interactive = matches!(sender.kind, ThreadKind::User | ThreadKind::Bot)
                && self.started_by_person(&sender.id, &caller.run_id).await
                && !self
                    .bot_state()
                    .scheduled_tasks()
                    .is_scheduled_task_origin(&self.0, &sender.id, &caller.run_id)
                    .await
                    .unwrap_or(true);
            let raw_sender_caps =
                crate::bot::capabilities::effective_thread_capabilities(self, &sender.id);
            let sender_caps = if raw_sender_caps
                != goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES
                && crate::bot::capabilities::owner_interactive_remote_launch_cross_thread(
                    self,
                    &sender.id,
                    &caller.run_id,
                )
                .await
            {
                used_remote_launch_override = true;
                goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES
            } else {
                raw_sender_caps
            };
            let recipient_caps =
                crate::bot::capabilities::effective_thread_capabilities(self, &child.id);
            let sender_bot = crate::core::actor::resolve_owning_bot(self, &sender);
            let recipient_bot = crate::core::actor::resolve_owning_bot(self, &child);
            let verdict = crate::bot::capabilities::evaluate_message_escalation(
                &sender,
                &child,
                &caller.run_id,
                &args.text,
                sender_caps,
                recipient_caps,
                sender_bot.as_ref(),
                recipient_bot.as_ref(),
                self.supplied_card_in_plan_mode(&sender),
                interactive,
            );
            match verdict {
                crate::bot::capabilities::EscalationVerdict::Allow => {}
                crate::bot::capabilities::EscalationVerdict::HardBlock { reason, message } => {
                    if reason != "cross_context_capability_denied"
                        || !crate::bot::routing::exceeds(
                            &sender.engine.runtime_mode,
                            &child.engine.runtime_mode,
                        )
                    {
                        return err(ErrorCode::PermissionDenied, reason, message);
                    }
                }
                crate::bot::capabilities::EscalationVerdict::NeedsHumanApproval(request) => {
                    // The approval carries the text only: files are never dropped silently.
                    if args.attachments.as_ref().is_some_and(|a| !a.is_empty()) {
                        return err(
                            ErrorCode::PermissionDenied,
                            "approval_needed",
                            "This message needs the person's approval, which cannot carry attachments; send it without them",
                        );
                    }
                    if used_remote_launch_override || !raw_sender_caps.chats {
                        return err(
                            ErrorCode::PermissionDenied,
                            "capability_denied",
                            "This thread cannot send chats.",
                        );
                    }
                    if let Err(refused) = crate::mcp::remote_dispatch::precheck_thread_send(&args) {
                        return refused;
                    }
                    let _approval_lock = crate::bot::escalation::transaction().await;
                    let _fenced = match self.fence(caller).await {
                        Ok(guard) => guard,
                        Err(error) => return *error,
                    };
                    let _policy_fence = self.secrets_state().memory().send_fence_read().await;
                    if !crate::bot::capabilities::effective_thread_capabilities(self, &sender.id)
                        .chats
                    {
                        return err(
                            ErrorCode::PermissionDenied,
                            "capability_denied",
                            "This thread cannot send chats.",
                        );
                    }
                    // Between bots the limits of their exchange hold before the person is asked.
                    let about = goat2_host_bot::bot::board_collab::about(
                        &args.text,
                        args.purpose,
                        args.subject.as_deref(),
                    );
                    let hop = match goat2_host_bot::bot::board_collab::before_approval(
                        self,
                        (&caller.thread_id, &caller.run_id),
                        &child.id,
                        &request.approval_digest,
                        &about,
                    ) {
                        Ok(hop) => hop,
                        Err(refusal) => {
                            return goat2_host_bot::bot::board_collab::surface(&refusal);
                        }
                    };
                    let message = crate::bot::escalation::Message {
                        text: &args.text,
                        mode: args.mode.clone(),
                        purpose: args.purpose,
                        subject: args.subject.as_deref(),
                    };
                    return match crate::bot::escalation::open(
                        self,
                        caller,
                        &child.id,
                        message,
                        request.escalated_axes,
                        request.approval_digest,
                    ) {
                        Ok(result) => {
                            if let Some(hop) = hop {
                                hop.waits_for_person();
                            }
                            result
                        }
                        Err(message) => err(
                            ErrorCode::PermissionDenied,
                            "escalation_approval_unavailable",
                            message,
                        ),
                    };
                }
            }
            let direct_parent = sender.kind == ThreadKind::Worker
                && sender
                    .parent
                    .as_ref()
                    .is_some_and(|parent| parent.thread_id == child.id);
            if !sender_caps.chats
                && !direct_parent
                && !crate::bot::routing::exceeds(
                    &sender.engine.runtime_mode,
                    &child.engine.runtime_mode,
                )
            {
                return err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This thread cannot send chats.",
                );
            }
        }
        #[cfg(test)]
        crate::core::commands::pause_test_memory(&format!(
            "send-capability-pause:{}",
            caller.thread_id
        ))
        .await;
        // Any thread on this host takes a message from a thread whose runtime mode covers its own
        // (GOAT 1 OrchestratorMcpService.ts:3428-3433, docs/lanes/MCP-T3.md section 1); the parent
        // path (child budget, child round, scheduled mark) stays for the caller's own children.
        let foreign =
            outside_client.is_none() && !self.is_owned_child_or_launch(&caller.thread_id, &child);
        if foreign && child.id == caller.thread_id {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "a thread cannot send to itself",
            );
        }
        let escalated = |card: &ThreadCard| {
            let client = outside_client.as_ref()?;
            let mode = &card.engine.runtime_mode;
            (client.runtime_mode_ceiling())
                .is_none_or(|c| crate::bot::routing::exceeds(&c, mode))
                .then(|| {
                    err(
                        ErrorCode::PermissionDenied,
                        "runtime_mode_escalation_denied",
                        format!(
                            "Thread {} runs in {} mode, above this client token's {} mode.",
                            card.id,
                            mode.as_str(),
                            client.mode.as_str()
                        ),
                    )
                })
        };
        if let Some(refused) = escalated(&child) {
            return refused;
        }
        if crate::bot::registry::bot_of_thread(self, &child.id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before sending messages",
            );
        }
        // Validate typed local arguments (unknown mode, invalid clientRequestId, oversized text)
        // BEFORE attachment admission, fence, keyed dedup replay (`input_with_key`), and
        // idle-child registration (`Win-Stability-1` handoff).
        if let Err(refused) = crate::mcp::remote_dispatch::precheck_thread_send(&args) {
            return refused;
        }
        // Attachments (lane AT): every path admitted before anything moves; one call per key at a
        // time, so the keyed lookup below runs under the guard (design "Order and retry contract").
        // A refusal is answered only after the keyed lookup: a retry whose first call went through
        // gets that answer even when a file has moved since.
        let requested = args.attachments.as_ref().is_some_and(|a| !a.is_empty());
        let admitted = crate::mcp::agent_attachments::admit_for_caller(
            self,
            caller,
            args.attachments.as_deref(),
        )
        .await
        .map(|admitted| {
            let Some(staged) = staged else {
                return admitted;
            };
            debug_assert_eq!(admitted.len(), staged.len());
            admitted
                .into_iter()
                .zip(staged)
                .map(|(mut file, source)| {
                    file.name = source.name;
                    file.kind = source.kind;
                    file.mime_type = source.mime_type;
                    file
                })
                .collect()
        });
        let _attachment_guard = match (requested, &args.client_request_id) {
            (true, Some(key)) => match crate::mcp::agent_attachments::guard(
                self,
                &format!("send:{}:{key}", caller.thread_id),
            ) {
                Ok(guard) => Some(guard),
                Err(refusal) => return refusal,
            },
            _ => None,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        // Re-verify the remote-launch override under the caller's run fence BEFORE keyed dedup
        // lookup, attachment upload, or child-round mutations (A-Gate Sec P1-3, #5975).
        if used_remote_launch_override
            && !crate::bot::capabilities::owner_interactive_remote_launch_cross_thread(
                self,
                &caller.thread_id,
                &caller.run_id,
            )
            .await
        {
            return err(
                ErrorCode::PermissionDenied,
                "cross_context_capability_denied",
                "A restricted context cannot message this thread.",
            );
        }
        if outside_client.is_some() {
            let fresh_child = match self.own_child_or_launch(caller, &args.thread_id) {
                Ok(c) => c,
                Err(e) => return *e,
            };
            if let Some(refused) = escalated(&fresh_child) {
                return refused;
            }
        }
        let preview = sent_message_preview(self, &args.text);
        // Keyed per (parent thread, key): a retry after a lost reply or a host restart finds the
        // input it already made.
        let key = args
            .client_request_id
            .as_deref()
            .map(|k| format!("mcp:{}:send:{k}", caller.thread_id));
        let found = match &key {
            Some(key) => match self.input_with_key(&child.id, key).await {
                Ok(found) => found,
                Err(e) => return *e,
            },
            None => None,
        };
        if let Some(input_id) = found {
            let mut value = json!({
                "threadId": child.id,
                "inputId": input_id,
                "messageId": input_id,
                "deduplicated": true,
            });
            self.add_send_target(caller, &mut value, &child, preview.as_deref())
                .await;
            self.add_baseline(&mut value, &child.id, &input_id, 0).await;
            // S3: a retry (after a lost answer or a restart that dropped the watch) watches the
            // message if nothing does, and says where its reply stands.
            if outside_client.is_some() {
                let state = self.inbox_state(caller, &child.id, &input_id, &value);
                value["inbox"] = json!(state);
                if let Some(ref meta) = verified_reply_to {
                    let _ = self
                        .mcp_state()
                        .external_mailboxes()
                        .grant_reply_async(
                            child.id.as_str().to_owned(),
                            meta.peer_id.clone(),
                            crate::core::external_mailbox::now_unix_ms(),
                        )
                        .await;
                    value["replyTo"] = json!(meta.peer_id);
                    if let Some(after) = value["baselineSeq"].as_u64() {
                        self.watch_for_external_mailbox(
                            meta.peer_id.clone(),
                            child.id.clone(),
                            input_id.clone(),
                            after,
                        );
                    }
                }
            }
            return SurfaceResult::ok(value);
        }
        let child_busy = self.runtime_of(&child.id).is_some_and(|rt| rt.busy);
        // GOAT 1 checks the target's runtime mode on every send, a parent's to its own child
        // included (OrchestratorMcpService.ts:3457, resolveRuntimeMode :410-421 @9a305e95e5b): a
        // thread never messages a thread whose mode is broader than its own. Checked on the current
        // card before anything below registers a child round; the target's actor checks it again
        // under its own lock, against the card and the mode its running turn started with.
        let caller_ceiling = if outside_client.is_some() {
            None
        } else {
            let Some(mine) = self.store().card(&caller.thread_id) else {
                return err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "calling thread not found",
                );
            };
            let ceiling = mine.engine.runtime_mode;
            let current = self
                .store()
                .card(&child.id)
                .unwrap_or_else(|| child.clone());
            if crate::bot::routing::exceeds(&ceiling, &current.engine.runtime_mode) {
                return err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Thread {} runs in {} mode, above this thread's {} mode.",
                        current.id,
                        current.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                );
            }
            // An agent's send never reaches an archived thread, its own child included (GOAT 1
            // ThreadManagementService.ts:1326-1327 @9a305e95e5b); refused here too, before a child
            // round is registered.
            if current.archived_at.is_some() {
                return thread_send_refusal(crate::core::actor::Refusal::new(
                    crate::api::Reason::NotAllowed,
                    "the thread is archived",
                ));
            }
            Some(ceiling)
        };
        let client_request_id = key
            .clone()
            .unwrap_or_else(|| format!("mcp:{}:send:{}", caller.thread_id, new_id("call")));
        let about = goat2_host_bot::bot::board_collab::about(
            &args.text,
            args.purpose,
            args.subject.as_deref(),
        );
        // P0-05 (C04): a hand-off between two bots passes its flow's hop, ring, crossing and boundary checks, and board
        // work is marked internal, before anything is uploaded or sent. Dropped unsent, the hop and the mark go.
        let board_hop = match outside_client {
            Some(_) => None,
            None => match goat2_host_bot::bot::board_collab::prepare_about(
                self,
                &caller.thread_id,
                &caller.run_id,
                &child.id,
                &client_request_id,
                false,
                &about,
            ) {
                Ok(hop) => hop,
                Err(refusal) => return goat2_host_bot::bot::board_collab::surface(&refusal),
            },
        };
        let attachments = if !requested {
            Vec::new()
        } else {
            let admitted = match admitted {
                Ok(admitted) => admitted,
                Err(refusal) => return refusal,
            };
            let scope = format!(
                "agent:{}:send:{}:{}",
                caller.thread_id,
                child.id,
                args.client_request_id
                    .clone()
                    .unwrap_or_else(|| new_id("call"))
            );
            match crate::mcp::agent_attachments::upload_into(
                self,
                Some(&child.id),
                admitted,
                &scope,
            )
            .await
            {
                Ok(attachments) => attachments,
                Err(refusal) => return refusal,
            }
        };
        let _reservation = if child_busy || outside_client.is_some() || foreign {
            None
        } else {
            match self.reserve_child(&caller.thread_id) {
                Some(r) => Some(r),
                None => {
                    return SurfaceResult::err(
                        ErrorCode::ResourceExhausted,
                        "child_budget",
                        self.child_budget_message(),
                        true,
                    );
                }
            }
        };
        // Register a new round before admitting its input; a retry sees the parent's folded
        // registration if a crash interrupts admission.
        if !child_busy
            && let Some(parent) = &child.parent
            && parent.thread_id == caller.thread_id
        {
            let _registration = self
                .child_registrations()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(parent_fold) = self.store().fold(&parent.thread_id)
                && !parent_fold.running_child_ids.contains(&child.id)
            {
                let child_fold = self.store().fold(&child.id);
                let accepted_inputs_before = child_fold.as_ref().map(|fold| fold.counters.inputs);
                if child_fold.is_some_and(|fold| fold.report.is_some())
                    && let Err(e) = self.append(
                        &child.id,
                        vec![LogEvent::ThreadChanged(Box::new(
                            goat2_contracts::ThreadChanged {
                                report: Some(None),
                                ..Default::default()
                            },
                        ))],
                    )
                {
                    return internal(e);
                }
                let by_item_id = ItemId::new(format!(
                    "mcp:{}:thread.send:{}:{}",
                    caller.run_id,
                    child.id,
                    args.client_request_id
                        .clone()
                        .unwrap_or_else(|| new_id("call"))
                ));
                if let Err(e) = self.append(
                    &parent.thread_id,
                    vec![
                        LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                            child_registration: Some(goat2_contracts::ChildRegistration {
                                child_thread_id: child.id.clone(),
                                accepted_inputs_before,
                            }),
                            ..Default::default()
                        })),
                        LogEvent::ChildStarted(ChildStarted {
                            child_thread_id: child.id.clone(),
                            task: goat2_host_kit::media_turn::effective_turn_summary(
                                &args.text,
                                &attachments,
                            ),
                            by_item_id,
                        }),
                    ],
                ) {
                    return internal(e);
                }
            }
        }
        if outside_client.is_none()
            && !foreign
            && self
                .bot_state()
                .scheduled_tasks()
                .is_scheduled_task_origin(&self.0, &caller.thread_id, &caller.run_id)
                .await
                .unwrap_or(false)
        {
            self.bot_state()
                .scheduled_tasks()
                .mark_scheduled_descendant(child.id.clone());
        }
        let admitted_text = if let Some(ref meta) = verified_reply_to {
            let banner = crate::core::external_mailbox::format_external_provenance(
                &meta.peer_id,
                &meta.label,
            );
            format!("{banner}\n{}", args.text)
        } else {
            args.text
        };
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: if outside_client.is_some() {
                None
            } else {
                Some(caller.thread_id.clone())
            },
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: admitted_text,
            attachments: Vec::new(),
            // MCP and agent-to-agent messages steer into an active turn unless the caller asks
            // for followup, collect or interrupt; unknown modes remain untouched so validation
            // rejects them.
            mode: crate::core::actor::agent_send_mode(args.mode),
            client_request_id,
            model_override: None,
            quoted_message: None,
            trigger: None,
        };
        // Every sender carries a ceiling the target actor checks under its own lock: a thread its
        // own runtime mode, an outside client its token's (none for a read-only token).
        let ceiling = match caller_ceiling {
            Some(ceiling) => ceiling,
            None => {
                let Some(ceiling) = outside_client
                    .as_ref()
                    .and_then(|client| client.runtime_mode_ceiling())
                else {
                    return SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "capability_denied",
                        "This tool changes the environment, and this MCP client was approved for read-only access.",
                        false,
                    );
                };
                ceiling
            }
        };
        // Where to look for this input's line afterwards (`baselineSeq`).
        let before_send = self.store().card(&child.id).map_or(0, |c| c.applied_seq);
        if outside_client.is_none() {
            self.screen_state().record_pending_dispatched_input(
                &child.id,
                &input.client_request_id,
                &caller.thread_id,
                &caller.run_id,
                self.store().last_seq(&caller.thread_id),
            );
        }
        if staged_send {
            drop(_fenced);
        }
        let delivered = crate::mcp::agent_attachments::deliver(
            self,
            &child.id,
            input,
            attachments,
            crate::mcp::agent_attachments::Delivery::InputWithCeiling(ceiling),
        )
        .await;
        if let (Some(hop), Ok(ack)) = (board_hop, &delivered) {
            hop.sent(&ack.input_id);
        }
        let admit = match delivered {
            Ok(ack) => Ok(ack),
            Err(crate::mcp::agent_attachments::DeliverError::Refused(refusal)) => Err(refusal),
            Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => return refusal,
        };
        match admit {
            Ok(InputAck {
                input_id, run_id, ..
            }) => {
                let mut value = json!({
                    "threadId": child.id,
                    "inputId": input_id,
                    "messageId": input_id,
                    "steeredInto": run_id,
                    "runId": run_id,
                });
                self.add_send_target(caller, &mut value, &child, preview.as_deref())
                    .await;
                self.add_baseline(&mut value, &child.id, &input_id, before_send)
                    .await;
                // S3: an outside client's message gets its reply filed in that client's inbox.
                if outside_client.is_some() {
                    let state = self.inbox_state(caller, &child.id, &input_id, &value);
                    value["inbox"] = json!(state);
                    if let Some(ref meta) = verified_reply_to {
                        let _ = self
                            .mcp_state()
                            .external_mailboxes()
                            .grant_reply_async(
                                child.id.as_str().to_owned(),
                                meta.peer_id.clone(),
                                crate::core::external_mailbox::now_unix_ms(),
                            )
                            .await;
                        value["replyTo"] = json!(meta.peer_id);
                        if let Some(after) = value["baselineSeq"].as_u64() {
                            self.watch_for_external_mailbox(
                                meta.peer_id.clone(),
                                child.id.clone(),
                                input_id.clone(),
                                after,
                            );
                        }
                    }
                }
                SurfaceResult::ok(value)
            }
            Err(r) if r.code == crate::api::Reason::RuntimeModeEscalationDenied => {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    r.message,
                    false,
                )
            }
            Err(r) if r.code == crate::api::Reason::InteractionModeEscalationDenied => {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "interaction_mode_escalation_denied",
                    r.message,
                    false,
                )
            }
            Err(r)
                if matches!(
                    r.code,
                    crate::api::Reason::CrossContextCapabilityDenied
                        | crate::api::Reason::ReadOnlyWorkerParentOnly
                        | crate::api::Reason::CapabilityDenied
                ) =>
            {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    r.code.as_str(),
                    r.message,
                    false,
                )
            }
            Err(r) => thread_send_refusal(r),
        }
    }
}
