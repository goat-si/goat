//! Thread lifecycle, reply-read, mailbox-close, resend, organize-auth, and queued-run MCP effects.

use super::*;

impl McpSurface {
    pub(super) async fn mcp_thread_send_and_carry(
        &self,
        c: &Caller,
        a: ThreadSendArgs,
    ) -> SurfaceResult {
        // A waited reply can hold private connector content.
        let target = a.thread_id.clone();
        let sent = self.mcp_thread_send(c, a).await;
        self.carry_private_output(&target, &c.thread_id);
        sent
    }

    pub(super) async fn mcp_thread_read_and_carry(
        &self,
        c: &Caller,
        a: ThreadReadArgs,
    ) -> SurfaceResult {
        let source = a.thread_id.clone();
        let read = self.mcp_thread_read(c, a).await;
        self.carry_private_output(&source, &c.thread_id);
        read
    }

    pub(super) async fn mcp_thread_wait_and_carry(
        &self,
        c: &Caller,
        a: ThreadWaitArgs,
    ) -> SurfaceResult {
        let source = a.thread_id.clone();
        let waited = self.mcp_thread_wait(c, a).await;
        self.carry_private_output(&source, &c.thread_id);
        waited
    }

    pub(super) async fn mcp_thread_replies_read(
        &self,
        caller: &Caller,
        thread_id: ThreadId,
    ) -> SurfaceResult {
        if let Some(denied) = history_denial(self, caller, &thread_id) {
            return denied.into();
        }
        // thread.read's authorization: any thread of this machine (readable_local_thread); the MCP
        // edge checks a client token's scope.
        let card = match self.readable_local_thread(&thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let lines = match self.log_after(&card.id, 0).await {
            Ok(lines) => lines,
            Err(e) => return *e,
        };
        let running = self
            .store()
            .card_and_fold(&card.id)
            .is_some_and(|(_, fold)| fold.active_run_id.is_some());
        // Also read as a resource, which does not pass the tool dispatcher.
        self.carry_private_output(&card.id, &caller.thread_id);
        match serde_json::to_value(crate::api::replies_snapshot(&card.id, &lines, running)) {
            Ok(value) => SurfaceResult::ok(value),
            Err(e) => internal(e),
        }
    }

    pub(super) async fn mcp_mailbox_close(
        &self,
        caller: &Caller,
        args: crate::api::MailboxCloseArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.close is only for outside MCP clients",
            );
        };
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .mcp_state()
            .external_mailboxes()
            .close_async(
                client.token_id.clone(),
                args.peer_id,
                args.mailbox_token,
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    pub(super) async fn mcp_thread_list(
        &self,
        caller: &Caller,
        args: ThreadListArgs,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot list conversation history.",
            );
        }
        self.thread_list_peer_authorized(Some(self), caller, args)
            .await
    }

    pub(super) async fn mcp_thread_stop(
        &self,
        caller: &Caller,
        args: ThreadStopArgs,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host_for_thread(
            self,
            caller,
            &args.thread_id,
            args.host.as_deref(),
        ) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_stop_remote(
                    self,
                    caller,
                    &peer_host,
                    args.thread_id,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let card = match self.own_child_or_launch(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        // Never queued behind a start in flight (Host::stop_thread).
        let host_gen = self.options().host_generation;
        let expected_gen =
            crate::tool_batch::global_registry().current_generation(host_gen, &card.id);
        match self.stop_thread(&card.id, false).await {
            Ok(run) => {
                if let Err(err) = crate::tool_batch::global_registry()
                    .interrupt_for_thread_if_generation(
                        host_gen,
                        &card.id,
                        expected_gen,
                        "thread_stop",
                    )
                {
                    tracing::warn!(thread_id = %card.id, reason = err.code(), "skipped stale batch interrupt after thread.stop");
                }
                SurfaceResult::ok(json!({ "threadId": card.id, "stoppedRunId": run }))
            }
            Err(r) => {
                let mut res = internal(r.message);
                let exec_gen =
                    crate::tool_batch::global_registry().current_generation(host_gen, &card.id);
                crate::tool_batch::stamp_rejection_details(&mut res, exec_gen);
                res
            }
        }
    }

    pub(super) async fn mcp_thread_status(
        &self,
        caller: &Caller,
        mut args: crate::api::ThreadStatusArgs,
    ) -> SurfaceResult {
        let resolved_host = match crate::mcp::remote_dispatch::resolve_target_host_for_thread(
            self,
            caller,
            &args.thread_id,
            args.host.as_deref(),
        ) {
            Ok(h) => h,
            Err(e) => return e,
        };
        if let Some(peer_host) = resolved_host {
            args.host = Some(peer_host);
        }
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
        crate::mcp::remote_dispatch::thread_status(self, caller, args).await
    }

    pub(super) async fn mcp_authorize_thread_resend(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadResendArgs,
    ) -> Result<(), SurfaceError> {
        // A thread on another machine is authorized there (its launch binding, or a full peer).
        if resolve_remote_target_for_auth(self, args.host.as_deref()).map_err(|e| *e)? {
            return Ok(());
        }
        self.resend_target(caller, &args.thread_id)
            .map(|_| ())
            .map_err(refusal)
    }

    /// `thread.resend` (GOAT 2; GOAT 1 had no agent answer to a failed start, its resend was
    /// automatic and bounded: SelectRecoveryResends.ts:24-90 @ 916b5ccc1b2). Answers the target's
    /// "The engine could not start. Retry or drop?" on this machine, or with `host` on the
    /// machine that owns it.
    pub(super) async fn mcp_thread_resend(
        &self,
        caller: &Caller,
        args: crate::api::ThreadResendArgs,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_resend_remote(
                    self, caller, &peer_host, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        if let Err(error) = self.resend_target(caller, &args.thread_id) {
            return *error;
        }
        // The caller's run must still be live while the answer is applied.
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let (card, ceiling) = match self.resend_target(caller, &args.thread_id) {
            Ok(target) => target,
            Err(error) => return *error,
        };
        self.apply_thread_resend(&card.id, args.choice, ceiling, self.caller_label(caller))
            .await
    }

    pub(super) async fn mcp_authorize_thread_organize(
        &self,
        caller: &Caller,
        args: &goat2_contracts::ThreadOrganizeInput,
    ) -> Result<(), SurfaceError> {
        // A thread on another machine is authorized there (its launch binding, or a full peer),
        // as for thread.interrupt and thread.send.
        let remote = resolve_remote_target_for_auth(self, args.host().map(|h| h.as_str()))
            .map_err(|e| *e)?;
        self.authorize_display_destination(caller, args, remote)
            .await?;
        if remote {
            return Ok(());
        }
        self.organize_target(caller, args)
            .map(|_| ())
            .map_err(refusal)
    }

    pub(super) async fn mcp_authorize_queued_run_start(
        &self,
        caller: &Caller,
        args: &QueuedRunStartArgs,
    ) -> Result<(), SurfaceError> {
        // A thread on another machine is authorized there (queue_with_host).
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {}
        }
        let card = self.own_child(caller, &args.thread_id).map_err(refusal)?;
        crate::core::scope_ceiling::refuse_wider_thread(self, caller, &card)?;
        Ok(())
    }

    pub(super) async fn mcp_queued_run_start(
        &self,
        caller: &Caller,
        args: QueuedRunStartArgs,
    ) -> SurfaceResult {
        let raw = serde_json::to_value(&args).unwrap_or_default();
        let path = "queued_run.start";
        if let Some(remote) =
            crate::mcp::extra_dispatch::queue_with_host(self, caller, path, &raw).await
        {
            return remote;
        }
        match self.own_child(caller, &args.thread_id) {
            Ok(_) => self.probe_queued_start_plan(&args.thread_id).await,
            Err(e) => return *e,
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let card = match self.own_child(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if let Err(refused) = crate::core::scope_ceiling::refuse_wider_thread(self, caller, &card) {
            return refused.into();
        }
        if card.archived_at.is_some() {
            let why = "the thread is archived; only the person can start its queue";
            return SurfaceResult::err(ErrorCode::PermissionDenied, "not_allowed", why, false);
        }
        match self
            .start_queued_input_after_probe(&card.id, &args.queued_run_id)
            .await
        {
            Ok(started) => SurfaceResult::ok(json!({
                "accepted": true,
                "threadId": card.id,
                "queuedRunId": args.queued_run_id,
                "runId": started.run_id,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }
}
