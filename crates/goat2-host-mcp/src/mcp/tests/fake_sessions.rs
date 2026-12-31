impl_fake_host! {
    fn data_dir(&self) -> Option<std::path::PathBuf> {
        self.dir.clone()
    }
    fn write_tool_output(
        &self,
        thread: &ThreadId,
        name: &str,
        text: &str,
    ) -> Option<std::path::PathBuf> {
        let folder = self.dir.as_ref()?.join("threads").join(thread.as_str());
        goat2_engine_api::output_cap::write_spill(&folder, name, text.as_bytes()).ok()
    }
    fn redact_untrusted_value(&self, value: &mut Value) {
        if let Some(text) = value.pointer_mut("/value/live") {
            *text = json!("[redacted]");
        }
    }
    fn keys(&self) -> Option<keys::KeysHandle> {
        self.keys.lock().unwrap().clone()
    }
    fn settles_own_key(&self, path: &str) -> bool {
        self.settles_own && path == "thread.start"
    }
    fn grant(&self, token: &str) -> Option<McpGrant> {
        let driver_kind = match token {
            "antigravity" | "antigravity-parent" => Some("antigravity".to_owned()),
            "grok" => Some("grok".to_owned()),
            "fx" => Some("fx".to_owned()),
            "acpRegistry" => Some("acpRegistry".to_owned()),
            _ => None,
        };
        match token {
            "good" | "frontier" | "untrusted" | "inactive" | "stale-host" | "stale-process"
            | "parent" | "worker" | "antigravity" | "antigravity-parent" | "grok" | "fx"
            | "acpRegistry" | "listing-full" | "listing-core-eval" => Some(McpGrant {
                thread_id: ThreadId::from(token),
                process_generation: 1,
                host_generation: 1,
                model_id: (token == "frontier").then(|| "gpt-5.4".to_owned()),
                screen_capable: token != "untrusted",
                driver_kind,
                provider_instance_id: (token == "antigravity").then(|| "antigravity".to_owned()),
                code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
                agent_tool_listing: match token {
                    "listing-full" => goat2_contracts::AgentToolListing::Full,
                    "listing-core-eval" => goat2_contracts::AgentToolListing::CoreEval,
                    _ => goat2_contracts::AgentToolListing::Core,
                },
                client: None,
                aside_turn: None,
            }),
            _ => self
                .outside_tokens
                .lock()
                .unwrap()
                .get(token)
                .cloned()
                .filter(|client| {
                    !self
                        .revoked_outside_tokens
                        .lock()
                        .unwrap()
                        .contains(&client.token_id)
                })
                .map(McpGrant::outside_client),
        }
    }
    async fn caller(&self, g: &McpGrant) -> Result<api::Caller, api::SurfaceError> {
        self.caller_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(client) = &g.client {
            if self
                .revoked_outside_tokens
                .lock()
                .unwrap()
                .contains(&client.token_id)
            {
                return Err(api::SurfaceError::new(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "This GOAT MCP client token has been revoked or expired.",
                    false,
                ));
            }
            return Ok(api::Caller {
                process_generation: 0,
                thread_id: ThreadId::from(format!("client:{}", client.token_id)),
                run_id: RunId::from("client:none"),
                kind: ThreadKind::User,
            });
        }
        if let Some(reason) = match g.thread_id.as_str() {
            "stale-host" => Some("stale_host_generation"),
            "stale-process" => Some("stale_process_generation"),
            _ => None,
        } {
            return Err(api::SurfaceError::new(
                ErrorCode::Unauthenticated,
                reason,
                "Stale token",
                false,
            ));
        }
        if g.thread_id.as_str() == "inactive" {
            return Err(api::SurfaceError::new(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "No run",
                false,
            ));
        }
        Ok(api::Caller {
            process_generation: 1,
            thread_id: g.thread_id.clone(),
            run_id: RunId::from(if self.later_run.load(Ordering::SeqCst) {
                "run-2"
            } else {
                "run"
            }),
            kind: if (g.thread_id.as_str() == "parent"
                && !self.parent_is_worker.load(Ordering::SeqCst))
                || g.thread_id.as_str() == "antigravity-parent"
            {
                ThreadKind::Bot
            } else {
                ThreadKind::Worker
            },
        })
    }
    async fn screen_run(
        &self,
        caller: &api::Caller,
        args: goat2_contracts::ScreenRunRequest,
        _screen_capable: bool,
    ) -> SurfaceResult {
        let return_image = args.code.contains("__test_screenshot_image__");
        self.screen_calls
            .lock()
            .unwrap()
            .push((caller.clone(), args));
        if return_image {
            return SurfaceResult::Ok {
                value: json!({
                    "status": "completed",
                    "value": {"imageRef": "shot-1", "pixelWidth": 10, "pixelHeight": 10}
                }),
                meta: None,
                images: vec![crate::screen::app_port::AppImage {
                    image_ref: "shot-1".into(),
                    mime_type: "image/jpeg",
                    bytes: b"JPEGBYTES".to_vec(),
                }],
            };
        }
        let mut error = api::SurfaceError::new(
            ErrorCode::Unavailable,
            "screen_runtime_not_ready",
            "No cell was created or run",
            false,
        );
        error.details = Some(json!({"nextStep":"Wait for the screen runtime"}));
        error.into()
    }
    async fn thread_start(&self, c: &api::Caller, a: api::ThreadStartMcpInput) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.start");
        if self.settles_own {
            if a.task == "parallel" {
                // discipline-allow: test-fixed-sleep simulate overlapping parallel requests in Fake
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            return self.domain_thread_start(c, a);
        }
        let count = self.calls.fetch_add(1, Ordering::SeqCst);
        if a.task == "parallel" {
            // discipline-allow: test-fixed-sleep simulate overlapping parallel requests in Fake
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        if a.task == "blocked" {
            self.gate.notified().await;
        }
        if a.task == "gated_retry" && count == 0 {
            self.gate.notified().await;
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "provider_unavailable",
                "Nothing ran",
                true,
            );
        }
        if a.task == "gated_uncertain" {
            self.gate.notified().await;
            return SurfaceResult::err(ErrorCode::Internal, "append_failed", "Partly done", false);
        }
        if a.task == "handoff" {
            self.handoffs
                .lock()
                .unwrap()
                .insert(c.thread_id.to_string(), api::HandoffObservation::Pending);
            return SurfaceResult::NeedsHuman {
                handoff: api::Handoff {
                    handoff_id: "handoff-1".into(),
                    approval: None,
                    kind: "approval".into(),
                    title: "Approve".into(),
                    state: "open".into(),
                    expires_at: None,
                    target_path: "thread.start".into(),
                },
                next: None,
                cell_abort: None,
            };
        }
        if a.task == "uncertain" {
            return SurfaceResult::err(ErrorCode::Internal, "append_failed", "Partly done", false);
        }
        if a.task == "refused" {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "not_empty",
                "Not empty",
                false,
            );
        }
        if a.task == "retry" && count == 0 {
            // A v1 reason that proves nothing ran (FAILURE_CLASSES provider_unavailable).
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "provider_unavailable",
                "No effect ran",
                true,
            );
        }
        SurfaceResult::ok(json!({"threadId":c.thread_id,"task":a.task}))
    }
    async fn thread_send(&self, _: &api::Caller, _: api::ThreadSendArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.send");
        SurfaceResult::ok(json!({}))
    }
    async fn thread_read(&self, _: &api::Caller, _: api::ThreadReadArgs) -> SurfaceResult {
        self.track_history_read().await;
        self.routes.lock().unwrap().push("thread.read");
        SurfaceResult::ok(json!({}))
    }
    async fn thread_turn_diff(
        &self,
        _: &api::Caller,
        args: api::ThreadTurnDiffArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.turn_diff");
        if args.to_turn_count == 100 {
            return SurfaceResult::ok(
                json!({"threadId":args.thread_id,"fromTurnCount":args.from_turn_count,"toTurnCount":args.to_turn_count,"diff": "한\"\n".repeat(25_000), "truncated": false}),
            );
        }
        SurfaceResult::ok(json!({}))
    }
    async fn thread_launch(&self, _: &api::Caller, _: api::ThreadLaunchArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.launch");
        if self.large_write_receipt.load(Ordering::SeqCst) {
            return SurfaceResult::ok(json!({
                "receiptId": "launch-rcpt-1",
                "details": "w".repeat(36 * 1024),
            }));
        }
        SurfaceResult::ok(json!({}))
    }
    async fn task_create(&self, _: &api::Caller, _: api::TaskCreateArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("task.create");
        SurfaceResult::ok(json!({}))
    }
    async fn thread_status(&self, caller: &api::Caller, a: api::ThreadStatusArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.status");
        let id = a.thread_id.as_str().to_owned();
        if !id.starts_with("batch-") {
            return SurfaceResult::ok(json!({}));
        }
        self.status_reads
            .lock()
            .unwrap()
            .push((caller.thread_id.to_string(), id.clone(), a.host.clone()));
        if id.contains("private") {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read other conversation history.",
                false,
            );
        }
        if id.contains("slow") {
            std::future::pending::<()>().await;
        }
        SurfaceResult::ok(json!({"threadId": id, "title": format!("Title of {id}"), "phase": "running"}))
    }
    async fn origin_report(&self, _: &api::Caller, _: api::OriginReportArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("origin.report");
        SurfaceResult::ok(json!({}))
    }
    async fn artifact_pull(&self, _: &api::Caller, _: api::ArtifactPullArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("artifact.pull");
        SurfaceResult::ok(json!({}))
    }
    async fn artifact_push(&self, _: &api::Caller, _: api::ArtifactPushArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("artifact.push");
        SurfaceResult::ok(json!({}))
    }
    async fn memory_search(&self, _: &api::Caller, _: api::MemorySearchArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("memory.search");
        SurfaceResult::ok(json!({}))
    }
    async fn memory_read(&self, _: &api::Caller, _: api::MemoryReadArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("memory.read");
        SurfaceResult::ok(json!({}))
    }
    async fn memory_edit(&self, _: &api::Caller, _: api::MemoryEditArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("memory.edit");
        SurfaceResult::ok(json!({}))
    }
    async fn memory_remember(&self, _: &api::Caller, _: api::MemoryRememberArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("memory.remember");
        SurfaceResult::ok(json!({}))
    }
    async fn memory_forget(&self, _: &api::Caller, _: api::MemoryForgetArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("memory.forget");
        SurfaceResult::ok(json!({}))
    }
    async fn memory_source(&self, _: &api::Caller, _: api::MemorySourceArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("memory.source");
        SurfaceResult::ok(json!({}))
    }
    async fn memory_status(&self, _: &api::Caller, _: api::MemoryStatusArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("memory.status");
        SurfaceResult::ok(json!({}))
    }
    async fn schedule_create(
        &self,
        _: &api::Caller,
        _: schedule::ScheduleCreateArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("schedule.create");
        SurfaceResult::ok(json!({}))
    }
    async fn schedule_list(&self, _: &api::Caller, _: schedule::ScheduleListArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("schedule.list");
        SurfaceResult::ok(json!({}))
    }
    async fn schedule_update(
        &self,
        _: &api::Caller,
        _: schedule::ScheduleUpdateArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("schedule.update");
        SurfaceResult::ok(json!({}))
    }
    async fn schedule_delete(
        &self,
        _: &api::Caller,
        _: schedule::ScheduleDeleteArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("schedule.delete");
        SurfaceResult::ok(json!({}))
    }
    async fn schedule_run(&self, _: &api::Caller, _: schedule::ScheduleRunArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("schedule.run");
        SurfaceResult::ok(json!({}))
    }
    async fn schedule_delivery_list(
        &self,
        _: &api::Caller,
        _: schedule::ScheduleDeliveryListArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("schedule.delivery_list");
        SurfaceResult::ok(json!({}))
    }
    async fn schedule_test_filter(
        &self,
        _: &api::Caller,
        _: schedule::ScheduleTestFilterArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("schedule.test_filter");
        SurfaceResult::ok(json!({}))
    }
    async fn scheduler_status(
        &self,
        _: &api::Caller,
        _: schedule::SchedulerStatusArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("scheduler.status");
        SurfaceResult::ok(json!({}))
    }
    async fn thread_list(&self, _: &api::Caller, _: api::ThreadListArgs) -> SurfaceResult {
        self.track_history_read().await;
        self.routes.lock().unwrap().push("thread.list");
        if self.large_read_response.load(Ordering::SeqCst) {
            return SurfaceResult::ok(json!({
                "threads": "r".repeat(12 * 1024),
                "nextCursor": "thr-next-cursor-42",
                "nextTextOffset": 8192,
                "cursor": "thr-cur-41",
                "total": 120,
                "returned": 20,
                "hasMore": true,
            }));
        }
        SurfaceResult::ok(json!({}))
    }
    async fn thread_wait(&self, _: &api::Caller, _: api::ThreadWaitArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.wait");
        SurfaceResult::ok(json!({}))
    }
    async fn thread_replies_inbox(
        &self,
        _: &api::Caller,
        _: api::ThreadRepliesInboxArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.replies_inbox");
        SurfaceResult::ok(json!({}))
    }
    async fn screen_tool_result(
        &self,
        _: &McpGrant,
        path: &str,
        args: &Value,
        value: Value,
    ) -> Value {
        let screened = (path.to_owned(), args.clone());
        self.screened.lock().unwrap().push(screened);
        value
    }
    async fn thread_replies_read(&self, _: &api::Caller, _: ThreadId) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.replies_read");
        self.replies_read_response
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| SurfaceResult::ok(json!({ "replyText": "ok" })))
    }
    fn thread_replies_watch(
        &self,
        _: &api::Caller,
        _: &ThreadId,
    ) -> Result<tokio::sync::mpsc::Receiver<()>, Box<api::SurfaceError>> {
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        self.replies_watch_senders.lock().unwrap().push(tx);
        Ok(rx)
    }
    async fn mailbox_register(
        &self,
        _: &api::Caller,
        _: api::MailboxRegisterArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("mailbox.register");
        SurfaceResult::ok(json!({}))
    }
    async fn mailbox_send(&self, _: &api::Caller, _: api::MailboxSendArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("mailbox.send");
        SurfaceResult::ok(json!({}))
    }
    async fn mailbox_read(&self, _: &api::Caller, _: api::MailboxReadArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("mailbox.read");
        SurfaceResult::ok(json!({}))
    }
    async fn mailbox_wait(&self, _: &api::Caller, _: api::MailboxWaitArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("mailbox.wait");
        SurfaceResult::ok(json!({}))
    }
    async fn mailbox_close(&self, _: &api::Caller, _: api::MailboxCloseArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("mailbox.close");
        SurfaceResult::ok(json!({}))
    }
    async fn authorize_thread_interrupt(
        &self,
        caller: &api::Caller,
        _: &api::ThreadInterruptArgs,
    ) -> Result<(), api::SurfaceError> {
        self.authorize_thread_fork(
            caller,
            &api::ThreadForkArgs {
                capabilities: None,
                thread_id: None,
                source_point: api::MergeBackSourcePoint::LatestStable,
                title: None,
                workspace: None,
                client_request_id: "key".into(),
            },
        )
        .await
    }
    async fn thread_interrupt(
        &self,
        _: &api::Caller,
        _: api::ThreadInterruptArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.interrupt");
        SurfaceResult::ok(json!({}))
    }
    async fn authorize_thread_resend(
        &self,
        _: &api::Caller,
        _: &api::ThreadResendArgs,
    ) -> Result<(), api::SurfaceError> {
        Ok(())
    }
    async fn thread_resend(&self, _: &api::Caller, _: api::ThreadResendArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.resend");
        SurfaceResult::ok(json!({}))
    }
    async fn thread_stop(&self, _: &api::Caller, _: api::ThreadStopArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.stop");
        SurfaceResult::ok(json!({}))
    }
    async fn report_result(&self, caller: &api::Caller, _: api::ReportResultArgs) -> SurfaceResult {
        assert_eq!(caller.kind, ThreadKind::Worker);
        self.routes.lock().unwrap().push("thread.report_result");
        SurfaceResult::ok(json!({}))
    }
    async fn user_send(&self, _: &api::Caller, _: api::UserSendArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("user.send");
        SurfaceResult::ok(json!({}))
    }
    async fn request_ask(&self, _: &api::Caller, _: api::RequestAskArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("request.ask");
        SurfaceResult::ok(json!({}))
    }
    async fn html_render(&self, _: &api::Caller, a: api::HtmlRenderArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("html.render");
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        SurfaceResult::ok(
            json!({"htmlRender":{"attachmentId":format!("html-{n}"),"title":a.title}}),
        )
    }
    async fn html_list(&self, _: &api::Caller, _: api::HtmlListArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("html.list");
        SurfaceResult::ok(json!({}))
    }

    async fn handoff_read(
        &self,
        thread: &ThreadId,
        id: &str,
    ) -> Result<api::HandoffObservation, api::SurfaceError> {
        if id == "handoff-1"
            && let Some(status) = self.handoffs.lock().unwrap().get(thread.as_str()).cloned()
        {
            return Ok(status);
        }
        Err(api::SurfaceError::new(
            ErrorCode::NotFound,
            "not_found",
            "Missing handoff",
            false,
        ))
    }
    async fn authorize_thread_organize(
        &self,
        _: &api::Caller,
        _: &goat2_contracts::ThreadOrganizeInput,
    ) -> Result<(), api::SurfaceError> {
        if self.deny_organize.load(Ordering::SeqCst) {
            return Err(api::SurfaceError::new(
                ErrorCode::PermissionDenied,
                "not_your_child",
                "not your child",
                false,
            ));
        }
        Ok(())
    }
    async fn thread_organize(
        &self,
        _: &api::Caller,
        _: goat2_contracts::ThreadOrganizeInput,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.organize");
        if self.block_organize.load(Ordering::SeqCst) {
            self.organize_started.notify_one();
            self.gate.notified().await;
        }
        SurfaceResult::ok(json!({}))
    }
    async fn thread_set_model(&self, _: &api::Caller, _: api::ThreadSetModelArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.set_model");
        SurfaceResult::ok(json!({}))
    }
    async fn handoff_create(
        &self,
        _: &api::Caller,
        a: goat2_contracts::RequestSecretInput,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("handoff.create");
        self.calls.fetch_add(1, Ordering::SeqCst);
        let title = if self.large_write_receipt.load(Ordering::SeqCst) {
            format!("{}: {}", a.label, "h".repeat(12 * 1024))
        } else {
            a.label
        };
        SurfaceResult::NeedsHuman {
            handoff: api::Handoff {
                handoff_id: format!("sec_{}", a.client_request_id.as_deref().unwrap_or("1")),
                approval: None,
                kind: "secret".into(),
                title,
                state: "open".into(),
                expires_at: None,
                target_path: "handoff.create".into(),
            },
            next: Some(api::NextCall {
                after: "input".into(),
                path: "handoff.create".into(),
                args: None,
            }),
            cell_abort: None,
        }
    }
    async fn handoff_withdraw(
        &self,
        _: &api::Caller,
        a: api::HandoffWithdrawArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("handoff.withdraw");
        self.calls.fetch_add(1, Ordering::SeqCst);
        SurfaceResult::ok(json!({
            "handoff": {
                "handoffId": a.handoff_id,
                "kind": "secret",
                "title": "secret",
                "state": "cancelled",
                "targetPath": "handoff.create",
            }
        }))
    }
    async fn decision_list(
        &self,
        _: &api::Caller,
        _: crate::bot::decisions::DecisionListArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("decision.list");
        SurfaceResult::ok(json!({}))
    }
    async fn decision_read(
        &self,
        _: &api::Caller,
        _: crate::bot::decisions::DecisionReadArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("decision.read");
        SurfaceResult::ok(json!({}))
    }
    async fn decision_answer(
        &self,
        _: &api::Caller,
        _: goat2_contracts::DecisionAnswerInput,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("decision.answer");
        SurfaceResult::ok(json!({}))
    }
    async fn decision_escalate(
        &self,
        _: &api::Caller,
        _: goat2_contracts::DecisionEscalateInput,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("decision.escalate");
        SurfaceResult::ok(json!({}))
    }
    async fn bot_notes_read(&self, _: &api::Caller, _: api::BotNotesReadArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("bot.notes_read");
        SurfaceResult::ok(json!({}))
    }
    async fn bot_wait_until(&self, _: &api::Caller, _: api::BotWaitUntilArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("bot.wait_until");
        SurfaceResult::ok(json!({}))
    }
    async fn bot_list_waits(&self, _: &api::Caller, _: api::BotListWaitsArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("bot.list_waits");
        SurfaceResult::ok(json!({}))
    }
    async fn bot_cancel_wait(&self, _: &api::Caller, _: api::BotCancelWaitArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("bot.cancel_wait");
        SurfaceResult::ok(json!({}))
    }
    async fn bot_proposals(&self, _: &api::Caller, _: api::BotProposalsArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("bot.proposals");
        SurfaceResult::ok(json!({"botProposals": []}))
    }
    async fn bot_propose(&self, _: &api::Caller, _: api::BotProposeArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("bot.propose");
        SurfaceResult::ok(json!({"proposalId": "proposal"}))
    }
    async fn bot_proactive_update(
        &self,
        _: &api::Caller,
        _: api::BotProactiveUpdateArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("bot.proactive_update");
        SurfaceResult::ok(json!({}))
    }
    async fn bot_notes_change(&self, _: &api::Caller, _: api::BotNotesChangeArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("bot.notes_change");
        SurfaceResult::ok(json!({}))
    }
    async fn mcp_host_status(&self, _: &api::Caller, _: api::HostStatusArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("host.status");
        SurfaceResult::ok(json!({}))
    }
    async fn mcp_host_diagnostics(
        &self,
        _: &api::Caller,
        _: api::HostDiagnosticsArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("host.diagnostics");
        SurfaceResult::ok(json!({}))
    }
    async fn authorize_queued_run_start(
        &self,
        caller: &api::Caller,
        _: &api::QueuedRunStartArgs,
    ) -> Result<(), api::SurfaceError> {
        self.authorize_thread_interrupt(
            caller,
            &api::ThreadInterruptArgs {
                thread_id: "child".into(),
                host: None,
                run_id: Some("run".into()),
                reason: None,
                stop_cascade: false,
                client_request_id: "key".into(),
            },
        )
        .await
    }
    async fn queued_run_start(&self, _: &api::Caller, a: api::QueuedRunStartArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("queued_run.start");
        let n = self.starts.fetch_add(1, Ordering::SeqCst);
        SurfaceResult::ok(
            json!({"accepted":true,"threadId":a.thread_id,"queuedRunId":a.queued_run_id,"runId":format!("run-{n}")}),
        )
    }
    async fn authorize_attachment_prepare_upload(
        &self,
        _: &api::Caller,
        _: &api::AttachmentPrepareUploadArgs,
    ) -> Result<(), api::SurfaceError> {
        Ok(())
    }
    async fn attachment_prepare_upload(
        &self,
        _: &api::Caller,
        _: api::AttachmentPrepareUploadArgs,
    ) -> SurfaceResult {
        self.routes
            .lock()
            .unwrap()
            .push("attachment.prepare_upload");
        SurfaceResult::ok(json!({}))
    }
    async fn attachment_deliver(
        &self,
        _: &api::Caller,
        _: api::AttachmentDeliverArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("attachment.deliver");
        SurfaceResult::ok(json!({}))
    }
    async fn attachment_pending_list(
        &self,
        _: &api::Caller,
        _: api::AttachmentPendingListArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("attachment.pending_list");
        SurfaceResult::ok(json!({}))
    }
    async fn attachment_discard(
        &self,
        _: &api::Caller,
        _: api::AttachmentDiscardArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("attachment.discard");
        SurfaceResult::ok(json!({}))
    }
    async fn authorize_thread_send_attachments(
        &self,
        _: &api::Caller,
        _: &api::ThreadSendAttachmentsArgs,
    ) -> Result<(), api::SurfaceError> {
        Ok(())
    }
    async fn thread_send_attachments(
        &self,
        _: &api::Caller,
        _: api::ThreadSendAttachmentsArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.send_attachments");
        SurfaceResult::ok(json!({}))
    }
    async fn decision_request(
        &self,
        _: &api::Caller,
        _: api::DecisionRequestArgs,
    ) -> SurfaceResult {
        self.routes.lock().unwrap().push("decision.request");
        SurfaceResult::ok(json!({}))
    }
    async fn is_plan_mode(&self, caller: &api::Caller) -> bool {
        self.plan_mode_threads
            .lock()
            .unwrap()
            .contains(caller.thread_id.as_str())
    }
    async fn thread_runs_fenced(&self, thread: &str) -> bool {
        thread == "behind"
    }

    async fn caller_in_plan_mode(&self, caller: &api::Caller) -> bool {
        self.caller_plan_mode_threads
            .lock()
            .unwrap()
            .contains(caller.thread_id.as_str())
    }
    async fn task_read(&self, caller: &api::Caller, args: api::TaskReadArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("task.read");
        if let Some(res) = self
            .task_read_responses
            .lock()
            .unwrap()
            .get(&(caller.thread_id.as_str().to_owned(), args.task_id.as_str().to_owned()))
            .cloned()
        {
            return res;
        }
        SurfaceResult::ok(json!({}))
    }
    async fn task_list(&self, caller: &api::Caller, _args: api::TaskListArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("task.list");
        if let Some(res) = self
            .task_list_responses
            .lock()
            .unwrap()
            .get(caller.thread_id.as_str())
            .cloned()
        {
            return res;
        }
        SurfaceResult::ok(json!({ "tasks": [] }))
    }
    async fn task_cancel(&self, caller: &api::Caller, args: api::TaskCancelArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("task.cancel");
        self.task_cancel_calls
            .lock()
            .unwrap()
            .push((caller.thread_id.as_str().to_owned(), args.task_id.as_str().to_owned()));
        if let Some(res) = self
            .task_cancel_responses
            .lock()
            .unwrap()
            .get(&(caller.thread_id.as_str().to_owned(), args.task_id.as_str().to_owned()))
            .cloned()
        {
            return res;
        }
        SurfaceResult::ok(json!({}))
    }
    async fn thread_search(&self, _: &api::Caller, _: api::ThreadSearchArgs) -> SurfaceResult {
        self.track_history_read().await;
        self.routes.lock().unwrap().push("thread.search");
        SurfaceResult::ok(json!({}))
    }
    async fn thread_unwatch(&self, _: &api::Caller, _: api::ThreadUnwatchArgs) -> SurfaceResult {
        self.routes.lock().unwrap().push("thread.unwatch");
        SurfaceResult::ok(json!({}))
    }
    async fn authorize_extra_write(
        &self,
        _: &api::Caller,
        path: &str,
        _: &Value,
    ) -> Result<(), SurfaceResult> {
        if path == "pull_request.create" && self.deny_create.load(Ordering::SeqCst) {
            return Err(SurfaceResult::err(
                ErrorCode::PermissionDenied, "not_allowed", "Target access lost", false,
            ));
        }
        Ok(())
    }
    async fn dispatch_extra(&self, _: &api::Caller, path: &str, _: Value) -> Option<SurfaceResult> {
        let leaked: &'static str = match path {
            "html.preview" => "html.preview",
            "pull_request.link" => "pull_request.link",
            "pull_request.list" => "pull_request.list",
            "pull_request.watch" => "pull_request.watch",
            "pull_request.unwatch" => "pull_request.unwatch",
            "pull_request.read" => "pull_request.read",
            "pull_request.checks" => "pull_request.checks",
            "pull_request.activity" => "pull_request.activity",
            "pull_request.action" => "pull_request.action",
            "pull_request.create" => {
                self.routes.lock().unwrap().push("pull_request.create");
                return Some(self.create_result.lock().unwrap().take()
                    .unwrap_or_else(|| SurfaceResult::ok(json!({}))));
            }
            "review_findings.record" => "review_findings.record",
            "review_findings.export" => "review_findings.export",
            "cloud.capabilities" => "cloud.capabilities",
            "cloud.preflight" => "cloud.preflight",
            "cloud.status" => "cloud.status",
            "cloud.start" => "cloud.start",
            "cloud.sleep" => "cloud.sleep",
            "cloud.wake" => "cloud.wake",
            "cloud.keep_awake" => "cloud.keep_awake",
            "cloud.raise_budget" => "cloud.raise_budget",
            "cloud.stop" => "cloud.stop",
            "computer_use.request" => "computer_use.request",
            "computer_use.update" => "computer_use.update",
            "queue.list" => "queue.list",
            "queue.read" => "queue.read",
            "queue.hold" => "queue.hold",
            "queue.edit" => "queue.edit",
            "queue.cancel" => "queue.cancel",
            "queue.reorder" => "queue.reorder",
            "queue.resume" => "queue.resume",
            "goal.pause" => "goal.pause",
            "goal.resume" => "goal.resume",
            "thread.side_chat.create" => "thread.side_chat.create",
            "thread.pre_compact_fork" => "thread.pre_compact_fork",
            "ssh.thread_launch" => "ssh.thread_launch",
            "project.secrets_check" => "project.secrets_check",
            "ssh.host_list" => "ssh.host_list",
            "ssh.host_status" => "ssh.host_status",
            "ssh.host_prepare" => "ssh.host_prepare",
            "ssh.host_add" => "ssh.host_add",
            "ssh.host_forget" => "ssh.host_forget",
            "repo.map" => "repo.map",
            "docs.search" => "docs.search",
            "docs.read" => "docs.read",
            "environment.read" => "environment.read",
            "environment.settings_schema" => "environment.settings_schema",
            "bot.list" => "bot.list",
            "bot.read" => "bot.read",
            "bot.create" => "bot.create",
            "bot.update" => "bot.update",
            "mcp_server.list" => "mcp_server.list",
            "mcp_server.status" => "mcp_server.status",
            "mcp.events" => "mcp.events",
            "workflow.run" => "workflow.run",
            "skill.list" => "skill.list",
            "skill.set_enabled" => "skill.set_enabled",
            "secret.list" => "secret.list",
            "secret.fetch" => "secret.fetch",
            "secret.locate_peer_vault" => "secret.locate_peer_vault",
            "channel.list" => "channel.list",
            "channel.status" => "channel.status",
            "control.find" => "control.find",
            "control.plan" => "control.plan",
            "control.run" => "control.run",
            "control.status" => "control.status",
            "control.undo" => "control.undo",
            "device.list" => "device.list",
            "device.open" => "device.open",
            "device.screenshot" => "device.screenshot",
            "device.close" => "device.close",
            "artifact.create" => "artifact.create",
            "artifact.update" => "artifact.update",
            "artifact.read" => "artifact.read",
            "artifact.list" => "artifact.list",
            "artifact.delete" => "artifact.delete",
            "artifact.rename" => "artifact.rename",
            "artifact.promote" => "artifact.promote",
            "process.run" => "process.run",
            "process.read" => "process.read",
            "process.list" => "process.list",
            "process.stop" => "process.stop",
            "server.start" => "server.start",
            "server.list" => "server.list",
            "server.open" => "server.open",
            "server.logs" => "server.logs",
            "server.restart" => "server.restart",
            "server.stop" => "server.stop",
            "server.stop_all" => "server.stop_all",
            "provider.add" => "provider.add",
            "provider.remove" => "provider.remove",
            "provider.install" => "provider.install",
            "provider.login" => "provider.login",
            "provider.auth_respond" => "provider.auth_respond",
            "provider.logout" => "provider.logout",
            "pen.phone_pairings" => "pen.phone_pairings",
            "pen.pair_machine" => "pen.pair_machine",
            "pen.unpair_machine" => "pen.unpair_machine",
            "pen.create_phone_invite" => "pen.create_phone_invite",
            "pen.answer_phone_pairing" => "pen.answer_phone_pairing",
            "pen.cancel_phone_invite" => "pen.cancel_phone_invite",
            "job.create" => "job.create",
            "job.list" => "job.list",
            "job.read" => "job.read",
            "job.stop_running" => "job.stop_running",
            "thread_group.create" => "thread_group.create",
            "thread_group.list" => "thread_group.list",
            "thread_group.read" => "thread_group.read",
            "thread_group.update" => "thread_group.update",
            "thread_group.delete" => "thread_group.delete",
            "thread_group.spawn" => "thread_group.spawn",
            "thread.force_stop" => "thread.force_stop",
            p if goat2_host_ports::board::BoardTool::from_path(p).is_some() => {
                goat2_host_ports::board::BoardTool::from_path(p).map_or("", |tool| tool.path())
            }
            _ => return None,
        };
        self.routes.lock().unwrap().push(leaked);
        if matches!(path, "secret.fetch" | "pen.create_phone_invite")
            && let Some(result) = self.create_result.lock().unwrap().take()
        {
            return Some(result);
        }
        Some(SurfaceResult::ok(json!({})))
    }
    async fn dispatch_part5(&self, _: &api::Caller, path: &str, _: Value) -> Option<SurfaceResult> {
        let leaked: &'static str = match path {
            "worktree.status" => "worktree.status",
            "worktree.handoff" => "worktree.handoff",
            "worktree.restore" => "worktree.restore",
            "project.clone" => "project.clone",
            "project.delete" => "project.delete",
            "thread.delete" => "thread.delete",
            "thread.delete_finished" => "thread.delete_finished",
            "thread.diff" => "thread.diff",
            "queue.promote_to_steer" => "queue.promote_to_steer",
            _ => return None,
        };
        self.routes.lock().unwrap().push(leaked);
        Some(SurfaceResult::ok(json!({})))
    }
}
