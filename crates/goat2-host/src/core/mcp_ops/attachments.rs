//! MCP `html.render`, `request.ask`, and `attachment.*` / `thread.send_attachments` handlers.

use goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS;
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{LogEvent, RequestId, RequestKind, RequestOpened, ThreadKind};
use serde_json::json;

use super::helpers::{attachment_target, command_surface, err, internal, mcp_command_key};
use crate::api::{
    AskKind, Caller, ErrorCode, Handoff, HtmlRenderArgs, RequestAskArgs, SurfaceError,
    SurfaceResult,
};
use crate::core::Host;
use crate::util::new_id;

impl Host {
    /// v1 apps/server/src/mcp/toolkits/html/handlers.ts:26-50, 80-95 @916b5ccc1b2: the caller's
    /// own thread only; exactly one of html and path; a path only from a full-access thread
    /// (the host reads the file for the caller, so a supervised thread passes the HTML its
    /// provider already let it read).
    pub(super) async fn op_html_render(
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
            Ok(Ok(Err(e))) => return e.into_result(),
            Ok(Err(e)) => return internal(e),
            Err(_) => {
                tracing::warn!(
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
            Err(e) => return *e,
        };
        let assets = self.inner.assets.clone();
        let thread = caller.thread_id.clone();
        let published = tokio::task::spawn_blocking(move || {
            let _fenced = fenced;
            crate::html_render::keep(&assets, &thread, &page, &args.title, args.height)
        })
        .await;
        match published {
            Ok(Ok(reference)) => {
                // Kept for an engine that replaces the result with a summary (Antigravity): its
                // row takes the page back by title and height (html_render/recover.rs).
                self.inner.html_renders.record(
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

    pub(super) async fn op_request_ask(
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
        let mut events = Vec::new();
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

    pub(super) async fn op_authorize_attachment_prepare_upload(
        &self,
        caller: &Caller,
        _: &crate::api::AttachmentPrepareUploadArgs,
    ) -> Result<(), SurfaceError> {
        attachment_target(self, caller, None)
            .map(|_| ())
            .map_err(|e| *e)
    }

    /// v1 `goat_attachment_prepare_upload` (toolkits/attachment/handlers.ts:131-143): the upload is
    /// the calling thread's, made by it. Its record keeps the caller-namespaced key, so the same
    /// key and arguments answer the same claim (after a restart too; a discarded one with
    /// `expiresAt` 0), other arguments are a conflict.
    pub(super) async fn op_attachment_prepare_upload(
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
        let uploads = self.inner.uploads.clone();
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

    /// v1 `goat_attachment_pending_list` (handlers.ts:144-158): the caller's unsent uploads in its
    /// own thread, whether their bytes arrived, and no URL or token.
    pub(super) async fn op_attachment_pending_list(
        &self,
        caller: &Caller,
        _: crate::api::AttachmentPendingListArgs,
    ) -> SurfaceResult {
        let uploads = self.inner.uploads.clone();
        let thread = caller.thread_id.clone();
        let pending =
            match tokio::task::spawn_blocking(move || uploads.pending(&thread, &thread)).await {
                Ok(pending) => pending,
                Err(e) => return internal(e),
            };
        let mut entries = Vec::with_capacity(pending.len());
        for upload in pending {
            let mut entry = match serde_json::to_value(&upload.metadata) {
                Ok(value) => value,
                Err(e) => return internal(e),
            };
            entry["attachmentId"] = json!(upload.attachment_id);
            entry["expiresAt"] = json!(upload.expires_at);
            entry["uploaded"] = json!(upload.uploaded);
            entries.push(entry);
        }
        SurfaceResult::ok(json!({ "uploads": entries }))
    }

    /// v1 `goat_attachment_discard` (handlers.ts:159-188): only the caller that prepared it; a
    /// failed removal leaves the record, so discarding again works.
    pub(super) async fn op_attachment_discard(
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
        let uploads = self.inner.uploads.clone();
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

    pub(super) async fn op_authorize_thread_send_attachments(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadSendAttachmentsArgs,
    ) -> Result<(), SurfaceError> {
        attachment_target(self, caller, args.thread_id.as_ref())
            .map(|_| ())
            .map_err(|e| *e)
    }

    /// v1 `goat_thread_send_attachments` (handlers.ts:189-245) through the person's send_input path
    /// (validation, binding and the command's dedupe are that path's), to the caller's own thread.
    pub(super) async fn op_thread_send_attachments(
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
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(
                caller,
                "thread.send_attachments",
                &args.client_request_id,
            ),
            thread_id: thread.clone(),
            text: args.message.unwrap_or_default(),
            // v1 steer_when_ready (handlers.ts:215): into the running turn, or the next one.
            mode: goat2_contracts::InputMode::Steer,
            attachments: Some(args.attachments.into_iter().map(Into::into).collect()),
            workspace_strategy: None,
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
}

/// Pages prepared at once across the host (html.render; lane E review of 8c583c014a).
fn render_permits() -> &'static std::sync::Arc<tokio::sync::Semaphore> {
    static PERMITS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    PERMITS.get_or_init(|| {
        std::sync::Arc::new(tokio::sync::Semaphore::new(
            crate::html_render::RENDERS_AT_ONCE,
        ))
    })
}
