//! Host methods for replies, fork, organize and resend targets and outside client organize.

use super::*;
use goat2_contracts::RuntimeMode;

pub(super) enum OrganizeTarget<'a> {
    Thread {
        id: ThreadId,
        own: bool,
    },
    DisplayParent {
        id: ThreadId,
        parent: Option<&'a ThreadId>,
        ceiling: RuntimeMode,
    },
    Detach {
        id: ThreadId,
        ceiling: RuntimeMode,
    },
    Project {
        id: ThreadId,
        project: Option<&'a goat2_contracts::ProjectId>,
        ceiling: RuntimeMode,
    },
}

impl McpSurface {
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

    /// A destination must be readable even when the caller can organize the source.
    pub(super) async fn authorize_display_destination(
        &self,
        caller: &Caller,
        args: &goat2_contracts::ThreadOrganizeInput,
        remote: bool,
    ) -> Result<(), SurfaceError> {
        if let goat2_contracts::ThreadOrganizeInput::Reparent {
            parent_thread_id, ..
        } = args
        {
            crate::core::cross_thread_access::authorize_history_access(
                self,
                caller,
                parent_thread_id,
                remote,
                false,
            )
            .await?;
        }
        Ok(())
    }

    /// Check both endpoints before keyed replay and again under the run fence. Only the
    /// source needs ownership. A display parent never grants control of the source.
    pub(super) fn organize_target<'a>(
        &self,
        caller: &Caller,
        args: &'a goat2_contracts::ThreadOrganizeInput,
    ) -> Result<OrganizeTarget<'a>, Box<SurfaceResult>> {
        use goat2_contracts::ThreadOrganizeInput as In;
        let outside = outside_client_for_caller(caller);
        let id = match args.thread_id() {
            Some(id) => id,
            None if outside.is_none() => &caller.thread_id,
            None => {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "target_required",
                    "Pass threadId: this MCP client is not running inside a GOAT thread.",
                )));
            }
        };
        let own = outside.is_none() && id == &caller.thread_id;
        let source = if own {
            self.readable_local_thread(id)?
        } else {
            self.own_child_or_launch(caller, id)?
        };
        let outside_ceiling = if let Some(client) = outside {
            let ceiling = client.runtime_mode_ceiling().ok_or_else(|| {
                Box::new(err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "Read-only clients cannot organize threads.",
                ))
            })?;
            Self::check_thread_ceiling(&ceiling, &source)?;
            Some(ceiling)
        } else {
            None
        };
        let parent = match args {
            In::Reparent {
                parent_thread_id, ..
            } => Some(parent_thread_id),
            In::Unparent { .. } | In::Detach { .. } | In::SetProject { .. } => None,
            _ => return Ok(OrganizeTarget::Thread { id: source.id, own }),
        };
        let ceiling = match outside_ceiling {
            Some(ceiling) => ceiling,
            None if own => source.engine.runtime_mode,
            None => {
                let ceiling = self
                    .readable_local_thread(&caller.thread_id)?
                    .engine
                    .runtime_mode;
                Self::check_thread_ceiling(&ceiling, &source)?;
                ceiling
            }
        };
        if let Some(id) = parent {
            Self::check_thread_ceiling(&ceiling, &self.readable_local_thread(id)?)?;
        }
        if let In::SetProject { project_id, .. } = args {
            return Ok(OrganizeTarget::Project {
                id: source.id,
                project: project_id.as_ref(),
                ceiling,
            });
        }
        if matches!(args, In::Detach { .. }) {
            let id = source.id;
            return Ok(OrganizeTarget::Detach { id, ceiling });
        }
        Ok(OrganizeTarget::DisplayParent {
            id: source.id,
            parent,
            ceiling,
        })
    }

    fn check_thread_ceiling(
        ceiling: &RuntimeMode,
        card: &ThreadCard,
    ) -> Result<(), Box<SurfaceResult>> {
        if crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode) {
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
        Ok(())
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
            self.store()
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
        Self::check_thread_ceiling(&ceiling, &card)?;
        Ok((card, ceiling))
    }

    /// Who a thread's MCP call acts as, in the words the thread's log keeps.
    pub(crate) fn caller_label(&self, caller: &Caller) -> String {
        if outside_client_for_caller(caller).is_some() {
            return "an MCP client".to_owned();
        }
        self.store()
            .card(&caller.thread_id)
            .map(|c| format!("thread \"{}\" ({})", c.title, c.id))
            .unwrap_or_else(|| format!("thread {}", caller.thread_id))
    }
}
