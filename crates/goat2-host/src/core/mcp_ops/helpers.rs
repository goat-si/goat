//! Shared helpers and `Host` support methods for `core::mcp_ops`.

use std::time::Duration;

use goat2_contracts::{LogEvent, RequestId, RequestOutcome, ThreadCard, ThreadId, ThreadKind};
use serde_json::json;

use crate::api::{Caller, ErrorCode, McpGrant, SurfaceError, SurfaceResult};
use crate::core::{ChildOutcome, Host};

pub(super) fn mcp_command_key(caller: &Caller, path: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(
        serde_json::to_vec(&(caller.thread_id.as_str(), path, id)).expect("serializable key"),
    );
    format!(
        "mcp-{}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Closes a newly-opened waiting secret card if the `handoff.create` future is dropped before it
/// settles (v1 `SecretRequestTool.ts:194-199` `closeCard` on exit).
pub(super) struct CloseSecretOnDrop<'a> {
    pub(super) host: &'a Host,
    pub(super) thread_id: &'a ThreadId,
    pub(super) request_id: &'a RequestId,
    pub(super) armed: bool,
}

impl Drop for CloseSecretOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            crate::core::secret_ledger::close_secret_request_if_open(
                self.host,
                self.thread_id,
                self.request_id,
                RequestOutcome::Cancel,
            );
        }
    }
}

pub(super) fn command_surface(reply: crate::api::CommandReply) -> SurfaceResult {
    match reply {
        Ok(value) => SurfaceResult::ok(value),
        Err(error) => SurfaceError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        }
        .into(),
    }
}

pub(super) fn err(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, false)
}

pub(super) fn internal(e: impl std::fmt::Display) -> SurfaceResult {
    err(ErrorCode::Internal, "internal", e.to_string())
}

pub(super) fn authorize_project_creator(caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "bots_only",
            "Only bots can create projects",
            false,
        )))
    }
}

pub(super) fn authorize_project_updater(caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Only bots can update projects",
            false,
        )))
    }
}

pub(super) fn outcome_json(o: &ChildOutcome) -> serde_json::Value {
    json!({
        "childThreadId": o.child_thread_id,
        "childRunId": o.child_run_id,
        "status": o.status,
        "summary": o.summary,
        "cursor": o.cursor,
    })
}

/// The thread an attachment call acts on: always the caller's own (an absent `threadId` or the
/// caller's). Any other thread, a child included, is not_available: moving an upload between
/// threads would take two thread locks, which the upload lock order forbids (lane E).
pub(super) fn attachment_target(
    host: &Host,
    caller: &Caller,
    thread: Option<&ThreadId>,
) -> Result<ThreadId, Box<SurfaceError>> {
    if thread.is_some_and(|t| t != &caller.thread_id) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::Unavailable,
            "not_available",
            "Attachments can be sent only to the calling thread; other threads are not available yet",
            false,
        )));
    }
    if host.inner.store.card(&caller.thread_id).is_none() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        )));
    }
    Ok(caller.thread_id.clone())
}

/// A child as its parent reads it. `fenced` (C5-3, only when set): the host stopped writing the
/// thread after a failed log write; its run and requests are gone until the host restarts, whatever
/// the last written status says. Pass the card through [Host::with_fence].
pub(super) fn card_json(card: &ThreadCard) -> serde_json::Value {
    let mut value = json!({
        "threadId": card.id,
        "title": card.title,
        "status": card.status,
        "lastExcerpt": card.latest_answer_excerpt,
        "needsYou": card.needs_you,
        "updatedAt": card.updated_at,
        "link": format!("[{}](goat-thread://v1/{})", card.title, card.id),
    });
    if let Some(fenced) = &card.fenced {
        value["fenced"] = json!(fenced);
    }
    value
}

pub(super) fn authorize_worktree_preview(
    _: &Caller,
    args: &crate::api::WorktreeCleanupArgs,
) -> Result<(), Box<SurfaceError>> {
    if args.dry_run {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::Unavailable,
            "not_available",
            "Worktree removal is not available yet",
            false,
        )))
    }
}

