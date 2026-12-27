//! html.render, request.ask, attachments and host diagnostics: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

fn upload_resolve_refusal(error: crate::assets::uploads::ResolveError) -> SurfaceResult {
    use crate::assets::uploads::ResolveError;
    let reason = match error {
        ResolveError::NotUploaded => crate::api::Reason::AttachmentNotUploaded,
        ResolveError::Storage => crate::api::Reason::Internal,
        ResolveError::TooMany
        | ResolveError::ImagesTooLarge
        | ResolveError::Duplicate
        | ResolveError::Mismatch
        | ResolveError::OtherThread => crate::api::Reason::InvalidRequest,
    };
    command_surface(Err(crate::api::command_error(reason, error.to_string())))
}

impl McpSurface {
    /// The [McpHost::html_render] effect.
    pub(super) async fn mcp_html_render(
        &self,
        caller: &Caller,
        args: HtmlRenderArgs,
    ) -> SurfaceResult {
        let source = match (args.html, args.path) {
            (Some(html), None) => crate::html_render::Source::Html(html),
            (None, Some(path)) => {
                let full_access = self.store().card(&caller.thread_id).is_some_and(|card| {
                    card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
                });
                if !full_access {
                    return err(
                        ErrorCode::PermissionDenied,
                        "capability_denied",
                        "Pass html instead of path: only full-access threads may pass a path.",
                    );
                }
                crate::html_render::Source::Path(path)
            }
            _ => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "Pass exactly one of html or path.",
                );
            }
        };
        // A run that already ended reads nothing (the fence below stays the real check; lane E).
        let active = self
            .runtime_of(&caller.thread_id)
            .and_then(|rt| rt.active_run);
        if active.as_ref() != Some(&caller.run_id) {
            return err(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "the calling run has ended, so nothing was written",
            );
        }
        // Path B live widget delta: stream inline fragment to connected subscribers under
        // `ContentStreamKind::WidgetHtml` so clients can paint while asset persistence finishes.
        let widget_stream_id = if let crate::html_render::Source::Html(ref html) = source {
            let stream_item_id = ItemId::new(format!("widget-{:016x}", rand::random::<u64>()));
            let limit = goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES;
            let mut end = html.len().min(limit);
            while end > 0 && !html.is_char_boundary(end) {
                end -= 1;
            }
            self.stream_text(
                &caller.thread_id,
                &stream_item_id,
                goat2_contracts::ContentStreamKind::WidgetHtml,
                &html[..end],
            );
            Some(stream_item_id)
        } else {
            None
        };
        // Read and prepare outside the run lock: a slow or hung read must never hold up the
        // run's end (finish_run, Stop). Only the commit below holds it. At most
        // RENDERS_AT_ONCE pages are prepared at once (each can hold ~80 MiB while inlining),
        // and a call gives up after RENDER_DEADLINE (a read on a hung mount); the permit stays
        // with the blocking work until it really ends, so hung reads cannot pile up.
        let data_dir = self.options().data_dir.clone();
        let fenced = goat2_host_kit::fenced_files::FencedCaller::of(caller.thread_id.as_str());
        let prepared = tokio::time::timeout(crate::html_render::RENDER_DEADLINE, async move {
            let permit = render_permits()
                .clone()
                .acquire_owned()
                .await
                .expect("render permits are never closed");
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let files = fenced.map(|caller| caller.files()).transpose();
                let files = files.map_err(crate::html_render::HtmlRenderError::Fence)?;
                let reach = crate::html_render::Reach {
                    internal: Some(&data_dir),
                    fenced: files.as_ref(),
                };
                crate::html_render::render_for(source, reach)
            })
            .await
        })
        .await;
        let page = match prepared {
            Ok(Ok(Ok(page))) => page,
            Ok(Ok(Err(e))) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                return e.into_result();
            }
            Ok(Err(e)) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                return internal(e);
            }
            Err(_) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                tracing::warn!(
                    target: "goat2_host_core::core::mcp_ops",
                    "html.render gave up after {:?}: pages being prepared are slow or stuck",
                    crate::html_render::RENDER_DEADLINE
                );
                return SurfaceResult::err(
                    ErrorCode::Timeout,
                    "render_timeout",
                    "The page could not be prepared in time: GOAT is busy preparing other pages, or a file it reads is on a slow disk. Nothing was published; retry with the same clientRequestId.",
                    true,
                );
            }
        };
        // Commit only while the calling run is still active; the guard moves into the blocking
        // write, so a call dropped mid-write still holds the lock until the write ends and a call
        // dropped before it never writes.
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                return *e;
            }
        };
        let assets = self.files_state().assets().clone();
        let thread = caller.thread_id.clone();
        let mode = args.mode.unwrap_or_default();
        let published = tokio::task::spawn_blocking(move || {
            let _fenced = fenced;
            crate::html_render::keep(&assets, &thread, &page, &args.title, args.height, mode)
        })
        .await;
        if let Some(stream_item_id) = widget_stream_id {
            self.stream_done(&caller.thread_id, &stream_item_id);
        }
        match published {
            Ok(Ok(reference)) => {
                // Kept for an engine that replaces the result with a summary (Antigravity): its
                // row takes the page back by title and optional height (html_render/recover.rs).
                self.files_state().html_renders().record(
                    &caller.thread_id,
                    &caller.run_id,
                    reference.clone(),
                );
                SurfaceResult::ok(json!({
                    "htmlRender": reference,
                    "message": crate::html_render::MESSAGE,
                }))
            }
            Ok(Err(e)) => e.into_result(),
            Err(e) => internal(e),
        }
    }

    /// The [McpHost::request_ask] effect.
    pub(super) async fn mcp_request_ask(
        &self,
        caller: &Caller,
        args: RequestAskArgs,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let kind = match args.kind {
            AskKind::Question => RequestKind::Question,
            AskKind::Approval => RequestKind::Approval,
            AskKind::Decision => RequestKind::Decision,
        };
        if kind == RequestKind::Decision && args.options.len() < 2 {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "a decision needs at least two options",
            );
        }
        let non_blocking = args.non_blocking == Some(true);
        if non_blocking && kind == RequestKind::Approval {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "approval requests cannot be non-blocking",
            );
        }
        let summary = clamp_chars(&args.summary, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let response_for = |request_id: &RequestId, state: &str| {
            if non_blocking {
                let message = if state == "resolved" {
                    "This async request was already resolved."
                } else {
                    "Async request posted; continue working. The user's reply will be delivered when answered."
                };
                SurfaceResult::ok(json!({
                    "requestId": request_id.as_str(),
                    "kind": format!("{kind:?}").to_lowercase(),
                    "title": summary.clone(),
                    "state": state,
                    "nonBlocking": true,
                    "message": message,
                }))
            } else {
                SurfaceResult::NeedsHuman {
                    handoff: Handoff {
                        handoff_id: request_id.to_string(),
                        approval: None,
                        kind: format!("{kind:?}").to_lowercase(),
                        title: summary.clone(),
                        state: state.to_owned(),
                        expires_at: None,
                        target_path: "request.ask".to_owned(),
                    },
                    next: None,
                    cell_abort: None,
                }
            }
        };
        let expires_at = match args.expires_at.as_deref().map(crate::bot::asks::expiry) {
            Some(Err(message)) => {
                return err(ErrorCode::InvalidRequest, "invalid_params", message);
            }
            Some(Ok(at)) => Some(at),
            None => None,
        };
        let expected_context = args
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(|d| clamp_chars(d, goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS));
        let expected_options = (kind == RequestKind::Decision).then(|| args.options.clone());
        let expected_recommended = if kind == RequestKind::Decision {
            args.recommended.clone()
        } else {
            None
        };
        let expected_response_mode =
            non_blocking.then_some(goat2_contracts::RequestResponseMode::Async);
        let questions_in_lines = |lines: &[goat2_contracts::LogLine],
                                  item_id: &ItemId|
         -> Vec<goat2_contracts::UserInputQuestion> {
            lines
                .iter()
                .rev()
                .find_map(|l| match &l.event {
                    LogEvent::ItemCompleted(done) if &done.item.id == item_id => {
                        match &done.item.body {
                            goat2_contracts::TurnItemBody::UserInputRequest {
                                questions, ..
                            } => Some(questions.clone()),
                            _ => None,
                        }
                    }
                    _ => None,
                })
                .unwrap_or_default()
        };
        let matches_existing =
            |existing: &RequestOpened, lines: Option<&[goat2_contracts::LogLine]>| {
                let existing_questions = match (&existing.item_id, lines) {
                    (Some(id), Some(lines)) => questions_in_lines(lines, id),
                    _ => Vec::new(),
                };
                existing.kind == kind
                    && existing.summary == summary
                    && existing.context == expected_context
                    && existing.options == expected_options
                    && existing.recommended == expected_recommended
                    && existing.expires_at == expires_at
                    && existing.response_mode == expected_response_mode
                    && existing_questions == args.questions
            };
        // A key names the request: a retry, also after a restart, returns the same handoff.
        let request_id = match &args.client_request_id {
            Some(key) => RequestId::new(format!(
                "ask_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "request.ask", key])
            )),
            None => RequestId::new(new_id("req")),
        };
        if args.client_request_id.is_some() {
            if let Some(existing) = self.store().fold(&caller.thread_id).and_then(|f| {
                f.open_requests
                    .into_iter()
                    .find(|r| r.request_id == request_id)
            }) {
                let open_lines = if existing.item_id.is_some() {
                    match self.whole_log(&caller.thread_id).await {
                        Ok(lines) => Some(lines),
                        Err(e) => return *e,
                    }
                } else {
                    None
                };
                if matches_existing(&existing, open_lines.as_deref()) {
                    return response_for(&request_id, "open");
                }
                return err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different request arguments",
                );
            }
            let lines = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines,
                Err(e) => return *e,
            };
            let existing = lines.iter().rev().find_map(|l| match &l.event {
                LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
                _ => None,
            });
            if let Some(existing) = existing {
                if matches_existing(existing, Some(&lines)) {
                    return response_for(&request_id, "resolved");
                }
                return err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different request arguments",
                );
            }
        }
        // Questions with choices: the waiting item goes into the timeline first, so the card
        // renders them (as for an engine's user_input_request), and the request points at it.
        let mut events = if kind == RequestKind::Question {
            let open = self
                .store()
                .fold(&caller.thread_id)
                .map(|fold| fold.open_requests)
                .unwrap_or_default();
            crate::core::restart_recovery_helpers::supersede_message_questions(&open)
        } else {
            Vec::new()
        };
        let item_id = (!args.questions.is_empty()).then(|| {
            let item = crate::bot::asks::question_item(
                &caller.thread_id,
                &caller.run_id,
                &request_id,
                args.questions.clone(),
            );
            let id = item.id.clone();
            events.push(LogEvent::ItemCompleted(Box::new(
                goat2_contracts::ItemCompleted {
                    run_id: caller.run_id.clone(),
                    item,
                    engine_locator: None,
                    blob: None,
                    full_item: None,
                },
            )));
            id
        });
        let opened = RequestOpened {
            response_mode: expected_response_mode,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: request_id.clone(),
            // An agent's own ask is thread-level (runId null), like P2-E's decision asks: it stays
            // answerable after a restart, and it is no evidence that the current run reached the
            // engine (the call may come from an older turn the driver is still waiting out, or
            // land while start_turn has not answered).
            run_id: None,
            item_id,
            kind: kind.clone(),
            summary: summary.clone(),
            // `detail` is what the person needs to know to decide (v1 DecisionItem.context).
            context: expected_context,
            options: expected_options,
            recommended: expected_recommended,
            item: None,
            // Typed (contracts step 3h-2, I-8): the agent's own ask, answered as an input.
            origin: Some(goat2_contracts::RequestOrigin::Agent),
            expires_at,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        };
        events.push(LogEvent::RequestOpened(opened.clone()));
        if let Err(e) = self.append(&caller.thread_id, events) {
            return internal(e);
        }
        crate::bot::guards::child_reports_answered_by_thread(self, &caller.thread_id);
        // A worker's ask goes to the thread that started it first (O-1, v1 DecisionRouting).
        if caller.kind == ThreadKind::Worker {
            tokio::spawn(crate::bot::routing::opened(
                self.0.clone(),
                caller.thread_id.clone(),
                opened,
            ));
        }
        response_for(&request_id, "open")
    }

    /// The [McpHost::attachment_prepare_upload] effect.
    pub(super) async fn mcp_attachment_prepare_upload(
        &self,
        caller: &Caller,
        args: crate::api::AttachmentPrepareUploadArgs,
    ) -> SurfaceResult {
        use crate::assets::uploads::CreateError;
        if let Err(error) = attachment_target(self, caller, None) {
            return (*error).into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let thread = match attachment_target(self, caller, None) {
            Ok(thread) => thread,
            Err(error) => return (*error).into(),
        };
        let key = mcp_command_key(caller, "attachment.prepare_upload", &args.client_request_id);
        let uploads = self.files_state().uploads().clone();
        let made = tokio::task::spawn_blocking(move || {
            uploads.create_for_caller(&thread, &thread, &key, args.upload)
        })
        .await;
        match made {
            Ok(Ok(url)) => match serde_json::to_value(url) {
                Ok(value) => SurfaceResult::ok(value),
                Err(e) => internal(e),
            },
            Ok(Err(CreateError::ThreadNotFound)) => err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            ),
            Ok(Err(CreateError::Conflict)) => err(
                ErrorCode::Conflict,
                "idempotency_mismatch",
                "Key already used with different arguments",
            ),
            // Nothing was kept: a retry with the same key runs again.
            Ok(Err(CreateError::Storage)) | Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "internal",
                "the upload could not be prepared",
                true,
            ),
        }
    }

    /// The [McpHost::attachment_deliver] effect: the bytes are copied into the thread first, so the
    /// person can open them later whatever happens to the original, and only files stored here ever
    /// reach a client.
    pub(super) async fn mcp_attachment_deliver(
        &self,
        caller: &Caller,
        args: crate::api::AttachmentDeliverArgs,
    ) -> SurfaceResult {
        use crate::mcp::agent_attachments::{admit_for_reply, reply_reaches_home};
        use goat2_host_kit::reply_files::REPLY_FILES_MAX;
        // A scan holds a whole file in memory.
        static SCANS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        let thread = caller.thread_id.clone();
        let mut admitted = match admit_for_reply(self, caller, &args.paths).await {
            Ok(admitted) => admitted,
            Err(refusal) => return refusal,
        };
        let from_home = admitted.iter().any(|file| file.from_home);
        // A file a worker or another machine sent here is stored under its upload's id. Its card
        // shows the name it was sent under.
        let blobs = self
            .options()
            .data_dir
            .join("threads")
            .join(thread.as_str())
            .join("blobs");
        for (path, file) in args.paths.iter().zip(&mut admitted) {
            let path = std::path::Path::new(path);
            if path.parent() == Some(blobs.as_path())
                && let Some(blob) = path.file_name().and_then(|name| name.to_str())
                && let Some(name) = self.files_state().uploads().name_of_blob(&thread, blob)
            {
                file.name = name;
            }
        }
        let turn = SCANS.acquire().await;
        let scanned = tokio::task::spawn_blocking(move || {
            let checked =
                goat2_host_mcp::outbound_upload_guard::check_admitted_files(&mut admitted);
            (admitted, checked.err())
        })
        .await;
        drop(turn);
        let admitted = match scanned {
            Ok((admitted, None)) => admitted,
            Ok((_, Some(refusal))) => return refusal,
            Err(error) => return internal(error),
        };
        let request = format!("{}:{}", caller.run_id, args.client_request_id);
        let key = mcp_command_key(caller, "attachment.deliver", &request);
        let _guard = match crate::mcp::agent_attachments::guard(self, &format!("deliver:{key}")) {
            Ok(guard) => guard,
            Err(refusal) => return refusal,
        };
        let stored = match crate::mcp::agent_attachments::upload_into(
            self,
            Some(&thread),
            admitted,
            &format!("reply:{key}"),
        )
        .await
        {
            Ok(stored) => stored,
            Err(refusal) => return refusal,
        };
        // Held to the end: the run cannot finish between this check and the files joining it. A run
        // that ended leaves its copies unsent, and the upload sweep removes them.
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let waiting = self
            .runtime_of(&thread)
            .map_or(0, |rt| rt.reply_files.count(&caller.run_id));
        if waiting + stored.len() > REPLY_FILES_MAX {
            return err(
                ErrorCode::InvalidRequest,
                "too_many_files",
                format!("One reply carries at most {REPLY_FILES_MAX} files; zip them into one."),
            );
        }
        let marked = {
            let uploads = self.files_state().uploads().clone();
            let (thread, stored, key) = (thread.clone(), stored.clone(), key.clone());
            tokio::task::spawn_blocking(move || {
                uploads.resolve_for_send(Some(&thread), &stored, true, Some(&key))
            })
            .await
        };
        let resolved = match marked {
            Ok(Ok(resolved)) => resolved,
            Ok(Err(error)) => return upload_resolve_refusal(error),
            Err(error) => return internal(error),
        };
        // The person may have lowered the thread while the files were read. Nothing waits between this
        // question and the files joining the reply, so a change is either before both or after both.
        if from_home && !reply_reaches_home(&self.0, caller) {
            let uploads = self.files_state().uploads().clone();
            let undone = tokio::task::spawn_blocking(move || {
                uploads.undo_sent(&thread, &resolved.marked, &key, resolved.marked_at);
            });
            return match undone.await {
                Ok(()) => SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_changed",
                    "the access of this thread changed while the files were read; nothing was attached",
                    true,
                ),
                Err(error) => internal(error),
            };
        }
        let files = resolved.attachments;
        let delivered: Vec<Value> = files
            .iter()
            .map(|file| json!({"attachmentId": file.id, "name": file.name, "sizeBytes": file.size_bytes}))
            .collect();
        self.runtime_update(&thread, |rt| rt.reply_files.add(&caller.run_id, files));
        SurfaceResult::ok(json!({ "files": delivered }))
    }

    /// The [McpHost::attachment_discard] effect.
    pub(super) async fn mcp_attachment_discard(
        &self,
        caller: &Caller,
        args: crate::api::AttachmentDiscardArgs,
    ) -> SurfaceResult {
        use crate::assets::uploads::DiscardError;
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let thread = match attachment_target(self, caller, None) {
            Ok(thread) => thread,
            Err(error) => return (*error).into(),
        };
        let uploads = self.files_state().uploads().clone();
        let id = args.attachment_id;
        let discarded =
            tokio::task::spawn_blocking(move || uploads.discard(&thread, &thread, &id)).await;
        let failed = |code, reason: &str, message: &str| err(code, reason, message);
        match discarded {
            Ok(Ok(())) => SurfaceResult::ok(json!({})),
            Ok(Err(DiscardError::NotFound)) => failed(
                ErrorCode::NotFound,
                "attachment_not_found",
                "This caller has no pending upload with that attachmentId.",
            ),
            // v1 handlers.ts:166-170.
            Ok(Err(DiscardError::NotOwner)) => failed(
                ErrorCode::PermissionDenied,
                "not_owner",
                "Only the caller that prepared a pending upload can discard it.",
            ),
            Ok(Err(DiscardError::Sent)) => failed(
                ErrorCode::FailedPrecondition,
                "already_sent",
                "The upload was sent to the thread; delivered attachments are never deleted.",
            ),
            Ok(Err(DiscardError::Swept)) => failed(
                ErrorCode::FailedPrecondition,
                "swept",
                "The upload was removed after a day unsent.",
            ),
            Ok(Err(DiscardError::Discarded)) => failed(
                ErrorCode::FailedPrecondition,
                "discarded",
                "The upload was already discarded.",
            ),
            // v1 handlers.ts:173-180.
            Ok(Err(DiscardError::Storage)) | Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "attachment_remove_failed",
                "The pending upload could not be removed. Discard it again.",
                true,
            ),
        }
    }

    /// The [McpHost::thread_send_attachments] effect.
    pub(super) async fn mcp_thread_send_attachments(
        &self,
        caller: &Caller,
        args: crate::api::ThreadSendAttachmentsArgs,
    ) -> SurfaceResult {
        if let Err(error) = attachment_target(self, caller, args.thread_id.as_ref()) {
            return (*error).into();
        }
        if let Some(target) = args
            .thread_id
            .as_ref()
            .filter(|target| *target != &caller.thread_id)
            .cloned()
        {
            return self
                .mcp_cross_thread_send_attachments(caller, args, target)
                .await;
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let thread = match attachment_target(self, caller, args.thread_id.as_ref()) {
            Ok(thread) => thread,
            Err(error) => return (*error).into(),
        };
        // The send goes to the caller's own actor, which takes this fence to end its run: waiting
        // on that actor while holding it could deadlock with a run that is ending. The actor checks
        // the calling run when it admits the input instead (CallerRun, as merge_back does).
        drop(fenced);
        let command = crate::api::Command::SendInput {
            context_records: None,
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(
                caller,
                "thread.send_attachments",
                &args.client_request_id,
            ),
            thread_id: thread.clone(),
            machine: None,
            text: args.message.unwrap_or_default(),
            // v1 steer_when_ready (handlers.ts:215): into the running turn, or the next one.
            mode: goat2_contracts::InputMode::Steer,
            attachments: Some(args.attachments.into_iter().map(Into::into).collect()),
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        };
        let reply = crate::core::commands::handle_merge_back_for(
            self,
            command,
            Some(crate::core::commands::CallerRun {
                thread_id: caller.thread_id.clone(),
                run_id: caller.run_id.clone(),
                process_generation: caller.process_generation,
            }),
        )
        .await;
        match reply {
            Ok(value) => SurfaceResult::ok(json!({
                "threadId": value.thread_id.unwrap_or(thread),
                "inputId": value.input_id,
                "runId": value.run_id,
            })),
            Err(error) => command_surface(Err(error)),
        }
    }

    /// Copy caller-owned staged uploads to another local thread through thread.send. Source and
    /// target upload locks are never held together, and thread.send drops the caller fence before
    /// awaiting the target actor for this staged-send path.
    async fn mcp_cross_thread_send_attachments(
        &self,
        caller: &Caller,
        args: crate::api::ThreadSendAttachmentsArgs,
        target: ThreadId,
    ) -> SurfaceResult {
        use goat2_contracts::ChatAttachmentTypeKnown;
        use goat2_contracts::limits::{ATTACHMENT_FILE_MAX_BYTES, ATTACHMENT_IMAGE_MAX_BYTES};

        // The blob's generated filename is admitted below. Apply the same policy to the original
        // name and declared type as well, so restoring its metadata cannot widen those checks.
        for attachment in &args.attachments {
            if crate::assets::agent_files::is_secret_path(std::path::Path::new(&attachment.name)) {
                let error = crate::assets::agent_files::AdmitError::Secret;
                return err(
                    ErrorCode::PermissionDenied,
                    error.reason(),
                    error.message(&attachment.name),
                );
            }
            let limit = match attachment.kind {
                ChatAttachmentTypeKnown::Image => ATTACHMENT_IMAGE_MAX_BYTES,
                ChatAttachmentTypeKnown::File => ATTACHMENT_FILE_MAX_BYTES,
            };
            if attachment.size_bytes > limit {
                let error = crate::assets::agent_files::AdmitError::TooLarge { limit };
                return err(
                    ErrorCode::InvalidRequest,
                    error.reason(),
                    error.message(&attachment.name),
                );
            }
        }

        let request_key =
            mcp_command_key(caller, "thread.send_attachments", &args.client_request_id);
        let source_attachments: Vec<goat2_contracts::ChatAttachment> =
            args.attachments.iter().cloned().map(Into::into).collect();
        let sources = {
            let uploads = self.files_state().uploads().clone();
            let thread = caller.thread_id.clone();
            let caller_id = caller.thread_id.clone();
            let sent = source_attachments.clone();
            let key = request_key.clone();
            tokio::task::spawn_blocking(move || {
                uploads.cross_thread_sources(&thread, &caller_id, &sent, &key)
            })
            .await
        };
        let sources = match sources {
            Ok(Ok(sources)) => sources,
            Ok(Err(error)) => return upload_resolve_refusal(error),
            Err(error) => return internal(error),
        };
        let paths = sources
            .iter()
            .map(|source| source.path.to_string_lossy().into_owned())
            .collect();
        let sent = self
            .mcp_thread_send_with_staged(
                caller,
                ThreadSendArgs {
                    thread_id: target.clone(),
                    host: None,
                    text: args.message.clone().unwrap_or_default(),
                    mode: None,
                    client_request_id: Some(request_key.clone()),
                    wait_for_reply: None,
                    wait_timeout_ms: None,
                    reply_to: None,
                    attachments: Some(paths),
                    purpose: None,
                    subject: None,
                },
                Some(args.attachments.clone()),
            )
            .await;
        let value = match sent {
            SurfaceResult::Ok { value, .. } => value,
            other => return other,
        };

        // The target accepted its input. Mark only the caller's records now, after every target
        // actor wait and target upload lock have ended. Replaying the same key is idempotent.
        let marked = {
            let uploads = self.files_state().uploads().clone();
            let thread = caller.thread_id.clone();
            let key = request_key.clone();
            let sent = source_attachments.clone();
            tokio::task::spawn_blocking(move || {
                uploads.resolve_for_send(Some(&thread), &sent, true, Some(&key))
            })
            .await
        };
        match marked {
            Ok(Ok(_)) => SurfaceResult::ok(json!({
                "threadId": value["threadId"].clone(),
                "inputId": value["inputId"].clone(),
                "runId": value["runId"].clone(),
            })),
            Ok(Err(error)) => upload_resolve_refusal(error),
            Err(error) => internal(error),
        }
    }

    /// The [McpHost::mcp_host_diagnostics] effect.
    pub(super) async fn mcp_mcp_host_diagnostics(
        &self,
        caller: &Caller,
        args: crate::api::HostDiagnosticsArgs,
    ) -> SurfaceResult {
        let remote =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(remote) => remote,
                Err(e) => return e,
            };
        let opts = match Host::host_diagnostics_options(
            args.include_logs,
            args.log_limit,
            args.min_log_level,
            args.log_category,
            args.rescan_strays.unwrap_or(false),
            args.rescan_storage.unwrap_or(false),
        ) {
            Ok(opts) => opts,
            Err(e) => return e,
        };
        if let Some(peer_host) = remote {
            // Another machine's snapshot is read only: a rescan starts work there, so it is asked
            // for on that machine itself.
            if opts.rescan_strays || opts.rescan_storage {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "rescanStrays and rescanStorage run only on this host; leave them out when passing host",
                    false,
                );
            }
            return crate::mcp::remote_dispatch::host_diagnostics_remote(
                self, caller, &peer_host, opts,
            )
            .await;
        }
        self.host_diagnostics_value(opts).await
    }
}
