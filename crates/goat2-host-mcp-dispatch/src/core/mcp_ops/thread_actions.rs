//! user.send, fork, merge back and organize: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;
use goat2_host_ports::source_point::selected_run;

impl McpSurface {
    /// The [McpHost::user_send] effect.
    pub(super) async fn mcp_user_send(&self, caller: &Caller, args: UserSendArgs) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        // Nothing awaits from here to the write: the brain confirmation must still be good now.
        if caller.kind == ThreadKind::Bot
            && let Err(why) = crate::bot::output_still_valid(self, &caller.thread_id)
        {
            return err(ErrorCode::FailedPrecondition, "brain_fenced", why);
        }
        let mut first = false;
        if caller.kind == ThreadKind::Bot {
            // P0-05: internal board work reaches no person, whatever kind of message it writes.
            if goat2_host_bot::bot::board_collab::is_internal_run(self, &caller.run_id) {
                return err(
                    ErrorCode::PermissionDenied,
                    "internal_board_run",
                    "This run is internal board work between bots: nothing it writes reaches the person. Answer the bot that sent the work; GOAT wakes you afterwards to answer a person's message that arrived meanwhile.",
                );
            }
            // Do not consume the person's ack/result slot for a control word.
            if goat2_host_kit::push::silence::visible_bot_reply(&args.text).is_none() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "Send a visible reply or end the turn silently.",
                );
            }
            // A bot run can carry several messages: one ack per message and one to three result
            // messages per message (guards::MAX_RESULT_BUBBLES).
            first = self
                .bot_runtime()
                .may_send(self, &caller.run_id, args.kind.clone());
            if first {
                self.runtime_update(&caller.thread_id, |rt| {
                    rt.notified.insert(args.kind.clone());
                });
            }
        } else {
            self.runtime_update(&caller.thread_id, |rt| {
                first = rt.notified.insert(args.kind.clone())
            });
        }
        if !first {
            if caller.kind == ThreadKind::Bot && args.kind == goat2_contracts::NotifyKind::Result {
                return err(
                    ErrorCode::Conflict,
                    "already_sent",
                    "this reply already has its result messages (at most 3 per message from the person)",
                );
            }
            return err(
                ErrorCode::Conflict,
                "already_sent",
                "this run already sent that kind of message",
            );
        }
        match self.append(
            &caller.thread_id,
            vec![LogEvent::UserNotified(UserNotified {
                work: None,
                stall: None,
                webhook: None,
                run_id: Some(caller.run_id.clone()),
                kind: args.kind.clone(),
                text: args.text.clone(),
                // Written by the agent's own session (v1 ChannelLedger source "session").
                source: Some(goat2_contracts::NotificationSource::Session),
            })],
        ) {
            Ok(_) => {
                if caller.kind == ThreadKind::Bot {
                    self.bot_runtime().sent(
                        self,
                        &caller.thread_id,
                        &caller.run_id,
                        args.kind,
                        &args.text,
                    );
                }
                SurfaceResult::ok(json!({ "sent": true }))
            }
            Err(e) => internal(e),
        }
    }

    /// The [McpHost::thread_fork] effect.
    pub(super) async fn mcp_thread_fork(
        &self,
        caller: &Caller,
        args: crate::api::ThreadForkArgs,
    ) -> SurfaceResult {
        if let Err(error) = self.authorize_thread_fork(caller, &args).await {
            return error.into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(e) = self.mcp_fork_target(caller, args.thread_id.as_ref()) {
            return (*e).into();
        }
        if self.is_thread_in_plan_mode(&caller.thread_id) {
            if fork_worktree_options(args.workspace.clone()).is_some() {
                return crate::core::plan_mode_read_only_error("thread.fork (worktree)");
            }
            let source_id = args.thread_id.as_ref().unwrap_or(&caller.thread_id);
            if !self.is_thread_in_plan_mode(source_id) {
                return crate::core::interaction_mode_escalation_denied_error("thread.fork");
            }
        }
        // The coordinator asks the source actor only when that source is idle. If it is the
        // caller, this fence keeps its active run published, so that actor is never awaited.
        let run_id = match selected_run(args.source_point) {
            Ok(run_id) => run_id,
            Err(error) => return (*error).into(),
        };
        let worktree = fork_worktree_options(args.workspace);
        let command = crate::api::Command::ForkThread {
            capabilities: args.capabilities,
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(caller, "thread.fork", &args.client_request_id),
            thread_id: args.thread_id.unwrap_or_else(|| caller.thread_id.clone()),
            parent: Some(caller.thread_id.clone()),
            run_id,
            // v1 decodes the title as TrimmedNonEmptyString (baseSchemas.ts:10-19): stored trimmed.
            title: args.title.map(|title| title.trim().to_string()),
            worktree,
            machine: None,
        };
        command_surface(crate::core::commands::handle(self, command).await)
    }

    /// The [McpHost::thread_merge_back] effect.
    pub(super) async fn mcp_thread_merge_back(
        &self,
        caller: &Caller,
        args: crate::api::ThreadMergeBackArgs,
    ) -> SurfaceResult {
        if let Err(error) = self.authorize_thread_merge_back(caller, &args).await {
            return error.into();
        }
        let run_id = match selected_run(args.source_point) {
            Ok(run_id) => run_id,
            Err(error) => return (*error).into(),
        };
        let command = crate::api::Command::MergeBack {
            machine: None,
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(
                caller,
                "thread.merge_back",
                &args.client_request_id,
            ),
            thread_id: args
                .source_thread_id
                .unwrap_or_else(|| caller.thread_id.clone()),
            target_thread_id: args.target_thread_id,
            run_id,
        };
        command_surface(
            crate::core::commands::handle_merge_back_for(
                self,
                command,
                Some(crate::core::commands::CallerRun {
                    thread_id: caller.thread_id.clone(),
                    run_id: caller.run_id.clone(),
                    process_generation: caller.process_generation,
                }),
            )
            .await,
        )
    }

    /// Whether the caller's run comes from a scheduled firing (unreadable counts as yes).
    async fn runs_for_schedule(&self, caller: &Caller) -> bool {
        outside_client_for_caller(caller).is_none()
            && crate::mcp::remote_dispatch::is_scheduled_run(&self.0, caller).await
    }

    /// The [McpHost::thread_organize] effect.
    pub(super) async fn mcp_thread_organize(
        &self,
        caller: &Caller,
        args: goat2_contracts::ThreadOrganizeInput,
    ) -> SurfaceResult {
        use crate::thread_actions::OrganizeOp;
        use goat2_contracts::ThreadOrganizeInput as In;
        if matches!(args, In::Detach { .. }) && self.runs_for_schedule(caller).await {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "A scheduled run cannot detach a thread: the link says who started its work.",
            );
        }
        match crate::mcp::remote_dispatch::resolve_target_host(
            self,
            args.host().map(|h| h.as_str()),
        ) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_organize_remote(
                    self, caller, &peer_host, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(denied) = self
            .authorize_display_destination(caller, &args, false)
            .await
        {
            return denied.into();
        }
        let (id, own) = match self.organize_target(caller, &args) {
            Ok(organize::OrganizeTarget::DisplayParent {
                id,
                parent,
                ceiling,
            }) => {
                if self.is_caller_in_plan_mode(caller) {
                    return crate::core::plan_mode_read_only_error("thread.organize");
                }
                if caller.kind == ThreadKind::Bot
                    && let Err(why) = crate::bot::output_still_valid(self, &caller.thread_id)
                {
                    return err(ErrorCode::FailedPrecondition, "brain_fenced", why);
                }
                // Synchronous store commit, so even an own-thread move keeps the fence.
                return self.set_thread_parent(
                    &id,
                    parent,
                    Some(&ceiling),
                    parent.map(|_| &ceiling),
                );
            }
            Ok(organize::OrganizeTarget::Detach { id, ceiling }) => {
                if self.is_caller_in_plan_mode(caller) {
                    return crate::core::plan_mode_read_only_error("thread.organize");
                }
                // detach_thread takes the old owner's locks in their own order, and the caller may
                // be that owner (or the thread itself, whose actor needs this fence to end a run).
                drop(fenced);
                return match self.detach_thread(&id, Some(ceiling)).await {
                    Ok(card) => SurfaceResult::ok(json!({ "sequence": card.applied_seq })),
                    Err(r) => {
                        let e = crate::api::command_error(r.code, r.message);
                        SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
                    }
                };
            }
            Ok(organize::OrganizeTarget::Project {
                id,
                project,
                ceiling,
            }) => {
                if self.is_caller_in_plan_mode(caller) {
                    return crate::core::plan_mode_read_only_error("thread.organize");
                }
                // The move takes each thread's fence itself and waits for its actor.
                drop(fenced);
                return match Box::pin(self.set_thread_project(&id, project, Some(ceiling))).await {
                    Ok(card) => SurfaceResult::ok(json!({ "sequence": card.applied_seq })),
                    Err(r) => {
                        let e = crate::api::command_error(r.code, r.message);
                        SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
                    }
                };
            }
            Ok(organize::OrganizeTarget::Thread { id, own }) => (id, own),
            Err(error) => return *error,
        };
        let outside_client = outside_client_for_caller(caller);
        // The caller's own actor takes this fence to end its run: waiting on that actor while
        // holding it would deadlock with a run that is ending. Its own thread's actions are
        // ordered by that actor instead (an end-of-turn settle checks the run there).
        let _fenced = if own {
            drop(fenced);
            None
        } else {
            Some(fenced)
        };
        let refused = |r: crate::core::actor::Refusal| {
            let e = crate::api::command_error(r.code, r.message);
            SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
        };
        let sequence =
            |card: &ThreadCard| SurfaceResult::ok(json!({ "sequence": card.applied_seq }));
        let op = match args {
            In::Settle { .. } if own => {
                match ask(self, &id, |tx| Msg::ArmSettleAfter {
                    run_id: caller.run_id.clone(),
                    reply: tx,
                })
                .await
                {
                    Ok(true) => return SurfaceResult::ok(json!({ "settlesWhenTurnEnds": true })),
                    // The actor knows nothing of the calling run (a later run already ended).
                    Ok(false) => {
                        return err(
                            ErrorCode::FailedPrecondition,
                            "run_not_active",
                            "the calling run is no longer the thread's latest run",
                        );
                    }
                    Err(r) => return refused(r),
                }
            }
            In::Settle { .. } => OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
            In::Unsettle { .. } => OrganizeOp::Unsettle,
            In::Snooze { snoozed_until, .. } => OrganizeOp::Snooze {
                snoozed_until: snoozed_until.0,
            },
            In::Unsnooze { .. } => OrganizeOp::Unsnooze,
            In::MarkUnread { .. } => {
                // Read state is the screens' own (lane F readState; lane C C5-2c).
                return err(
                    ErrorCode::FailedPrecondition,
                    "not_available",
                    "mark_unread is not available in this host build yet",
                );
            }
            other => {
                let archiving = matches!(other, In::Archive { .. });
                if let Some(ref client) = outside_client {
                    let Some(ceiling) = client.runtime_mode_ceiling() else {
                        return SurfaceResult::err(
                            ErrorCode::PermissionDenied,
                            "capability_denied",
                            "This tool changes the environment, and this MCP client was approved for read-only access.",
                            false,
                        );
                    };
                    let result = self.apply_outside_client_organize(&id, other, &ceiling);
                    if archiving && matches!(result, SurfaceResult::Ok { .. }) {
                        self.drop_resends_on_archive(&id, &self.caller_label(caller), ceiling)
                            .await;
                    }
                    return result;
                }
                let key = format!("mcp:{}:organize:{}", caller.thread_id, new_id("call"));
                let frame = match other {
                    In::Pin { .. } => crate::api::Command::PinThread {
                        machine: None,
                        req_id: key.clone(),
                        client_request_id: key,
                        thread_id: id.clone(),
                        order_key: None,
                    },
                    In::Unpin { .. } => crate::api::Command::UnpinThread {
                        machine: None,
                        req_id: key.clone(),
                        client_request_id: key,
                        thread_id: id.clone(),
                    },
                    In::Archive { .. } | In::Unarchive { .. } => {
                        crate::api::Command::ArchiveThread {
                            req_id: key.clone(),
                            client_request_id: key,
                            thread_id: id.clone(),
                            archived: matches!(other, In::Archive { .. }),
                            machine: None,
                        }
                    }
                    _ => unreachable!("handled above"),
                };
                return match crate::core::commands::handle(self, frame).await {
                    Ok(_) => {
                        // The caller's own runtime mode bounds what it may discard.
                        if archiving
                            && let Some(ceiling) = self
                                .store()
                                .card(&caller.thread_id)
                                .map(|c| c.engine.runtime_mode)
                        {
                            self.drop_resends_on_archive(&id, &self.caller_label(caller), ceiling)
                                .await;
                        }
                        match self.store().card(&id) {
                            Some(card) => sequence(&card),
                            None => {
                                err(ErrorCode::NotFound, "thread_not_found", "thread not found")
                            }
                        }
                    }
                    Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
                };
            }
        };
        let organized = if let Some(ref client) = outside_client {
            let Some(ceiling) = client.runtime_mode_ceiling() else {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This tool changes the environment, and this MCP client was approved for read-only access.",
                    false,
                );
            };
            self.organize_with_ceiling(&id, op, ceiling).await
        } else {
            self.organize(&id, op).await
        };
        match organized {
            Ok(card) => sequence(&card),
            Err(r) => refused(r),
        }
    }

    /// The [McpHost::thread_set_model] effect: switch an existing thread's model and/or provider
    /// options while preserving its conversation history and worktree.
    pub(super) async fn mcp_thread_set_model(
        &self,
        caller: &Caller,
        args: crate::api::ThreadSetModelArgs,
    ) -> SurfaceResult {
        if args.client_request_id.trim().is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "clientRequestId is required",
            );
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let outside = outside_client_for_caller(caller);
        let (id, own, ceiling) = if let Some(ref client) = outside {
            let Some(id) = args.thread_id.clone() else {
                return err(
                    ErrorCode::InvalidRequest,
                    "target_required",
                    "Pass threadId.",
                );
            };
            let Some(ceiling) = client.runtime_mode_ceiling() else {
                return err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "Read-only client cannot change thread model.",
                );
            };
            let card = match self.readable_local_thread(&id) {
                Ok(card) => card,
                Err(e) => return *e,
            };
            (card.id, false, ceiling)
        } else {
            let id = args
                .thread_id
                .clone()
                .unwrap_or_else(|| caller.thread_id.clone());
            let own = id == caller.thread_id;
            if !own {
                if self.is_thread_in_plan_mode(&caller.thread_id) {
                    return crate::core::plan_mode_read_only_error("thread.set_model");
                }
                if let Err(e) = self.own_child_or_launch(caller, &id) {
                    return *e;
                }
            }
            let Some(ceiling) = self
                .store()
                .card(&caller.thread_id)
                .map(|c| c.engine.runtime_mode)
            else {
                return err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "calling thread not found",
                );
            };
            (id, own, ceiling)
        };
        let _fenced = if own {
            drop(fenced);
            None
        } else {
            Some(fenced)
        };
        let command_key = mcp_command_key(caller, "thread.set_model", &args.client_request_id);
        self.apply_thread_set_model(&id, args.model_selection, command_key, ceiling, own)
            .await
    }
}
