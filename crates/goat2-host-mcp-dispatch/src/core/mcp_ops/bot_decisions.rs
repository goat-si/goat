//! Bot runtime, brain-fence, proactive-update, and decision MCP operations.

use super::*;

impl McpSurface {
    pub(super) async fn mcp_brain_fence(
        &self,
        caller: &Caller,
        _path: &str,
    ) -> Result<(), SurfaceResult> {
        // An outside MCP client has no bot thread; with the Pool off the gate is one atomic load.
        if caller.kind != ThreadKind::Bot || outside_client_for_caller(caller).is_some() {
            return Ok(());
        }
        crate::bot::output_allowed(self, &caller.thread_id)
            .await
            .map_err(|why| err(ErrorCode::FailedPrecondition, "brain_fenced", why))
    }

    pub(super) fn mcp_brain_deadline(
        &self,
        caller: &Caller,
    ) -> Result<Option<goat2_host_ports::brain_deadline::BrainDeadline>, Box<SurfaceResult>> {
        if caller.kind != ThreadKind::Bot || outside_client_for_caller(caller).is_some() {
            return Ok(None);
        }
        // Right after brain_fence passed: the permit it confirmed (gone already: refused).
        crate::bot::pool_brain::output_permit(self, &caller.thread_id)
            .map(|permit| {
                permit.map(|p| goat2_host_ports::brain_deadline::BrainDeadline {
                    until: p.until,
                    until_wall_ms: p.until_wall_ms,
                })
            })
            .map_err(|why| {
                Box::new(err(
                    ErrorCode::FailedPrecondition,
                    "brain_fenced",
                    why.to_string(),
                ))
            })
    }

    pub(super) async fn mcp_bot_notes_read(
        &self,
        caller: &Caller,
        args: crate::api::BotNotesReadArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        crate::bot::mcp::notes_read(self, caller, args).await
    }

    pub(super) async fn mcp_bot_wait_until(
        &self,
        caller: &Caller,
        args: crate::api::BotWaitUntilArgs,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::waits::wait_until(self, caller, args).await
    }

    pub(super) async fn mcp_bot_cancel_wait(
        &self,
        caller: &Caller,
        args: crate::api::BotCancelWaitArgs,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::waits::cancel_wait(self, caller, args)
    }

    pub(super) async fn mcp_bot_proposals(
        &self,
        caller: &Caller,
        args: crate::api::BotProposalsArgs,
    ) -> SurfaceResult {
        if let Err(disabled) = require_bot_proposals_enabled(self) {
            return *disabled;
        }
        if caller.kind != goat2_contracts::ThreadKind::Bot
            || crate::bot::registry::bot_of_thread(self, &caller.thread_id).is_none()
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_a_bot",
                "only bot threads can read proposals",
                false,
            );
        }
        match crate::bot::proposals::list_for_bot(self, caller, &args.client_request_id).await {
            Ok(value) => SurfaceResult::ok(serde_json::json!({"botProposals": value})),
            Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
        }
    }

    pub(super) async fn mcp_bot_propose(
        &self,
        caller: &Caller,
        args: crate::api::BotProposeArgs,
    ) -> SurfaceResult {
        if let Err(disabled) = require_bot_proposals_enabled(self) {
            return *disabled;
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::proposals::propose(self, caller, args).await
    }

    pub(super) async fn mcp_bot_notes_change(
        &self,
        caller: &Caller,
        args: crate::api::BotNotesChangeArgs,
    ) -> SurfaceResult {
        // Every chat of the bot reads its notes.
        if let Some(denied) = workspace_memory_denial(self, caller) {
            return denied;
        }
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::mcp::notes_change(self, caller, args).await
    }

    pub(super) async fn mcp_bot_proactive_update(
        &self,
        caller: &Caller,
        args: crate::api::BotProactiveUpdateArgs,
    ) -> SurfaceResult {
        use goat2_host_bot::bot::proactive::chat_tool::{Begun, begin, finish, look_up};
        let mut request = {
            let _fenced = match self.fence(caller).await {
                Ok(guard) => guard,
                Err(e) => return *e,
            };
            match begin(self, caller, args) {
                Begun::Done(result) => return *result,
                Begun::Go(request) => request,
            }
        };
        // Stop and the end of the run wait for the fence, so it is not held while Slack or Discord
        // is asked. Taken again, it also proves that the run is still the active one.
        look_up(self, &mut request).await;
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        finish(self, caller, *request).await
    }

    pub(super) async fn mcp_decision_answer(
        &self,
        caller: &Caller,
        args: goat2_contracts::DecisionAnswerInput,
    ) -> SurfaceResult {
        // Gate D-1 P1-2: human-only connector approval records (`cap_*`) are never answerable by
        // agents via `decision.answer`.
        if args.id.trim().starts_with("cap_") {
            return err(
                ErrorCode::PermissionDenied,
                "human_approval_required",
                "Connector install and Draft->Send approvals require authenticated human confirmation.",
            );
        }
        // A worker this thread launched on another machine is answered there; no fence is held
        // across the network (the caller's run is checked live before the call, as for a remote
        // send).
        match crate::mcp::remote_dispatch::decision_machine(
            self,
            caller,
            &args.id,
            args.host.as_deref(),
        ) {
            Err(e) => return e,
            Ok(Some(machine)) => {
                return crate::mcp::remote_dispatch::decision_answer_remote(
                    self, caller, &machine, args,
                )
                .await;
            }
            Ok(None) => {}
        }
        // Fenced like every MCP write: an answer from a run that has already ended is refused,
        // and the run cannot end while the answer is being committed.
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::decisions::answer(self, caller, args).await
    }

    pub(super) async fn mcp_decision_escalate(
        &self,
        caller: &Caller,
        args: goat2_contracts::DecisionEscalateInput,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::decisions::escalate(self, caller, args).await
    }
}
