//! Host methods for replies, fork, organize and resend targets and outside client organize.

use super::*;

impl Host {
    /// `thread.send {waitForReply}`: the send's result plus `reply` for its own input, or
    /// `replyUnavailable` saying why there is none. The send stands whatever the wait does.
    pub(super) async fn attach_reply(
        &self,
        caller: &Caller,
        host: Option<String>,
        timeout_ms: Option<u64>,
        mut sent: SurfaceResult,
    ) -> SurfaceResult {
        let SurfaceResult::Ok { value, .. } = &mut sent else {
            return sent;
        };
        let thread_id = value["threadId"].as_str().map(ThreadId::new);
        let input_id = value["inputId"].as_str().map(goat2_contracts::InputId::new);
        let baseline = value["baselineSeq"].as_u64();
        let (Some(thread_id), Some(input_id), Some(baseline)) = (thread_id, input_id, baseline)
        else {
            let why = match value["baselineUnavailable"].as_str() {
                Some(reason) => format!(
                    "The message was sent, but its log position could not be read ({reason}), so there is no reply wait: read the thread with thread.read."
                ),
                None => "The machine that took the message did not return baselineSeq (it runs an older GOAT 2), so there is no reply wait: read the thread with thread.read.".to_owned(),
            };
            value["reply"] = serde_json::Value::Null;
            value["replyUnavailable"] = json!(why);
            return sent;
        };
        let wait = ThreadWaitArgs {
            thread_id,
            timeout_ms,
            host,
            run_id: None,
            until_delegated_work_settled: None,
            after_seq: Some(baseline),
            input_id: Some(input_id),
            return_reply: Some(true),
        };
        match self.thread_wait_reply(caller, wait).await {
            SurfaceResult::Ok { value: reply, .. } => value["reply"] = reply,
            SurfaceResult::Error { error } => {
                value["reply"] = serde_json::Value::Null;
                value["replyUnavailable"] = json!(error.message);
            }
            SurfaceResult::NeedsHuman { .. } => {
                value["reply"] = serde_json::Value::Null;
                value["replyUnavailable"] =
                    json!("The reply wait needs a person first: read the thread with thread.read.");
            }
        }
        sent
    }

    pub(super) fn mcp_fork_target(
        &self,
        caller: &Caller,
        id: Option<&ThreadId>,
    ) -> Result<(), Box<SurfaceError>> {
        if let Some(id) = id
            && id != &caller.thread_id
        {
            self.own_child(caller, id)
                .map_err(|r| Box::new(refusal(r)))?;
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
        if let Some(client) = outside_client_for_caller(caller) {
            let Some(id) = target else {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "target_required",
                    "Pass threadId: this MCP client is not running inside a GOAT thread.",
                )));
            };
            let card = self.readable_local_thread(id)?;
            if client.runtime_mode_ceiling().is_none_or(|ceiling| {
                crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode)
            }) {
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Thread {} runs in {} mode, above this client token's {} mode.",
                        card.id,
                        card.engine.runtime_mode.as_str(),
                        client.mode.as_str()
                    ),
                    false,
                )));
            }
            return Ok((card.id, false));
        }
        match target {
            None => Ok((caller.thread_id.clone(), true)),
            Some(id) if *id == caller.thread_id => Ok((id.clone(), true)),
            // Its children and the threads it launched here (thread.launch), as for
            // thread.interrupt: a coordinator archives the lanes it launched.
            Some(id) => self
                .own_child_or_launch(caller, id)
                .map(|card| (card.id, false)),
        }
    }

    /// The thread a local `thread.resend` answers and the runtime mode it runs under: for an
    /// outside MCP client its token's ceiling; for a thread, any other thread on this machine
    /// whose runtime mode is not above the caller's (the local `thread.send` rule,
    /// docs/lanes/MCP-T3.md section 1).
    pub(super) fn resend_target(
        &self,
        caller: &Caller,
        target: &ThreadId,
    ) -> Result<(ThreadCard, goat2_contracts::RuntimeMode), Box<SurfaceResult>> {
        let card = self.readable_local_thread(target)?;
        let ceiling = if let Some(client) = outside_client_for_caller(caller) {
            client.runtime_mode_ceiling().ok_or_else(|| {
                Box::new(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This tool changes the environment, and this MCP client was approved for read-only access.",
                    false,
                ))
            })?
        } else {
            if card.id == caller.thread_id {
                return Err(Box::new(err(
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "a thread cannot answer its own Retry or drop",
                )));
            }
            self.inner
                .store
                .card(&caller.thread_id)
                .map(|c| c.engine.runtime_mode)
                .ok_or_else(|| {
                    Box::new(err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        "caller thread not found",
                    ))
                })?
        };
        if crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode) {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Thread {} runs in {} mode, above the caller's {} mode; nothing was changed.",
                    card.id,
                    card.engine.runtime_mode.as_str(),
                    ceiling.as_str()
                ),
                false,
            )));
        }
        Ok((card, ceiling))
    }

    /// Who a thread's MCP call acts as, in the words the thread's log keeps.
    pub(crate) fn caller_label(&self, caller: &Caller) -> String {
        if outside_client_for_caller(caller).is_some() {
            return "an MCP client".to_owned();
        }
        self.inner
            .store
            .card(&caller.thread_id)
            .map(|c| format!("thread \"{}\" ({})", c.title, c.id))
            .unwrap_or_else(|| format!("thread {}", caller.thread_id))
    }
}
