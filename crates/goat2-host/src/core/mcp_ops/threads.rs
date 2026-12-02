//! Core MCP `thread.*` lifecycle handlers (`start`, `send`, `read`, `list`, `wait`, `interrupt`, `stop`, `report_result`).

use std::time::Duration;

use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    ChildStarted, EngineConfig, InputSource, ItemId, LogEvent, ParentRef, StartMode, ThreadId,
    ThreadKind,
};
use serde_json::json;

use super::helpers::{card_json, err, internal, mcp_command_key, outcome_json};
use super::threads_selection::{
    THREAD_LIST_DEFAULT_LIMIT, THREAD_LIST_MAX_LIMIT, THREAD_READ_PAGE_MAX_BYTES, ThreadListCursor,
    cap_thread_read_lines, card_matches_statuses, child_selection, child_worktree_strategy,
    paginate_thread_cards, started_json, task_with_role_prefix,
};
use crate::api::{
    Caller, ErrorCode, McpHost, ReportResultArgs, SurfaceError, SurfaceResult, ThreadListArgs,
    ThreadReadArgs, ThreadSendArgs, ThreadStartMcpInput, ThreadStopArgs, ThreadWaitArgs,
};
use crate::core::Host;
use crate::core::actor::{InputAck, Msg, NewInput};
use crate::core::commands::{NewThread, ask, create_thread};
use crate::util::new_id;

