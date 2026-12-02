//! Review continuation (`continueFrom`) handler for `thread.start`.

use std::time::Duration;

use goat2_contracts::{ChildStarted, InputSource, ItemId, LogEvent, StartMode, ThreadId};
use serde_json::json;

use super::helpers::{err, internal, outcome_json};
use super::threads_selection::{child_selection, started_json};
use crate::api::{Caller, ErrorCode, SurfaceResult, ThreadStartMcpInput};
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};
use crate::core::commands::ask;
use crate::util::new_id;

impl Host {
    pub(super) async fn continue_child_round(
        &self,
        caller: &Caller,
        args: ThreadStartMcpInput,
        continue_from: goat2_contracts::ProjectText,
    ) -> SurfaceResult {
        use goat2_contracts::{ThreadEnvMode, ThreadStartMcpIsolation, ThreadStartMcpRole};
        if args.role != Some(ThreadStartMcpRole::Review) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom requires role='review'",
            );
        }
        if args.task.trim_start().starts_with('/') {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom does not accept slash-command prompts",
            );
        }
        let target_id = ThreadId::new(continue_from.as_str());
        let child = match self.own_child(caller, &target_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if child.archived_at.is_some() {
            return err(
                ErrorCode::FailedPrecondition,
                "thread_archived",
                "cannot continue an archived child thread",
            );
        }
        if self.with_fence(child.clone()).fenced.is_some() {
            return err(
                ErrorCode::FailedPrecondition,
                "thread_fenced",
                "cannot continue a fenced child thread",
            );
        }
        if args
            .machine
            .as_ref()
            .and_then(|m| crate::mcp::remote_dispatch::resolve_target_machine(self, m))
            .is_some()
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot target a remote machine",
            );
        }
        if args.model.is_some() || args.target.is_some() {
            let resolved = match child_selection(self, &child, &args) {
                Ok(sel) => sel,
                Err(e) => return *e,
            };
            if resolved.instance_id != child.engine.model_selection.instance_id {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "continueFrom cannot change the child's provider",
                );
            }
            if resolved.model != child.engine.model_selection.model {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "continueFrom cannot change the child's model",
                );
            }
        }
        let child_isolation = if child
            .workspace
            .as_ref()
            .is_some_and(|w| w.mode == ThreadEnvMode::Worktree)
        {
            ThreadStartMcpIsolation::Worktree
        } else {
            ThreadStartMcpIsolation::Shared
        };
        if let Some(isolation) = args.isolation
            && isolation != child_isolation
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot change the child's isolation",
            );
        }
        if let Some(mode) = &args.runtime_mode
            && mode != &child.engine.runtime_mode
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot change the child's runtimeMode",
            );
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let review_round = json!({
            "continuedFrom": continue_from.as_str(),
            "conversation": "continued",
        });
        let continue_key = args
            .client_request_id
            .as_deref()
            .map(|k| format!("mcp:{}:continue:{}:{k}", caller.thread_id, child.id));
        let by_item_id = ItemId::new(format!(
            "mcp:{}:thread.continue:{}:{}",
            caller.run_id,
            child.id,
            args.client_request_id
                .clone()
                .unwrap_or_else(|| new_id("call"))
        ));
        if let Some(key) = &continue_key {
            let found = match self.input_with_key(&child.id, key).await {
                Ok(found) => found,
                Err(e) => return *e,
            };
            if found.is_some() {
                let started = started_json(&child, None);
                if args.mode != Some(StartMode::Wait) {
                    return SurfaceResult::ok(json!({
                        "started": started,
                        "reviewRound": review_round,
                        "deduplicated": true,
                        "completedSteps": [],
                    }));
                }
                self.record_wait_mode(&caller.run_id, &child.id);
                drop(fenced);
                let waited = self
                    .wait_child(caller, &child.id, args.timeout_ms.map(|ms| ms.min(60_000)))
                    .await;
                return match waited {
                    SurfaceResult::Ok { value, meta, .. } => SurfaceResult::Ok {
                        value: json!({
                            "started": started,
                            "reviewRound": review_round,
                            "deduplicated": true,
                            "completedSteps": [],
                            "wait": value,
                        }),
                        meta,
                        images: Vec::new(),
                    },
                    other => other,
                };
            }
        }
        if self.runtime_of(&child.id).is_some_and(|rt| rt.busy) {
            return err(
                ErrorCode::Conflict,
                "thread_busy",
                "cannot continue a child thread that is still running",
            );
        }
        let Some(reservation) = self.reserve_child(&caller.thread_id) else {
            return SurfaceResult::err(
                ErrorCode::ResourceExhausted,
                "child_budget",
                self.child_budget_message(),
                true,
            );
        };
        // Record the new review round on the parent log before starting the child input so the
        // parent timeline reflects every round (v1 delegated_task.review-continue).
        let already_recorded = if args.client_request_id.is_some() {
            match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines.iter().any(
                    |l| matches!(&l.event, LogEvent::ChildStarted(c) if c.by_item_id == by_item_id),
                ),
                Err(e) => return *e,
            }
        } else {
            false
        };
        if !already_recorded
            && let Err(e) = self.append(
                &caller.thread_id,
                vec![LogEvent::ChildStarted(ChildStarted {
                    child_thread_id: child.id.clone(),
                    task: args.task.clone(),
                    by_item_id,
                })],
            )
        {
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
            text: args.task,
            attachments: Vec::new(),
            mode: None,
            client_request_id: continue_key.unwrap_or_else(|| {
                format!(
                    "mcp:{}:continue:{}:{}",
                    caller.thread_id,
                    child.id,
                    new_id("call")
                )
            }),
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
                "reviewRound": review_round,
                "next": "The child's result wakes this thread when it finishes; do not poll.",
            }));
        };
        let max = self.inner.opts.max_wait;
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
            Ok(Ok(outcome)) => SurfaceResult::ok(json!({
                "started": started,
                "reviewRound": review_round,
                "released": "completed",
                "result": outcome_json(&outcome),
            })),
            Ok(Err(_)) => SurfaceResult::ok(json!({
                "started": started,
                "reviewRound": review_round,
                "released": "cancelled",
            })),
            Err(_) => SurfaceResult::ok(json!({
                "started": started,
                "reviewRound": review_round,
                "released": "timeout",
                "waitTimedOut": true,
            })),
        }
    }
}
