//! thread.read, thread.wait and thread interrupts: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

impl McpSurface {
    /// The [McpHost::thread_read] effect.
    pub(super) async fn mcp_thread_read(
        &self,
        caller: &Caller,
        args: ThreadReadArgs,
    ) -> SurfaceResult {
        let remote_host = match crate::mcp::remote_dispatch::resolve_target_host_for_thread(
            self,
            caller,
            &args.thread_id,
            args.host.as_deref(),
        ) {
            Ok(h) => h,
            Err(e) => return e,
        };
        if let Err(denied) = crate::core::cross_thread_access::authorize_history_access(
            self,
            caller,
            &args.thread_id,
            remote_host.is_some(),
            false,
        )
        .await
        {
            return denied.into();
        }
        let view = match args.view.as_deref().map(str::trim) {
            None => ThreadReadView::Default,
            Some("messages") => ThreadReadView::Messages,
            Some("activity") => ThreadReadView::Activity,
            Some("summary") => ThreadReadView::Summary,
            Some(other) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!(
                        "invalid view '{other}'; expected 'messages', 'activity', or 'summary'"
                    ),
                );
            }
        };
        if args.limit == Some(0) || args.tail == Some(0) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "limit and tail must be at least 1",
            );
        }
        if args.run_limit == Some(0) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "runLimit must be at least 1",
            );
        }
        if args.max_chars_per_item == Some(0) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "maxCharsPerItem must be at least 1",
            );
        }
        if let Some(peer_host) = remote_host {
            return crate::mcp::remote_dispatch::thread_read_remote(self, caller, &peer_host, args)
                .await;
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if view == ThreadReadView::Summary {
            let rt = self.runtime_of(&card.id);
            let busy = rt.as_ref().is_some_and(|r| r.busy);
            let report_json = rt.and_then(|r| r.report).map(|(outcome, summary)| {
                json!({
                    "outcome": outcome,
                    "summary": summary,
                })
            });
            let fenced = self.with_fence(card);
            let card_val = card_json(&fenced);
            return SurfaceResult::ok(json!({
                "view": "summary",
                "card": card_val,
                "thread": card_val,
                "lines": [],
                "hasMore": false,
                "nextBefore": serde_json::Value::Null,
                "summaryDigest": {
                    "status": fenced.status,
                    "running": busy,
                    "activeRunId": fenced.active_run_id,
                    "openAsks": fenced.open_asks,
                    "latestAnswerExcerpt": fenced.latest_answer_excerpt,
                    "result": report_json,
                },
            }));
        }
        let limit = args.limit.or(args.tail).unwrap_or(20).clamp(1, 100) as usize;
        let before = args.before.unwrap_or(u64::MAX);
        let after_position = args.after_position;
        let run_limit = args.run_limit.map(|n| n.clamp(1, 50) as usize);
        let max_chars_per_item = args.max_chars_per_item.map(|n| n.clamp(1, 20_000) as usize);
        let store = self.store().clone();
        let assets = self.files_state().assets().clone();
        let id = card.id.clone();
        let page = tokio::task::spawn_blocking(move || {
            let (mut lines, mut store_has_more) = store.read_page(&id, before, limit)?;
            if let Some(after) = after_position {
                if lines.first().is_some_and(|l| l.seq <= after) {
                    store_has_more = false;
                }
                lines.retain(|l| l.seq > after);
            }
            if view == ThreadReadView::Messages {
                lines.retain(|l| is_message_view_event(&l.event));
            } else if view == ThreadReadView::Activity {
                lines.retain(|l| is_activity_view_event(&l.event));
            }
            let mut trimmed_by_runs = false;
            if let Some(max_runs) = run_limit {
                let mut kept_runs = std::collections::HashSet::new();
                for line in lines.iter().rev() {
                    if let Some(rid) = log_event_run_id(&line.event)
                        && kept_runs.len() < max_runs
                    {
                        kept_runs.insert(rid);
                    }
                }
                let before_len = lines.len();
                lines.retain(|line| {
                    log_event_run_id(&line.event).is_none_or(|rid| kept_runs.contains(&rid))
                });
                if lines.len() < before_len {
                    trimmed_by_runs = true;
                }
            }
            if view != ThreadReadView::Activity {
                enrich_video_attachment_metadata(&assets, &id, &mut lines);
            }
            Ok::<_, goat2_thread_store::StoreError>((lines, store_has_more, trimmed_by_runs))
        })
        .await;
        match page {
            Ok(Ok((mut lines, store_has_more, trimmed_by_runs))) => {
                if let Some(max_chars) = max_chars_per_item {
                    for line in &mut lines {
                        truncate_log_line_text(line, max_chars);
                    }
                }
                let (lines, trimmed_by_bytes) =
                    cap_thread_read_lines(lines, THREAD_READ_PAGE_MAX_BYTES);
                let has_more = store_has_more || trimmed_by_bytes || trimmed_by_runs;
                let next_before = lines.first().map(|l| l.seq);
                let card_val = card_json(&self.with_fence(card));
                let mut response = json!({
                    "card": card_val,
                    "thread": card_val,
                    "lines": lines,
                    "hasMore": has_more,
                    "nextBefore": if has_more { next_before } else { None },
                });
                if let Some(view_name) = view.as_str() {
                    response["view"] = json!(view_name);
                }
                SurfaceResult::ok(response)
            }
            Ok(Err(e)) => internal(e),
            Err(e) => internal(e),
        }
    }

    /// The [McpHost::thread_wait] effect.
    pub(super) async fn mcp_thread_wait(
        &self,
        caller: &Caller,
        mut args: ThreadWaitArgs,
    ) -> SurfaceResult {
        let remote_host = match crate::mcp::remote_dispatch::resolve_target_host_for_thread(
            self,
            caller,
            &args.thread_id,
            args.host.as_deref(),
        ) {
            Ok(h) => h,
            Err(e) => return e,
        };
        let has_host = remote_host.is_some();
        let used_override = match crate::core::cross_thread_access::authorize_history_access(
            self,
            caller,
            &args.thread_id,
            has_host,
            true,
        )
        .await
        {
            Ok(used) => used,
            Err(denied) => return denied.into(),
        };
        if let Some(ref run_id) = args.run_id
            && run_id.as_str().trim().is_empty()
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "runId must not be empty",
            );
        }
        if args.reply_mode() {
            if let Some(peer_host) = remote_host {
                args.host = Some(peer_host);
            }
            return self.thread_wait_reply(caller, args).await;
        }
        if let Some(peer_host) = remote_host {
            let res =
                crate::mcp::remote_dispatch::thread_wait_remote(self, caller, &peer_host, args)
                    .await;
            return crate::core::cross_thread_access::gate_wait_result_if_override(
                self,
                caller,
                used_override,
                true,
                res,
            )
            .await;
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(c) if c.id != caller.thread_id => c,
            Ok(_) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "cannot wait on itself",
                );
            }
            Err(e) => return *e,
        };
        let res = self.run_wait_on(caller, card, &args, &|_| true).await;
        crate::core::cross_thread_access::gate_wait_result_if_override(
            self,
            caller,
            used_override,
            false,
            res,
        )
        .await
    }

    /// The [McpHost::authorize_thread_interrupt] effect.
    pub(super) async fn mcp_authorize_thread_interrupt(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadInterruptArgs,
    ) -> Result<(), SurfaceError> {
        // A thread on another machine is authorized there, against its launch binding.
        match crate::mcp::remote_dispatch::resolve_target_host_for_thread(
            self,
            caller,
            &args.thread_id,
            args.host.as_deref(),
        ) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "invalid host",
                    false,
                ));
            }
        }
        let card = self
            .own_child_or_launch(caller, &args.thread_id)
            .map_err(refusal)?;
        if let Some(client) = outside_client_for_caller(caller)
            && client.runtime_mode_ceiling().is_none_or(|ceiling| {
                crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode)
            })
        {
            return Err(SurfaceError::new(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Thread {} runs in {} mode, above this client token's {} mode.",
                    card.id,
                    card.engine.runtime_mode.as_str(),
                    client.mode.as_str()
                ),
                false,
            ));
        }
        Ok(())
    }

    /// The [McpHost::thread_interrupt] effect.
    pub(super) async fn mcp_thread_interrupt(
        &self,
        caller: &Caller,
        args: crate::api::ThreadInterruptArgs,
    ) -> SurfaceResult {
        if args.stop_cascade && args.run_id.is_some() {
            let m = crate::api::STOP_CASCADE_WITH_RUN_ID;
            return err(ErrorCode::InvalidRequest, "invalid_params", m);
        }
        if args.stop_cascade && outside_client_for_caller(caller).is_some() {
            // A cancel takes no client ceiling into the thread's actor, as an interrupt does.
            let m = "stopCascade is for GOAT threads; interrupt without it.";
            return err(ErrorCode::PermissionDenied, "capability_denied", m);
        }
        match crate::mcp::remote_dispatch::resolve_target_host_for_thread(
            self,
            caller,
            &args.thread_id,
            args.host.as_deref(),
        ) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_interrupt_remote(
                    self, caller, &peer_host, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        if let Err(error) = self.authorize_thread_interrupt(caller, &args).await {
            return error.into();
        }
        // Held across the interrupt as thread_stop holds it across Msg::Stop: a call whose run
        // has ended (or was fenced by a person's Stop) interrupts nothing (lane E P2).
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(error) = self.authorize_thread_interrupt(caller, &args).await {
            return error.into();
        }
        let host_gen = self.options().host_generation;
        if args.stop_cascade {
            let id = args.thread_id.clone();
            let expected_gen =
                crate::tool_batch::global_registry().current_generation(host_gen, &id);
            let batch_reason = args
                .reason
                .clone()
                .unwrap_or_else(|| "stop_cascade".to_owned());
            let mut res =
                crate::mcp::remote_dispatch::stop_cascade_here(self, &id, args.reason).await;
            if matches!(res, SurfaceResult::Ok { .. }) {
                if let Err(err) = crate::tool_batch::global_registry()
                    .interrupt_for_thread_if_generation(host_gen, &id, expected_gen, batch_reason)
                {
                    tracing::warn!(thread_id = %id, reason = err.code(), "skipped stale batch interrupt after stop_cascade");
                }
            } else {
                let exec_gen =
                    crate::tool_batch::global_registry().current_generation(host_gen, &id);
                crate::tool_batch::stamp_rejection_details(&mut res, exec_gen);
            }
            return res;
        }
        let id = args.thread_id.clone();
        let expected_gen = crate::tool_batch::global_registry().current_generation(host_gen, &id);
        let batch_reason = args
            .reason
            .clone()
            .unwrap_or_else(|| "thread_interrupt".to_owned());
        let input = crate::api::InterruptArgs {
            thread_id: args.thread_id,
            run_id: args.run_id,
            reason: args.reason,
            stopped_by: None,
            stop_cascade: false,
            client_request_id: Some(mcp_command_key(
                caller,
                "thread.interrupt",
                &args.client_request_id,
            )),
        };
        let interrupt_result = if let Some(client) = outside_client_for_caller(caller) {
            let Some(ceiling) = client.runtime_mode_ceiling() else {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This tool changes the environment, and this MCP client was approved for read-only access.",
                    false,
                );
            };
            self.interrupt_thread_with_ceiling(input, false, ceiling)
                .await
        } else {
            self.interrupt_thread(input, false).await
        };
        match interrupt_result {
            // v1's result shape (entries/thread.ts thread.interrupt): stopCascade and
            // childrenStopped are echoed so v1 callers reading them keep working.
            Ok(outcome) => {
                if let Err(err) = crate::tool_batch::global_registry()
                    .interrupt_for_thread_if_generation(host_gen, &id, expected_gen, batch_reason)
                {
                    tracing::warn!(thread_id = %id, reason = err.code(), "skipped stale batch interrupt after thread.interrupt");
                }
                SurfaceResult::ok(json!({
                    "threadId": id,
                    "runId": outcome.run_id,
                    "status": outcome.status,
                    "stopCascade": outcome.stop_cascade,
                    "childrenStopped": outcome.children_stopped,
                }))
            }
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                let mut res = SurfaceResult::err(e.code, e.reason, e.message, e.retryable);
                let exec_gen =
                    crate::tool_batch::global_registry().current_generation(host_gen, &id);
                crate::tool_batch::stamp_rejection_details(&mut res, exec_gen);
                res
            }
        }
    }
}