impl Host {
    pub(super) async fn op_thread_start(
        &self,
        caller: &Caller,
        args: ThreadStartMcpInput,
    ) -> SurfaceResult {
        if caller.kind == ThreadKind::Worker {
            return err(
                ErrorCode::PermissionDenied,
                "depth_limit",
                "a worker thread cannot start children (depth 1)",
            );
        }
        if crate::bot::registry::bot_of_thread(self, &caller.thread_id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before starting a thread",
            );
        }
        if args.task.trim().is_empty() {
            return err(ErrorCode::InvalidRequest, "invalid_params", "task is empty");
        }
        if args.task.len() > BLOB_THRESHOLD_BYTES {
            return err(
                ErrorCode::InvalidRequest,
                "payload_too_large",
                "task is larger than 64 KB",
            );
        }
        if let Some(continue_from) = args.continue_from.clone() {
            return self.continue_child_round(caller, args, continue_from).await;
        }
        if let Some(machine) = args.machine.as_ref()
            && let Some(peer_host) =
                crate::mcp::remote_dispatch::resolve_target_machine(self, machine)
        {
            let target = args.target.map(|t| crate::api::TaskCreateTarget {
                host: None,
                provider_instance_id: t.provider_instance_id,
                model: t.model,
                options: t.options,
            });
            return crate::mcp::remote_dispatch::task_create(
                self,
                caller,
                crate::api::TaskCreateArgs {
                    task: args.task,
                    title: args.title,
                    cwd: args.cwd,
                    host: Some(peer_host),
                    model: args.model,
                    target,
                    runtime_mode: args.runtime_mode,
                    role: args.role,
                    continue_from: None,
                    isolation: args.isolation,
                    mode: args.mode,
                    timeout_ms: args.timeout_ms,
                    client_request_id: args.client_request_id,
                    machine: args.machine,
                },
            )
            .await;
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        // A key names the child: a retry, also after a host restart, finds the same thread.
        let child_id = args.client_request_id.as_deref().map(|key| {
            ThreadId::new(format!(
                "thr_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "thread.start", key])
            ))
        });
        if let Some(existing) = child_id.as_ref().and_then(|id| self.inner.store.card(id)) {
            // A crash may have stopped an earlier attempt between its steps (child created,
            // workspace bound, parent `child.started`, child's first input). Finish the missing
            // ones before answering, so a retry never reports a start that did not happen.
            let parent_log = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines,
                Err(e) => return *e,
            };
            let recorded = parent_log.iter().any(|l| {
                matches!(&l.event, LogEvent::ChildStarted(c) if c.child_thread_id == existing.id)
            });
            let start_key = format!("mcp:{}:start", existing.id);
            let input = match self.input_with_key(&existing.id, &start_key).await {
                Ok(input) => input,
                Err(e) => return *e,
            };
            let mut completed = Vec::new();
            if args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree)
                && existing.workspace.is_none()
            {
                let parent_card = self.inner.store.card(&caller.thread_id);
                let strategy = child_worktree_strategy(parent_card.as_ref());
                if let Err(e) = crate::worktree::wiring::record_workspace(self, &existing, strategy)
                {
                    return internal(e);
                }
            }
            if !recorded {
                let by_item_id = existing
                    .parent
                    .as_ref()
                    .map(|p| p.by_item_id.clone())
                    .unwrap_or_else(|| ItemId::new(format!("mcp:{}:thread.start", caller.run_id)));
                if let Err(e) = self.append(
                    &caller.thread_id,
                    vec![LogEvent::ChildStarted(ChildStarted {
                        child_thread_id: existing.id.clone(),
                        task: args.task.clone(),
                        by_item_id,
                    })],
                ) {
                    return internal(e);
                }
                completed.push("child.started");
            }
            if input.is_none() {
                let Some(_reservation) = self.reserve_child(&caller.thread_id) else {
                    return SurfaceResult::err(
                        ErrorCode::ResourceExhausted,
                        "child_budget",
                        self.child_budget_message(),
                        true,
                    );
                };
                let first = NewInput {
                    caller_run: None,
                    from: InputSource::System,
                    created_by: Some(goat2_contracts::Actor::Agent),
                    sender_thread_id: Some(caller.thread_id.clone()),
                    creation_source: Some(goat2_contracts::CreationSource::Mcp),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    text: task_with_role_prefix(&args.task, args.role),
                    attachments: Vec::new(),
                    mode: None,
                    client_request_id: start_key,
                };
                if let Err(r) = ask(self, &existing.id, |tx| Msg::Input(first, tx)).await {
                    return internal(r.message);
                }
                completed.push("first input");
            }
            // The child's own engine, as a new start reports it (C5-41 started metadata).
            let started = started_json(&existing, None);
            if args.mode != Some(StartMode::Wait) {
                return SurfaceResult::ok(json!({
                    "started": started,
                    "deduplicated": true,
                    "completedSteps": completed,
                }));
            }
            // A wait-mode retry keeps wait-mode semantics: this run owns the child (Stop
            // cascades to it) and the call waits for its result like the first attempt.
            self.record_wait_mode(&caller.run_id, &existing.id);
            drop(fenced);
            // Clamped like a new start's wait (C5-41).
            let waited = self
                .wait_child(
                    caller,
                    &existing.id,
                    args.timeout_ms.map(|ms| ms.min(60_000)),
                )
                .await;
            return match waited {
                SurfaceResult::Ok { value, meta, .. } => SurfaceResult::Ok {
                    value: json!({
                        "started": started,
                        "deduplicated": true,
                        "completedSteps": completed,
                        "wait": value,
                    }),
                    meta,
                    images: Vec::new(),
                },
                other => other,
            };
        }
        // Held until the child's first input made it busy, so parallel starts cannot pass the cap.
        let Some(parent_card) = self.inner.store.card(&caller.thread_id) else {
            return internal("caller thread missing");
        };
        let selection = match child_selection(self, &parent_card, &args) {
            Ok(selection) => selection,
            Err(e) => return *e,
        };
        // v1 task.create runtimeMode: a child never runs above this thread (an unknown mode on
        // either side counts as above). v1 resolveRuntimeMode, OrchestratorMcpService.ts:409-440.
        if let Some(mode) = &args.runtime_mode
            && crate::bot::routing::exceeds(&parent_card.engine.runtime_mode, mode)
        {
            return err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Child runtime mode {} is broader than parent mode {}.",
                    mode.as_str(),
                    parent_card.engine.runtime_mode.as_str()
                ),
            );
        }
        let Some(reservation) = self.reserve_child(&caller.thread_id) else {
            return SurfaceResult::err(
                ErrorCode::ResourceExhausted,
                "child_budget",
                format!(
                    "this thread already runs {} children; wait for one to finish",
                    self.inner.opts.max_children
                ),
                true,
            );
        };
        let Some(parent) = self.inner.store.card(&caller.thread_id) else {
            return internal("caller thread missing");
        };
        let by_item_id = ItemId::new(format!(
            "mcp:{}:thread.start:{}",
            caller.run_id,
            args.client_request_id
                .clone()
                .unwrap_or_else(|| new_id("call"))
        ));
        let title = args
            .title
            .clone()
            .unwrap_or_else(|| clamp_chars(args.task.lines().next().unwrap_or("Task").trim(), 80));
        let child = match create_thread(
            self,
            child_id,
            NewThread {
                project_id: parent.project_id.clone(),
                kind: ThreadKind::Worker,
                side_chat_of: None,
                title,
                bot_id: parent.bot_id.clone(),
                parent: Some(ParentRef {
                    thread_id: caller.thread_id.clone(),
                    by_item_id: by_item_id.clone(),
                }),
                launched_by: None,
                engine: EngineConfig {
                    provider_instance_id: selection.instance_id.clone(),
                    model_selection: selection,
                    runtime_mode: crate::core::commands::start_runtime_mode(
                        args.runtime_mode.clone(),
                        Some(&parent.engine.runtime_mode),
                    ),
                    cwd: args
                        .cwd
                        .clone()
                        .unwrap_or_else(|| parent.engine.cwd.clone()),
                },
            },
        ) {
            Ok(card) => card,
            Err(e) => return internal(e),
        };
        if args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree) {
            let strategy = child_worktree_strategy(Some(&parent));
            if let Err(e) = crate::worktree::wiring::record_workspace(self, &child, strategy) {
                return internal(e);
            }
        }
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::ChildStarted(ChildStarted {
                child_thread_id: child.id.clone(),
                task: args.task.clone(),
                by_item_id,
            })],
        ) {
            return internal(e);
        }
        if self
            .inner
            .scheduled_tasks
            .is_scheduled_task_origin(self, &caller.thread_id, &caller.run_id)
            .await
            .unwrap_or(false)
        {
            self.inner
                .scheduled_tasks
                .mark_scheduled_descendant(child.id.clone());
        }
        let wait = args.mode == Some(StartMode::Wait);
        // Register the waiter before the child can finish; the run owns this child as a
        // wait-mode child until it ends, even if the wait times out.
        let rx = wait.then(|| {
            self.record_wait_mode(&caller.run_id, &child.id);
            self.add_waiter(&child.id, caller.run_id.clone())
        });
        let input = NewInput {
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(caller.thread_id.clone()),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: task_with_role_prefix(&args.task, args.role),
            attachments: Vec::new(),
            mode: None,
            client_request_id: format!("mcp:{}:start", child.id),
        };
        if crate::bot::registry::bot_of_thread(self, &child.id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before sending messages",
            );
        }
        if let Err(r) = ask(self, &child.id, |tx| Msg::Input(input, tx)).await {
            return internal(r.message);
        }
        drop(reservation);
        drop(fenced);
        let started = started_json(
            &child,
            Some(if wait {
                StartMode::Wait
            } else {
                StartMode::Async
            }),
        );
        let Some(rx) = rx else {
            return SurfaceResult::ok(json!({
                "started": started,
                "next": "The child's result wakes this thread when it finishes; do not poll.",
            }));
        };
        let max = self.inner.opts.max_wait;
        // C5-41: a wait above 60000 ms is clamped, never refused.
        let timeout = args
            .timeout_ms
            .map_or(max, |ms| Duration::from_millis(ms.min(60_000)).min(max));
        let parked = self.park_caller(caller);
        let waited = tokio::time::timeout(timeout, rx).await;
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if waited.is_err() {
            self.prune_waiters(&child.id);
        }
        match waited {
            Ok(Ok(outcome)) => SurfaceResult::ok(
                json!({ "started": started, "released": "completed", "result": outcome_json(&outcome) }),
            ),
            Ok(Err(_)) => SurfaceResult::ok(json!({ "started": started, "released": "cancelled" })),
            Err(_) => SurfaceResult::ok(
                json!({ "started": started, "released": "timeout", "waitTimedOut": true }),
            ),
        }
    }

    pub(super) async fn op_thread_send(
        &self,
        caller: &Caller,
        args: ThreadSendArgs,
    ) -> SurfaceResult {
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return crate::mcp::remote_dispatch::thread_send_remote(self, caller, &peer_host, args)
                .await;
        }
        let child = match self.own_child_or_launch(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if crate::bot::registry::bot_of_thread(self, &child.id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before sending messages",
            );
        }
        if args.text.len() > BLOB_THRESHOLD_BYTES {
            return err(
                ErrorCode::InvalidRequest,
                "payload_too_large",
                "text is larger than 64 KB",
            );
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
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
            return SurfaceResult::ok(json!({
                "threadId": child.id,
                "inputId": input_id,
                "messageId": input_id,
                "deduplicated": true,
            }));
        }
        let child_busy = self.runtime_of(&child.id).is_some_and(|rt| rt.busy);
        let _reservation = if child_busy {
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
        if self
            .inner
            .scheduled_tasks
            .is_scheduled_task_origin(self, &caller.thread_id, &caller.run_id)
            .await
            .unwrap_or(false)
        {
            self.inner
                .scheduled_tasks
                .mark_scheduled_descendant(child.id.clone());
        }
        let input = NewInput {
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(caller.thread_id.clone()),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: args.text,
            attachments: Vec::new(),
            mode: args.mode,
            client_request_id: key
                .unwrap_or_else(|| format!("mcp:{}:send:{}", caller.thread_id, new_id("call"))),
        };
        match ask(self, &child.id, |tx| Msg::Input(input, tx)).await {
            Ok(InputAck { input_id, run_id }) => SurfaceResult::ok(json!({
                "threadId": child.id,
                "inputId": input_id,
                "messageId": input_id,
                "steeredInto": run_id,
                "runId": run_id,
            })),
            Err(r) => err(ErrorCode::Conflict, "thread_not_sendable", r.message),
        }
    }

    pub(super) async fn op_thread_read(
        &self,
        caller: &Caller,
        args: ThreadReadArgs,
    ) -> SurfaceResult {
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return crate::mcp::remote_dispatch::thread_read_remote(self, caller, &peer_host, args)
                .await;
        }
        let card = if args.thread_id == caller.thread_id {
            match self.inner.store.card(&caller.thread_id) {
                Some(c) => c,
                None => {
                    return err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        format!("no thread {}", args.thread_id),
                    );
                }
            }
        } else {
            match self.own_child_or_launch(caller, &args.thread_id) {
                Ok(c) => c,
                Err(e) => return *e,
            }
        };
        let limit = args.limit.or(args.tail).unwrap_or(20).clamp(1, 100) as usize;
        let before = args.before.unwrap_or(u64::MAX);
        let after_position = args.after_position;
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
                let (lines, trimmed_by_bytes) =
                    cap_thread_read_lines(lines, THREAD_READ_PAGE_MAX_BYTES);
                let has_more = store_has_more || trimmed_by_bytes;
                let next_before = lines.first().map(|l| l.seq);
                let card_val = card_json(&self.with_fence(card));
                SurfaceResult::ok(json!({
                    "card": card_val,
                    "thread": card_val,
                    "lines": lines,
                    "hasMore": has_more,
                    "nextBefore": if has_more { next_before } else { None },
                }))
            }
            Ok(Err(e)) => internal(e),
            Err(e) => internal(e),
        }
    }

    pub(super) async fn op_thread_list(
        &self,
        caller: &Caller,
        args: ThreadListArgs,
    ) -> SurfaceResult {
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return err(
                ErrorCode::Unavailable,
                "not_supported",
                format!("Remote thread.list on host '{peer_host}' is not available yet"),
            );
        }
        let include_finished = args.include_finished.unwrap_or(true);
        let limit = args
            .limit
            .unwrap_or(THREAD_LIST_DEFAULT_LIMIT)
            .clamp(1, THREAD_LIST_MAX_LIMIT) as usize;
        let after = match args.cursor.as_deref() {
            Some(raw) => match serde_json::from_str::<ThreadListCursor>(raw) {
                Ok(cursor) if !cursor.id.is_empty() => Some(cursor),
                _ => {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "Invalid cursor",
                    );
                }
            },
            None => None,
        };
        let workspace_scope = args.project_id.is_some()
            || args.all_projects == Some(true)
            || args.title_contains.is_some()
            || args.statuses.is_some()
            || args.settled.is_some()
            || args.snoozed.is_some()
            || args.include_subagents.is_some();
        let all_owned: Vec<_> = self
            .inner
            .store
            .cards()
            .into_iter()
            .filter(|c| self.is_owned_child_or_launch(&caller.thread_id, c))
            .collect();
        let running = all_owned
            .iter()
            .filter(|c| self.runtime_of(&c.id).is_some_and(|rt| rt.busy))
            .count();
        let matching: Vec<_> = if workspace_scope {
            let caller_project = if args.all_projects != Some(true) && args.project_id.is_none() {
                self.inner
                    .store
                    .card(&caller.thread_id)
                    .and_then(|c| c.project_id)
            } else {
                None
            };
            let target_project = if args.all_projects == Some(true) {
                None
            } else {
                args.project_id.as_ref().or(caller_project.as_ref())
            };
            let title_needle = args.title_contains.as_deref().map(str::to_lowercase);
            let status_filters: Option<Vec<String>> = args.statuses.as_ref().and_then(|list| {
                let norm: Vec<String> = list
                    .iter()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                (!norm.is_empty()).then_some(norm)
            });
            let include_subagents = args.include_subagents == Some(true);
            self.inner
                .store
                .cards()
                .into_iter()
                .filter(|c| target_project.is_none_or(|pid| c.project_id.as_ref() == Some(pid)))
                .filter(|c| include_subagents || c.kind != ThreadKind::Worker)
                .filter(|c| {
                    title_needle
                        .as_deref()
                        .is_none_or(|needle| c.title.to_lowercase().contains(needle))
                })
                .filter(|c| {
                    args.settled
                        .is_none_or(|want| c.settled_at.is_some() == want)
                })
                .filter(|c| {
                    args.snoozed
                        .is_none_or(|want| c.snoozed_until.is_some() == want)
                })
                .filter(|c| {
                    let busy = self.runtime_of(&c.id).is_some_and(|rt| rt.busy);
                    if !include_finished && !busy {
                        return false;
                    }
                    status_filters
                        .as_deref()
                        .is_none_or(|wanted| card_matches_statuses(c, busy, wanted))
                })
                .collect()
        } else {
            all_owned
                .into_iter()
                .filter(|c| include_finished || self.runtime_of(&c.id).is_some_and(|rt| rt.busy))
                .collect()
        };
        let (page, truncated, next_cursor) = paginate_thread_cards(matching, limit, after.as_ref());
        let items: Vec<_> = page
            .into_iter()
            .map(|c| card_json(&self.with_fence(c)))
            .collect();
        SurfaceResult::ok(json!({
            "children": items,
            "threads": items,
            "running": running,
            "truncated": truncated,
            "nextCursor": next_cursor,
        }))
    }

    pub(super) async fn op_thread_wait(
        &self,
        caller: &Caller,
        args: ThreadWaitArgs,
    ) -> SurfaceResult {
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return err(
                ErrorCode::Unavailable,
                "not_supported",
                format!("Remote thread.wait on host '{peer_host}' is not available yet"),
            );
        }
        let card = match self.own_child_or_launch(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        self.wait_child(caller, &card.id, args.timeout_ms).await
    }

    pub(super) async fn op_authorize_thread_interrupt(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadInterruptArgs,
    ) -> Result<(), SurfaceError> {
        self.own_child_or_launch(caller, &args.thread_id)
            .map(|_| ())
            .map_err(|result| match *result {
                SurfaceResult::Error { error } => error,
                _ => unreachable!("ownership checks only return errors"),
            })
    }

    pub(super) async fn op_thread_interrupt(
        &self,
        caller: &Caller,
        args: crate::api::ThreadInterruptArgs,
    ) -> SurfaceResult {
        if let Err(error) = self.authorize_thread_interrupt(caller, &args).await {
            return error.into();
        }
        if args.stop_cascade {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "stopCascade is not available yet",
            );
        }
        // Held across the interrupt as thread_stop holds it across Msg::Stop: a call whose run
        // has ended (or was fenced by a person's Stop) interrupts nothing (lane E P2).
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(e) = self.own_child_or_launch(caller, &args.thread_id) {
            return *e;
        }
        let id = args.thread_id.clone();
        let input = crate::api::InterruptArgs {
            thread_id: args.thread_id,
            run_id: Some(args.run_id),
            reason: args.reason,
            stopped_by: None,
            stop_cascade: false,
            client_request_id: Some(mcp_command_key(
                caller,
                "thread.interrupt",
                &args.client_request_id,
            )),
        };
        match self.interrupt_thread(input, false).await {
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

    pub(super) async fn op_thread_stop(
        &self,
        caller: &Caller,
        args: ThreadStopArgs,
    ) -> SurfaceResult {
        let card = match self.own_child_or_launch(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        match ask(self, &card.id, |tx| Msg::Stop {
            hold: false,
            reply: Some(tx),
        })
        .await
        {
            Ok(run) => SurfaceResult::ok(json!({ "threadId": card.id, "stoppedRunId": run })),
            Err(r) => internal(r.message),
        }
    }

    pub(super) async fn op_report_result(
        &self,
        caller: &Caller,
        args: ReportResultArgs,
    ) -> SurfaceResult {
        if caller.kind != ThreadKind::Worker {
            return err(
                ErrorCode::FailedPrecondition,
                "not_a_worker",
                "only a worker thread reports a result to its parent",
            );
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let summary = goat2_contracts::text::clamp_bytes(
            &args.summary,
            goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES,
        );
        self.runtime_update(&caller.thread_id, |rt| {
            rt.report = Some((args.outcome, summary))
        });
        SurfaceResult::ok(
            json!({ "recorded": true, "next": "The parent receives it when this run ends." }),
        )
    }
}
