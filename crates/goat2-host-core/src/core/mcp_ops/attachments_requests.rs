//! html.render, request.ask, attachments and host diagnostics: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

impl Host {
    /// The [McpHost::html_render] effect.
    pub(super) async fn mcp_html_render(
        &self,
        caller: &Caller,
        args: HtmlRenderArgs,
    ) -> SurfaceResult {
        let source = match (args.html, args.path) {
            (Some(html), None) => crate::html_render::Source::Html(html),
            (None, Some(path)) => {
                let full_access = self
                    .inner
                    .store
                    .card(&caller.thread_id)
                    .is_some_and(|card| {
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
        let data_dir = self.inner.opts.data_dir.clone();
        let prepared = tokio::time::timeout(crate::html_render::RENDER_DEADLINE, async move {
            let permit = render_permits()
                .clone()
                .acquire_owned()
                .await
                .expect("render permits are never closed");
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                crate::html_render::render(source, Some(&data_dir))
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
        let assets = self.inner.files.assets().clone();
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
                self.inner.files.html_renders().record(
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
        let summary = clamp_chars(&args.summary, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let handoff = |request_id: &RequestId, state: &str| SurfaceResult::NeedsHuman {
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
        };
        let expires_at = match args.expires_at.as_deref().map(crate::bot::asks::expiry) {
            Some(Err(message)) => {
                return err(ErrorCode::InvalidRequest, "invalid_params", message);
            }
            Some(Ok(at)) => Some(at),
            None => None,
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
            if self
                .inner
                .store
                .fold(&caller.thread_id)
                .is_some_and(|f| f.open_requests.iter().any(|r| r.request_id == request_id))
            {
                return handoff(&request_id, "open");
            }
            let seen = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines.iter().any(
                    |l| matches!(&l.event, LogEvent::RequestOpened(r) if r.request_id == request_id),
                ),
                Err(e) => return *e,
            };
            if seen {
                return handoff(&request_id, "resolved");
            }
        }
        // Questions with choices: the waiting item goes into the timeline first, so the card
        // renders them (as for an engine's user_input_request), and the request points at it.
        let mut events = if kind == RequestKind::Question {
            let open = self
                .inner
                .store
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
                },
            )));
            id
        });
        let opened = RequestOpened {
            response_mode: None,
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
            context: args
                .detail
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(|d| clamp_chars(d, goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS)),
            options: (kind == RequestKind::Decision).then(|| args.options.clone()),
            recommended: if kind == RequestKind::Decision {
                args.recommended.clone()
            } else {
                None
            },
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
                self.clone(),
                caller.thread_id.clone(),
                opened,
            ));
        }
        handoff(&request_id, "open")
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
        let uploads = self.inner.files.uploads().clone();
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
        let uploads = self.inner.files.uploads().clone();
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
            model_override: None,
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
        let opts = match Self::host_diagnostics_options(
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

    /// Checks `host.diagnostics` options (here and for a peer's read of this machine).
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type
    pub(crate) fn host_diagnostics_options(
        include_logs: Option<bool>,
        log_limit: Option<usize>,
        min_log_level: Option<crate::diagnostics::HostLogLevel>,
        log_category: Option<String>,
        rescan_strays: bool,
        rescan_storage: bool,
    ) -> Result<crate::diagnostics::HostDiagnosticsOptions, SurfaceResult> {
        let log_limit = match log_limit {
            Some(limit) if !(1..=crate::diagnostics::DEFAULT_RING_CAPACITY).contains(&limit) => {
                return Err(SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!(
                        "logLimit must be between 1 and {} (got {limit})",
                        crate::diagnostics::DEFAULT_RING_CAPACITY
                    ),
                    false,
                ));
            }
            Some(limit) => limit,
            None => 100,
        };
        if log_category
            .as_deref()
            .is_some_and(|category| category.trim().is_empty())
        {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "logCategory must be a non-empty string when provided",
                false,
            ));
        }
        Ok(crate::diagnostics::HostDiagnosticsOptions {
            include_logs: include_logs.unwrap_or(true),
            log_limit,
            min_log_level,
            log_category,
            rescan_strays,
            rescan_storage,
        })
    }

    /// This machine's diagnostics snapshot as the `host.diagnostics` answer.
    pub(crate) async fn host_diagnostics_value(
        &self,
        opts: crate::diagnostics::HostDiagnosticsOptions,
    ) -> SurfaceResult {
        let Some(snapshot) = crate::api::WsHost::diagnostics_snapshot(self, opts).await else {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "diagnostics_unavailable",
                "Host diagnostics are not available on this host",
                false,
            );
        };
        match serde_json::to_value(&snapshot) {
            Ok(val) => SurfaceResult::ok(val),
            Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "serialization_failed",
                "failed to serialize host diagnostics snapshot",
                false,
            ),
        }
    }
}