pub(super) fn inventory_error(error: crate::worktree::inventory::InventoryError) -> SurfaceResult {
    use crate::worktree::inventory::InventoryError;
    match error {
        InventoryError::InvalidRequest(message) => {
            err(ErrorCode::InvalidRequest, "invalid_request", message)
        }
        InventoryError::Unavailable(message) => {
            err(ErrorCode::Unavailable, "projects_unavailable", message)
        }
    }
}

/// The MCP answer for a path the agent check refused: a missing entry is not_found; a path that
/// escapes the workspace, enters Git metadata or cannot be resolved safely is refused.
pub(super) fn agent_path_refusal(e: crate::mcp::workspace_path::AgentPathError) -> SurfaceResult {
    match e {
        crate::mcp::workspace_path::AgentPathError::Io(io)
            if io.kind() == std::io::ErrorKind::NotFound =>
        {
            err(ErrorCode::NotFound, "not_found", "Path not found")
        }
        _ => err(
            ErrorCode::PermissionDenied,
            "invalid_workspace_path",
            "The workspace path could not be read safely",
        ),
    }
}

/// The host data folder guard for agent workspace calls; an unresolvable data folder refuses.
pub(super) fn private_data(
    data_dir: &std::path::Path,
) -> Result<crate::mcp::workspace_path::PrivateData, Box<SurfaceResult>> {
    crate::mcp::workspace_path::PrivateData::new(data_dir).map_err(|_| {
        Box::new(err(
            ErrorCode::Internal,
            "operation_failed",
            "The host data folder could not be resolved",
        ))
    })
}

pub(super) fn private_data_refusal() -> SurfaceResult {
    err(
        ErrorCode::PermissionDenied,
        "workspace_path_outside_root",
        "Private host data",
    )
}

/// Every string anywhere in a JSON value (keys excluded).
pub(super) fn collect_strings<'a>(
    value: &'a serde_json::Value,
    out: &mut std::collections::BTreeSet<&'a str>,
) {
    match value {
        serde_json::Value::String(text) => {
            out.insert(text);
        }
        serde_json::Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        serde_json::Value::Object(map) => map.values().for_each(|item| collect_strings(item, out)),
        _ => {}
    }
}

