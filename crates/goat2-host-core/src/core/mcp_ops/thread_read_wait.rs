//! thread.read, thread.wait and thread interrupts: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

impl Host {
    /// The [McpHost::thread_read] effect.
    pub(super) async fn mcp_thread_read(
        &self,
        caller: &Caller,
        args: ThreadReadArgs,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && (args.thread_id != caller.thread_id || args.host.is_some())
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read other conversation history.",
            );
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
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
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
        let store = self.inner.store.clone();
        let id = card.id.clone();
        let page = tokio::task::spawn_blocking(move || store.read_page(&id, before, limit)).await;
        match page {
            Ok(Ok((mut lines, mut store_has_more))) => {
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
        args: ThreadWaitArgs,
    ) -> SurfaceResult {
        if args.host.is_some()
            && outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read remote conversation history.",
            );
        }
        if let Some(denied) = history_denial(self, caller, &args.thread_id) {
            return denied.into();
        }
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
            return self.thread_wait_reply(caller, args).await;
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return crate::mcp::remote_dispatch::thread_wait_remote(self, caller, &peer_host, args)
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
        self.run_wait_on(caller, card, &args, &|_| true).await
    }

    /// A run-end `thread.wait` on `card` here, following only delegated threads `may_follow` admits.
    pub(crate) async fn run_wait_on(
        &self,
        caller: &Caller,
        card: ThreadCard,
        args: &ThreadWaitArgs,
        may_follow: &(dyn Fn(&ThreadCard) -> bool + Sync),
    ) -> SurfaceResult {
        let max_wait = self.inner.opts.max_wait;
        let total_budget = args
            .timeout_ms
            .map_or(max_wait, |ms| Duration::from_millis(ms).min(max_wait));
        let deadline = tokio::time::Instant::now() + total_budget;

        let mut base_result = if let Some(ref wanted_run) = args.run_id {
            let active_matches = self
                .runtime_of(&card.id)
                .and_then(|rt| rt.active_run)
                .as_ref()
                == Some(wanted_run);
            if active_matches {
                let budget = Some(total_budget.as_millis() as u64);
                self.wait_run_end(caller, &card.id, Some(wanted_run), budget)
                    .await
            } else {
                let lines = match self.whole_log(&card.id).await {
                    Ok(lines) => lines,
                    Err(e) => return *e,
                };
                if let Some(finished) = lines.iter().rev().find_map(|l| match &l.event {
                    LogEvent::RunFinished(f) if f.run_id == *wanted_run => Some(f),
                    _ => None,
                }) {
                    SurfaceResult::ok(json!({
                        "released": "completed",
                        "runId": wanted_run,
                        "outcome": finished.outcome,
                        "card": card_json(&self.with_fence(card.clone())),
                    }))
                } else if lines
                    .iter()
                    .any(|l| matches!(&l.event, LogEvent::RunStarted(s) if s.run_id == *wanted_run))
                {
                    SurfaceResult::ok(json!({
                        "released": "unknown",
                        "runId": wanted_run,
                        "card": card_json(&self.with_fence(card.clone())),
                    }))
                } else {
                    return err(
                        ErrorCode::NotFound,
                        "run_not_found",
                        format!("no run {} on thread {}", wanted_run, card.id),
                    );
                }
            }
        } else {
            self.wait_run_end(caller, &card.id, None, args.timeout_ms)
                .await
        };

        if args.until_delegated_work_settled == Some(true) {
            loop {
                let SurfaceResult::Ok { ref mut value, .. } = base_result else {
                    return base_result;
                };
                if value.get("waitTimedOut") == Some(&json!(true))
                    || value.get("released") == Some(&json!("promoted_to_background"))
                {
                    value["delegatedWorkSettled"] = json!(false);
                    return base_result;
                }
                // The caller never waits on its own run (it may be a busy child of the target).
                let busy_child = self.inner.store.cards().into_iter().find(|c| {
                    c.id != caller.thread_id
                        && self.is_owned_child_or_launch(&card.id, c)
                        && self.runtime_of(&c.id).is_some_and(|rt| rt.busy)
                });
                if busy_child.as_ref().is_some_and(|child| !may_follow(child)) {
                    // Never waits on, or names, a thread this caller may not read.
                    value["delegatedWorkSettled"] = json!(false);
                    return base_result;
                }
                let wait_target = if let Some(child) = busy_child {
                    Some(child.id)
                } else if self.runtime_of(&card.id).is_some_and(|rt| rt.busy) {
                    Some(card.id.clone())
                } else {
                    None
                };
                let Some(next_target) = wait_target else {
                    value["delegatedWorkSettled"] = json!(true);
                    return base_result;
                };
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return SurfaceResult::ok(json!({
                        "released": "timeout",
                        "waitTimedOut": true,
                        "delegatedWorkSettled": false,
                        "childThreadId": card.id,
                        "next": "Do not poll: delegated work wakes this thread when it settles.",
                    }));
                }
                base_result = self
                    .wait_run_end(
                        caller,
                        &next_target,
                        None,
                        Some(remaining.as_millis() as u64),
                    )
                    .await;
            }
        }

        base_result
    }

    /// The [McpHost::authorize_thread_interrupt] effect.
    pub(super) async fn mcp_authorize_thread_interrupt(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadInterruptArgs,
    ) -> Result<(), SurfaceError> {
        // A thread on another machine is authorized there, against its launch binding.
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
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
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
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
        if args.stop_cascade {
            let id = &args.thread_id;
            return crate::mcp::remote_dispatch::stop_cascade_here(self, id, args.reason).await;
        }
        let id = args.thread_id.clone();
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
            Ok(outcome) => SurfaceResult::ok(json!({
                "threadId": id,
                "runId": outcome.run_id,
                "status": outcome.status,
                "stopCascade": outcome.stop_cascade,
                "childrenStopped": outcome.children_stopped,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }
}