/// Maximum distinct on-disk video blobs probed per `thread.read` page for legacy log lines whose
/// attachments were recorded before upload-time video header sniffing.
const MAX_VIDEO_METADATA_PROBES_PER_READ: usize = 16;

fn enrich_video_attachment_metadata(
    assets: &crate::assets::AssetService,
    thread_id: &ThreadId,
    lines: &mut [goat2_contracts::LogLine],
) {
    let mut cache: std::collections::HashMap<
        String,
        Option<crate::assets::video_metadata::VideoMetadata>,
    > = std::collections::HashMap::new();
    let mut probes = 0usize;

    let mut enrich_slice = |attachments: &mut [goat2_contracts::ChatAttachment]| {
        for att in attachments {
            if att.duration_ms.is_some() || att.width.is_some() || att.height.is_some() {
                continue;
            }
            if !crate::assets::video_metadata::is_video_attachment_candidate(
                &att.mime_type,
                &att.name,
            ) {
                continue;
            }
            let Some(blob) = att.blob.as_ref() else {
                continue;
            };
            let meta = if let Some(cached) = cache.get(&blob.path) {
                *cached
            } else {
                if probes >= MAX_VIDEO_METADATA_PROBES_PER_READ {
                    continue;
                }
                probes += 1;
                let sniffed = assets.sniff_thread_blob_video_metadata(thread_id, blob);
                cache.insert(blob.path.clone(), sniffed);
                sniffed
            };
            if let Some(meta) = meta {
                att.duration_ms = meta.duration_ms;
                att.width = meta.width;
                att.height = meta.height;
            }
        }
    };

    for line in lines {
        match &mut line.event {
            LogEvent::InputAccepted(input) => enrich_slice(&mut input.attachments),
            LogEvent::ItemCompleted(completed) => match &mut completed.item.body {
                goat2_contracts::TurnItemBody::UserMessage { attachments, .. } => {
                    enrich_slice(attachments);
                }
                goat2_contracts::TurnItemBody::AssistantMessage {
                    attachments: Some(attachments),
                    ..
                } => {
                    enrich_slice(attachments);
                }
                _ => {}
            },
            _ => {}
        }
    }
}