impl Host {
    /// Writes commit only while the caller's run is still the thread's active run (the MCP
    /// layer checks the caller once at admission; this fences a call that outlived its run).
    pub(crate) async fn fence(
        &self,
        caller: &Caller,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, Box<SurfaceResult>> {
        // Held through the commit: the actor ends the run under the same lock.
        let guard = self.fence_lock(&caller.thread_id).lock_owned().await;
        let active = self
            .runtime_of(&caller.thread_id)
            .and_then(|rt| rt.active_run);
        if active.as_ref() != Some(&caller.run_id) {
            return Err(Box::new(err(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "the calling run has ended, so nothing was written",
            )));
        }
        Ok(guard)
    }

    pub(super) fn authorize_worktree_remover(
        &self,
        caller: &Caller,
    ) -> Result<(), Box<SurfaceError>> {
        let card = self.inner.store.card(&caller.thread_id).ok_or_else(|| {
            Box::new(SurfaceError::new(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
                false,
            ))
        })?;
        if !matches!(
            card.engine.runtime_mode,
            goat2_contracts::RuntimeMode::FullAccess
        ) {
            return Err(Box::new(SurfaceError::new(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "Worktree removal requires full-access runtime mode",
                false,
            )));
        }
        Ok(())
    }

    /// Lend the caller run's slot while it waits on a child or person approval (see sched::RunSlot::park).
    pub(crate) fn park_caller(&self, caller: &Caller) -> Option<crate::core::sched::Parked> {
        let rt = self.runtime_of(&caller.thread_id)?;
        if rt.active_run.as_ref() != Some(&caller.run_id) {
            return None;
        }
        rt.run_slot.map(|slot| slot.park())
    }

    /// The whole log of a thread (keyed retries only; runs in spawn_blocking). A read failure
    /// is an error: a keyed write must not run when it cannot tell whether it already ran.
    pub(super) async fn whole_log(
        &self,
        thread: &ThreadId,
    ) -> Result<Vec<goat2_contracts::LogLine>, Box<SurfaceResult>> {
        let store = self.inner.store.clone();
        let thread = thread.clone();
        let read = tokio::task::spawn_blocking(move || store.read_after(&thread, 0)).await;
        let failure = match read {
            Ok(Ok(lines)) => return Ok(lines),
            Ok(Err(e)) => e.to_string(),
            Err(e) => e.to_string(),
        };
        Err(Box::new(SurfaceResult::err(
            ErrorCode::Unavailable,
            "log_unreadable",
            format!(
                "cannot read the thread log to check the key, so nothing was written: {failure}"
            ),
            true,
        )))
    }

    /// An earlier input to `thread` with this clientRequestId, from its whole log.
    pub(super) async fn input_with_key(
        &self,
        thread: &ThreadId,
        key: &str,
    ) -> Result<Option<goat2_contracts::InputId>, Box<SurfaceResult>> {
        Ok(self
            .whole_log(thread)
            .await?
            .into_iter()
            .find_map(|l| match l.event {
                LogEvent::InputAccepted(i) if i.client_request_id == key => Some(i.input_id),
                _ => None,
            }))
    }

    pub(super) fn is_caller_run_active(&self, caller: &Caller) -> bool {
        self.runtime_of(&caller.thread_id)
            .and_then(|rt| {
                (!rt.stopping && rt.fenced.is_none())
                    .then_some(rt.active_run)
                    .flatten()
            })
            .as_ref()
            == Some(&caller.run_id)
    }

    /// The caller's own child, or a refusal.
    /// card.parent is immutable; a future reparent must hold the old parent's fence lock.
    pub(super) fn own_child(
        &self,
        caller: &Caller,
        child: &ThreadId,
    ) -> Result<ThreadCard, Box<SurfaceResult>> {
        let card = self.inner.store.card(child).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                format!("no thread {child}"),
            ))
        })?;
        if card.parent.as_ref().map(|p| &p.thread_id) != Some(&caller.thread_id) {
            return Err(Box::new(err(
                ErrorCode::PermissionDenied,
                "not_your_child",
                "a thread may only act on its own children",
            )));
        }
        Ok(card)
    }

    pub(super) fn is_owned_child_or_launch(
        &self,
        caller_thread_id: &ThreadId,
        card: &ThreadCard,
    ) -> bool {
        let is_child = card.parent.as_ref().map(|p| &p.thread_id) == Some(caller_thread_id);
        let is_local_launch = self
            .inner
            .remote_dispatch
            .is_local_launch_of(caller_thread_id, &card.id);
        let is_launched_by = card.launched_by.as_ref().is_some_and(|l| {
            l.environment_id.is_none() && l.thread_id.as_str() == caller_thread_id.as_str()
        });
        is_child || is_local_launch || is_launched_by
    }

    pub(crate) fn own_child_or_launch(
        &self,
        caller: &Caller,
        target: &ThreadId,
    ) -> Result<ThreadCard, Box<SurfaceResult>> {
        let card = self.inner.store.card(target).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                format!("no thread {target}"),
            ))
        })?;
        if !self.is_owned_child_or_launch(&caller.thread_id, &card) {
            return Err(Box::new(err(
                ErrorCode::PermissionDenied,
                "not_your_child",
                "a thread may only act on its own children",
            )));
        }
        Ok(card)
    }

    pub(super) fn mcp_fork_target(
        &self,
        caller: &Caller,
        id: Option<&ThreadId>,
    ) -> Result<(), Box<SurfaceError>> {
        if let Some(id) = id
            && id != &caller.thread_id
        {
            self.own_child(caller, id).map_err(|result| match *result {
                SurfaceResult::Error { error } => Box::new(error),
                _ => unreachable!("ownership checks only return errors"),
            })?;
        }
        Ok(())
    }

    pub(super) fn organize_target(
        &self,
        caller: &Caller,
        args: &goat2_contracts::ThreadOrganizeInput,
    ) -> Result<(ThreadId, bool), Box<SurfaceResult>> {
        use goat2_contracts::ThreadOrganizeInput as In;
        let target = match args {
            In::Pin { thread_id, .. }
            | In::Unpin { thread_id, .. }
            | In::Snooze { thread_id, .. }
            | In::Unsnooze { thread_id, .. }
            | In::Settle { thread_id, .. }
            | In::Unsettle { thread_id, .. }
            | In::Archive { thread_id, .. }
            | In::Unarchive { thread_id, .. }
            | In::MarkUnread { thread_id, .. } => thread_id.as_ref(),
        };
        match target {
            None => Ok((caller.thread_id.clone(), true)),
            Some(id) if *id == caller.thread_id => Ok((id.clone(), true)),
            Some(id) => self.own_child(caller, id).map(|card| (card.id, false)),
        }
    }

    pub(super) async fn wait_child(
        &self,
        caller: &Caller,
        child: &ThreadId,
        timeout_ms: Option<u64>,
    ) -> SurfaceResult {
        let max = self.inner.opts.max_wait;
        let timeout = timeout_ms.map_or(max, |ms| Duration::from_millis(ms).min(max));
        // Register first, then check: a child finishing in between cannot be missed.
        let rx = self.add_waiter(child, caller.run_id.clone());
        if !self.runtime_of(child).is_some_and(|rt| rt.busy) {
            drop(rx);
            self.prune_waiters(child);
            let card = self.inner.store.card(child);
            return SurfaceResult::ok(
                json!({ "released": "idle", "card": card.as_ref().map(card_json) }),
            );
        }
        let parked = self.park_caller(caller);
        let waited = tokio::time::timeout(timeout, rx).await;
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if waited.is_err() {
            self.prune_waiters(child);
        }
        match waited {
            Ok(Ok(outcome)) => SurfaceResult::ok(
                json!({ "released": "completed", "result": outcome_json(&outcome) }),
            ),
            Ok(Err(_)) => {
                SurfaceResult::ok(json!({ "released": "cancelled", "childThreadId": child }))
            }
            Err(_) => SurfaceResult::ok(json!({
                "released": "timeout",
                "waitTimedOut": true,
                "childThreadId": child,
                "next": "Do not poll: the child's result wakes this thread when it finishes.",
            })),
        }
    }

    pub(super) fn op_grant(&self, token: &str) -> Option<McpGrant> {
        let tokens = self.inner.tokens.lock().expect("tokens");
        // Scan all registered tokens without short-circuiting so map position does not leak via timing.
        let mut matched: Option<McpGrant> = None;
        for (expected, grant) in tokens.iter() {
            if crate::util::token_eq(token, expected) {
                matched = Some(grant.clone());
            }
        }
        matched
    }

    pub(super) async fn op_caller(&self, grant: &McpGrant) -> Result<Caller, SurfaceError> {
        if grant.host_generation != self.inner.opts.host_generation {
            return Err(SurfaceError::new(
                ErrorCode::Unauthenticated,
                "stale_host_generation",
                "token from an older host start",
                false,
            ));
        }
        let stale = || {
            SurfaceError::new(
                ErrorCode::Unauthenticated,
                "stale_process_generation",
                "token from an older engine process of this thread",
                false,
            )
        };
        let mut rt = self.runtime_of(&grant.thread_id).unwrap_or_default();
        if rt.process_generation != grant.process_generation || !rt.session_alive {
            return Err(stale());
        }
        // A start in flight on an engine that reports TurnStarted: the call may have raced
        // ahead of the event, so it waits (bounded) for the turn to be bound or refused.
        if rt.active_run.is_none() && rt.start_gate.is_some() {
            self.await_start_gate(&grant.thread_id, grant.process_generation)
                .await;
            rt = self.runtime_of(&grant.thread_id).unwrap_or_default();
            if rt.process_generation != grant.process_generation || !rt.session_alive {
                return Err(stale());
            }
        }
        let Some(run_id) = rt.active_run else {
            return Err(SurfaceError::new(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "no run is active in this thread, so nothing was written",
                false,
            ));
        };
        Ok(Caller {
            thread_id: grant.thread_id.clone(),
            run_id,
            process_generation: grant.process_generation,
            kind: rt.kind.unwrap_or(ThreadKind::User),
        })
    }
}
