//! Signatures, the Plan/brain fences and the handler dispatch ([dispatch], [run_handler]);
//! moved out of `mcp/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// The path with its required arguments and some optional ones: the `pinned` ones when given, else the
/// first `max_optional`. "..." says there are more.
pub(super) fn compact_signature(e: &Value, max_optional: usize, pinned: Option<&[&str]>) -> String {
    let schema = &e["inputSchema"];
    let required = schema["required"].as_array();
    let mut s = format!("({}", e["path"].as_str().unwrap_or(""));
    if let Some(props) = schema["properties"].as_object() {
        let mut optional_shown = 0usize;
        let mut optional_omitted = false;
        for k in props.keys() {
            let needed = required.is_some_and(|r| r.contains(&json!(k)));
            let listed = pinned.map_or(optional_shown < max_optional, |keys| {
                keys.contains(&k.as_str())
            });
            if needed || listed {
                s.push_str(&format!(" :{k}{}", if needed { "" } else { "?" }));
                if !needed {
                    optional_shown += 1;
                }
            } else {
                optional_omitted = true;
            }
        }
        if optional_omitted {
            s.push_str(" ...");
        }
    }
    s.push(')');
    s
}
macro_rules! decode {
    ($args:expr,$entry:expr,$ty:ty) => {
        match serde_json::from_value::<$ty>($args.clone()) {
            Ok(v) => v,
            Err(e) => return invalid_args($entry, &$args, e.to_string()),
        }
    };
}
/// Returns `true` when a thread in read-only Plan mode is allowed to reach `path`.
/// Every registry `effect == "read"` path is allowed; among non-read paths only the read-only
/// QuickJS batch container (`code.run`, whose inner `goat.call`s re-enter `Service::call` and
/// hit this guard), non-mutating user questions/reports ([PLAN_MODE_ASK_REPORT_PATHS]), and
/// child-delegation paths (which enforce Plan-mode inheritance and refuse escalation with
/// `interaction_mode_escalation_denied`) may proceed. `decision.request` opens a durable
/// decision card and stays fenced (W2-A S3-01). Every other `write` and `destructive` path
/// (including `screen.run`,
/// `computer_use.*`, `terminal.{open,write,clear,restart,close}`, `workspace.write`, `worktree.*`
/// mutations, `thread.{send,merge_back,...}`, `pull_request.link`, `html.render`,
/// `bot.notes_change`, etc.) is hard-refused with `plan_mode_read_only`.
pub fn plan_mode_allows_path(path: &str, entry: &Value) -> bool {
    if path == "html.preview" {
        return false;
    }
    if entry["effect"].as_str() == Some("read") {
        return true;
    }
    PLAN_MODE_ASK_REPORT_PATHS.contains(&path)
        || matches!(
            path,
            "code.run" | "thread.start" | "task.create" | "thread.launch" | "thread.fork"
        )
}

/// Non-mutating ask/report paths a Plan thread keeps under either Plan detector: a Plan child
/// must still be able to ask the person and report its result to its parent.
pub(super) const PLAN_MODE_ASK_REPORT_PATHS: &[&str] = &[
    "request.ask",
    "handoff.withdraw",
    "decision.escalate",
    "origin.report",
    "thread.report_result",
    "user.send",
];

/// Whether the router asks [api::McpHost::brain_fence] before `path`: every registry entry whose
/// `effect` is not `read` (`write` and `destructive`, and an entry with no effect at all), except
/// the two containers whose inner calls each come back through the router (`code.run`,
/// `surface.call`).
pub fn brain_fenced_path(path: &str, entry: &Value) -> bool {
    !matches!(path, "code.run" | "surface.call") && entry["effect"].as_str() != Some("read")
}

/// Runs one handler: the brain fence again right before it (after authorization, which may wait
/// on a person, and key reservation), and a gated handler inside its brain deadline.
pub(super) async fn dispatch(
    service: &Service,
    caller: &api::Caller,
    screen_capable: bool,
    code_mode_exposed: bool,
    path: &str,
    args: Value,
    e: &Value,
) -> SurfaceResult {
    let result = dispatch_fenced(
        service,
        caller,
        screen_capable,
        code_mode_exposed,
        path,
        args,
        e,
    )
    .await;
    // Reads of threads and tasks return their answers. Other reads may name a thread and show none
    // of its content.
    if (path.starts_with("thread.") || path.starts_with("task."))
        && e.get("effect").and_then(Value::as_str) == Some("read")
        && let SurfaceResult::Ok { value, .. } = &result
    {
        service.host.note_read_result(caller, value);
    }
    result
}

async fn dispatch_fenced(
    service: &Service,
    caller: &api::Caller,
    screen_capable: bool,
    code_mode_exposed: bool,
    path: &str,
    args: Value,
    e: &Value,
) -> SurfaceResult {
    let host = service.host.as_ref();
    if brain_fenced_path(path, e) {
        if let Err(refused) = host.brain_fence(caller, path).await {
            return refused;
        }
        match host.brain_deadline(caller) {
            Err(refused) => return refused,
            Ok(None) => {}
            Ok(Some(deadline)) => {
                return goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
                    .scope(
                        deadline,
                        run_handler(
                            service,
                            caller,
                            screen_capable,
                            code_mode_exposed,
                            path,
                            args,
                            e,
                        ),
                    )
                    .await;
            }
        }
    }
    run_handler(
        service,
        caller,
        screen_capable,
        code_mode_exposed,
        path,
        args,
        e,
    )
    .await
}

async fn run_handler(
    service: &Service,
    caller: &api::Caller,
    screen_capable: bool,
    code_mode_exposed: bool,
    path: &str,
    args: Value,
    e: &Value,
) -> SurfaceResult {
    let host = service.host.as_ref();
    // A remote surface path with `host` naming another machine runs there (devlog
    // 2026-12-09-symmetric-remote-host-mcp-parity-slice2.md); its key and gates ran here already.
    if let Some(remote) = host.surface_remote(caller, path, &args).await {
        return remote;
    }
    if let Some(blocked) =
        crate::teleport::guard_mcp_write_for_split_brain(host, caller, path, &args)
    {
        return blocked;
    }
    match path {
        "screen.run" => {
            let request = match serde_json::from_value::<goat2_contracts::ScreenRunRequest>(args) {
                Ok(request) => request,
                Err(_) => return invalid(e, "invalid screen run arguments".into()),
            };
            host.screen_run(caller, request, screen_capable).await
        }
        "operation.read" => {
            let a = decode!(args, e, operations::ReadArgs);
            service
                .operations
                .read(caller.thread_id.as_str(), &a.operation_id)
                .await
        }
        "operation.wait" => {
            let a = decode!(args, e, operations::WaitArgs);
            service
                .operations
                .wait(caller.thread_id.as_str(), &a.operation_id, a.timeout_ms)
                .await
        }
        "operation.cancel" => {
            let a = decode!(args, e, operations::CancelArgs);
            let keys = service.keys();
            service
                .operations
                .cancel(&keys, caller.thread_id.as_str(), &a)
                .await
        }
        "thread.start" => {
            // C5-41: the host clamps a wait above 60000 ms, never refuses it.
            host.thread_start(caller, decode!(args, e, api::ThreadStartMcpInput))
                .await
        }
        "thread.launch" => {
            host.thread_launch(caller, decode!(args, e, api::ThreadLaunchArgs))
                .await
        }
        "task.create" => {
            host.task_create(caller, decode!(args, e, api::TaskCreateArgs))
                .await
        }
        "thread.status" => {
            host.thread_status(caller, decode!(args, e, api::ThreadStatusArgs))
                .await
        }
        "origin.report" => {
            host.origin_report(caller, decode!(args, e, api::OriginReportArgs))
                .await
        }
        "artifact.pull" => {
            host.artifact_pull(caller, decode!(args, e, api::ArtifactPullArgs))
                .await
        }
        "artifact.push" => {
            host.artifact_push(caller, decode!(args, e, api::ArtifactPushArgs))
                .await
        }
        "memory.search" => {
            host.memory_search(caller, decode!(args, e, api::MemorySearchArgs))
                .await
        }
        "memory.read" => {
            host.memory_read(caller, decode!(args, e, api::MemoryReadArgs))
                .await
        }
        "memory.edit" => {
            host.memory_edit(caller, decode!(args, e, api::MemoryEditArgs))
                .await
        }
        "memory.remember" => {
            host.memory_remember(caller, decode!(args, e, api::MemoryRememberArgs))
                .await
        }
        "memory.forget" => {
            host.memory_forget(caller, decode!(args, e, api::MemoryForgetArgs))
                .await
        }
        "memory.source" => {
            host.memory_source(caller, decode!(args, e, api::MemorySourceArgs))
                .await
        }
        "memory.status" => {
            host.memory_status(caller, decode!(args, e, api::MemoryStatusArgs))
                .await
        }
        "schedule.create" => {
            host.schedule_create(caller, decode!(args, e, schedule::ScheduleCreateArgs))
                .await
        }
        "schedule.list" => {
            host.schedule_list(caller, decode!(args, e, schedule::ScheduleListArgs))
                .await
        }
        "schedule.update" => {
            host.schedule_update(caller, decode!(args, e, schedule::ScheduleUpdateArgs))
                .await
        }
        "schedule.delete" => {
            host.schedule_delete(caller, decode!(args, e, schedule::ScheduleDeleteArgs))
                .await
        }
        "schedule.run" => {
            host.schedule_run(caller, decode!(args, e, schedule::ScheduleRunArgs))
                .await
        }
        "schedule.delivery_list" => {
            host.schedule_delivery_list(
                caller,
                decode!(args, e, schedule::ScheduleDeliveryListArgs),
            )
            .await
        }
        "schedule.test_filter" => {
            host.schedule_test_filter(caller, decode!(args, e, schedule::ScheduleTestFilterArgs))
                .await
        }
        "scheduler.status" => {
            host.scheduler_status(caller, decode!(args, e, schedule::SchedulerStatusArgs))
                .await
        }
        "thread.fork" => {
            host.thread_fork(caller, decode!(args, e, api::ThreadForkArgs))
                .await
        }
        "thread.merge_back" => {
            host.thread_merge_back(caller, decode!(args, e, api::ThreadMergeBackArgs))
                .await
        }
        "thread.interrupt" => {
            host.thread_interrupt(caller, decode!(args, e, api::ThreadInterruptArgs))
                .await
        }
        "thread.organize" => {
            host.thread_organize(
                caller,
                decode!(args, e, goat2_contracts::ThreadOrganizeInput),
            )
            .await
        }
        "thread.set_model" => {
            host.thread_set_model(caller, decode!(args, e, api::ThreadSetModelArgs))
                .await
        }
        "thread.resend" => {
            host.thread_resend(caller, decode!(args, e, api::ThreadResendArgs))
                .await
        }
        "thread.send" => {
            host.thread_send(caller, decode!(args, e, api::ThreadSendArgs))
                .await
        }
        "thread.send_attachments" => {
            host.thread_send_attachments(caller, decode!(args, e, api::ThreadSendAttachmentsArgs))
                .await
        }
        "attachment.prepare_upload" => {
            host.attachment_prepare_upload(
                caller,
                decode!(args, e, api::AttachmentPrepareUploadArgs),
            )
            .await
        }
        "attachment.deliver" => {
            host.attachment_deliver(caller, decode!(args, e, api::AttachmentDeliverArgs))
                .await
        }
        "attachment.pending_list" => {
            host.attachment_pending_list(caller, decode!(args, e, api::AttachmentPendingListArgs))
                .await
        }
        "attachment.discard" => {
            host.attachment_discard(caller, decode!(args, e, api::AttachmentDiscardArgs))
                .await
        }
        "workspace.list" => {
            host.workspace_list(caller, decode!(args, e, api::WorkspaceListArgs))
                .await
        }
        "workspace.search" => {
            host.workspace_search(caller, decode!(args, e, api::WorkspaceSearchArgs))
                .await
        }
        "workspace.write" => {
            host.workspace_write(caller, decode!(args, e, api::WorkspaceWriteArgs))
                .await
        }
        "workspace.read" => {
            host.workspace_read(caller, decode!(args, e, api::WorkspaceReadArgs))
                .await
        }
        "worktree.list" => {
            host.worktree_list(caller, decode!(args, e, api::WorktreeListArgs))
                .await
        }
        "worktree.inventory" => {
            host.worktree_inventory(caller, decode!(args, e, api::WorktreeInventoryArgs))
                .await
        }
        "worktree.remove" => {
            host.worktree_remove(caller, decode!(args, e, api::WorktreeRemoveArgs))
                .await
        }
        "worktree.cleanup" => {
            host.worktree_cleanup(caller, decode!(args, e, api::WorktreeCleanupArgs))
                .await
        }
        "project.list" => {
            host.project_list(caller, decode!(args, e, api::ProjectListArgs))
                .await
        }
        "provider.list" => {
            let mut a = decode!(args, e, api::ProviderListArgs);
            a.search = a.search.map(|s| s.trim().to_owned());
            host.provider_list(caller, a).await
        }
        "provider.diagnose" => {
            host.provider_diagnose(caller, decode!(args, e, api::ProviderDiagnoseArgs))
                .await
        }
        "provider.addable_list" => {
            host.provider_addable_list(caller, decode!(args, e, api::ProviderAddableListArgs))
                .await
        }
        "terminal.list" => {
            host.terminal_list(caller, decode!(args, e, api::TerminalListArgs))
                .await
        }
        "terminal.read" => {
            host.terminal_read(caller, decode!(args, e, api::TerminalReadArgs))
                .await
        }
        "terminal.open" => {
            host.terminal_open(caller, decode!(args, e, api::TerminalOpenArgs))
                .await
        }
        "terminal.write" => {
            host.terminal_write(caller, decode!(args, e, api::TerminalWriteArgs))
                .await
        }
        "terminal.clear" => {
            host.terminal_clear(caller, decode!(args, e, api::TerminalHandleKeyedArgs))
                .await
        }
        "terminal.restart" => {
            host.terminal_restart(caller, decode!(args, e, api::TerminalHandleKeyedArgs))
                .await
        }
        "terminal.close" => {
            host.terminal_close(caller, decode!(args, e, api::TerminalHandleKeyedArgs))
                .await
        }
        "device.list" => device_dispatch::dispatch(service, caller, "device.list", args, e).await,
        "device.open" => device_dispatch::dispatch(service, caller, "device.open", args, e).await,
        "device.screenshot" => {
            device_dispatch::dispatch(service, caller, "device.screenshot", args, e).await
        }
        "device.close" => device_dispatch::dispatch(service, caller, "device.close", args, e).await,
        "project.read" => {
            host.project_read(caller, decode!(args, e, goat2_contracts::ProjectReadInput))
                .await
        }
        "project.create" => {
            host.project_create(caller, decode!(args, e, api::ProjectCreateArgs))
                .await
        }
        "project.update" => {
            host.project_update(caller, decode!(args, e, api::ProjectUpdateArgs))
                .await
        }
        "thread.read" => {
            let decoded = decode!(args, e, api::ThreadReadArgs);
            let _permit = service.history_reads.acquire().await.ok();
            host.thread_read(caller, decoded).await
        }
        "thread.turn_diff" => {
            host.thread_turn_diff(caller, decode!(args, e, api::ThreadTurnDiffArgs))
                .await
        }
        "thread.list" => {
            let decoded = decode!(args, e, api::ThreadListArgs);
            let _permit = service.history_reads.acquire().await.ok();
            host.thread_list(caller, decoded).await
        }
        "thread.replies_inbox" => {
            host.thread_replies_inbox(caller, decode!(args, e, api::ThreadRepliesInboxArgs))
                .await
        }
        "mailbox.register" => {
            host.mailbox_register(caller, decode!(args, e, api::MailboxRegisterArgs))
                .await
        }
        "mailbox.send" => {
            host.mailbox_send(caller, decode!(args, e, api::MailboxSendArgs))
                .await
        }
        "mailbox.read" => {
            host.mailbox_read(caller, decode!(args, e, api::MailboxReadArgs))
                .await
        }
        "mailbox.wait" => {
            let a = decode!(args, e, api::MailboxWaitArgs);
            if a.timeout_ms.is_some_and(|n| n == 0 || n > 25_000) {
                return invalid(e, "timeoutMs must be between 1 and 25000".into());
            }
            let wait_ms = a.timeout_ms.unwrap_or(20_000);
            let guard =
                std::time::Duration::from_millis(wait_ms) + std::time::Duration::from_secs(10);
            match tokio::time::timeout(guard, host.mailbox_wait(caller, a)).await {
                Ok(result) => result,
                Err(_) => SurfaceResult::err(
                    ErrorCode::Timeout,
                    "wait_timeout",
                    "Mailbox wait exceeded its time limit",
                    true,
                ),
            }
        }
        "mailbox.close" => {
            host.mailbox_close(caller, decode!(args, e, api::MailboxCloseArgs))
                .await
        }
        "thread.wait" => {
            let a = decode!(args, e, api::ThreadWaitArgs);
            if a.timeout_ms.is_some_and(|n| n > 60000) {
                return invalid(e, "timeoutMs exceeds 60000".into());
            }
            let remote =
                a.host.is_some() || host.thread_wait_uses_remote_host(caller, &a.thread_id);
            let guard = thread_wait_guard_for(&a, remote);
            match tokio::time::timeout(guard, host.thread_wait(caller, a)).await {
                Ok(result) => result,
                Err(_) => SurfaceResult::err(
                    ErrorCode::Timeout,
                    "wait_timeout",
                    "Thread wait exceeded its time limit",
                    true,
                ),
            }
        }
        "thread.stop" => {
            host.thread_stop(caller, decode!(args, e, api::ThreadStopArgs))
                .await
        }
        "thread.report_result" => {
            host.report_result(caller, decode!(args, e, api::ReportResultArgs))
                .await
        }
        "user.send" => {
            host.user_send(caller, decode!(args, e, api::UserSendArgs))
                .await
        }
        "request.ask" => {
            let a = decode!(args, e, api::RequestAskArgs);
            if a.kind == api::AskKind::Decision && a.options.is_empty() {
                return invalid(e, "decision requires options".into());
            }
            if let Err(message) = crate::bot::asks::check(&a) {
                return invalid(e, message);
            }
            host.request_ask(caller, a).await
        }
        "decision.list" => {
            host.decision_list(
                caller,
                decode!(args, e, crate::bot::decisions::DecisionListArgs),
            )
            .await
        }
        "decision.read" => {
            host.decision_read(
                caller,
                decode!(args, e, crate::bot::decisions::DecisionReadArgs),
            )
            .await
        }
        "decision.answer" => {
            host.decision_answer(
                caller,
                decode!(args, e, goat2_contracts::DecisionAnswerInput),
            )
            .await
        }
        "decision.escalate" => {
            host.decision_escalate(
                caller,
                decode!(args, e, goat2_contracts::DecisionEscalateInput),
            )
            .await
        }
        "surface.describe" => describe_with_proposals(
            &args,
            caller,
            screen_capable,
            code_mode_exposed,
            &describe::Switches::resolve(host, Some(caller)).await,
        ),
        "html.list" => {
            host.html_list(caller, decode!(args, e, api::HtmlListArgs))
                .await
        }
        "html.render" => {
            host.html_render(caller, decode!(args, e, api::HtmlRenderArgs))
                .await
        }
        "bot.notes_read" => {
            host.bot_notes_read(caller, decode!(args, e, api::BotNotesReadArgs))
                .await
        }
        "bot.wait_until" => {
            host.bot_wait_until(caller, decode!(args, e, api::BotWaitUntilArgs))
                .await
        }
        "bot.list_waits" => {
            host.bot_list_waits(caller, decode!(args, e, api::BotListWaitsArgs))
                .await
        }
        "bot.cancel_wait" => {
            host.bot_cancel_wait(caller, decode!(args, e, api::BotCancelWaitArgs))
                .await
        }
        "bot.propose" => {
            host.bot_propose(caller, decode!(args, e, api::BotProposeArgs))
                .await
        }
        "bot.proposals" => {
            host.bot_proposals(caller, decode!(args, e, api::BotProposalsArgs))
                .await
        }
        "bot.notes_change" => {
            host.bot_notes_change(caller, decode!(args, e, api::BotNotesChangeArgs))
                .await
        }
        "bot.proactive_update" => {
            host.bot_proactive_update(caller, decode!(args, e, api::BotProactiveUpdateArgs))
                .await
        }
        "handoff.create" => {
            host.handoff_create(
                caller,
                decode!(args, e, goat2_contracts::RequestSecretInput),
            )
            .await
        }
        "handoff.withdraw" => {
            host.handoff_withdraw(caller, decode!(args, e, api::HandoffWithdrawArgs))
                .await
        }
        "queued_run.start" => {
            host.queued_run_start(caller, decode!(args, e, api::QueuedRunStartArgs))
                .await
        }
        "host.status" => {
            host.mcp_host_status(caller, decode!(args, e, api::HostStatusArgs))
                .await
        }
        "host.diagnostics" => {
            host.mcp_host_diagnostics(caller, decode!(args, e, api::HostDiagnosticsArgs))
                .await
        }
        "storage.usage" => storage_ops::usage(host, decode!(args, e, api::StorageUsageArgs)).await,
        "storage.clean" => {
            storage_ops::clean(host, caller, decode!(args, e, api::StorageCleanArgs)).await
        }
        "environment.settings_read" => {
            host.environment_settings_read(
                caller,
                decode!(args, e, api::EnvironmentSettingsReadArgs),
            )
            .await
        }
        "environment.settings_update" => {
            host.environment_settings_update(
                caller,
                decode!(args, e, api::EnvironmentSettingsUpdateArgs),
            )
            .await
        }
        "environment.usage" => {
            host.environment_usage(caller, decode!(args, e, api::EnvironmentUsageArgs))
                .await
        }
        "provider.set_enabled" => {
            host.provider_set_enabled(caller, decode!(args, e, api::ProviderSetEnabledArgs))
                .await
        }
        "provider.update" => {
            host.provider_update(caller, decode!(args, e, api::ProviderUpdateArgs))
                .await
        }
        "provider.set_default" => {
            host.provider_set_default(caller, decode!(args, e, api::ProviderSetDefaultArgs))
                .await
        }
        "provider.use" => {
            host.provider_use(caller, decode!(args, e, api::ProviderUseArgs))
                .await
        }
        "provider.check" => {
            host.provider_check(caller, decode!(args, e, api::ProviderCheckArgs))
                .await
        }
        p if goat2_host_ports::mcp::provider_lifecycle::handles(p)
            || goat2_host_ports::mcp::pen_pairing::handles(p)
            || goat2_host_ports::mcp::goat_apps::handles(p) =>
        {
            match host.dispatch_extra(caller, p, args).await {
                Some(result) => result,
                None => SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_supported",
                    format!("{p} is not supported on this host"),
                    false,
                ),
            }
        }
        "machine.status" => {
            host.machine_status(caller, decode!(args, e, api::MachineStatusArgs))
                .await
        }
        "machine.connect" => {
            host.machine_connect(caller, decode!(args, e, api::MachineConnectArgs))
                .await
        }
        "machine.trust" => {
            host.machine_trust(caller, decode!(args, e, api::MachineTrustArgs))
                .await
        }
        "machine.forget" => {
            host.machine_forget(caller, decode!(args, e, api::MachineForgetArgs))
                .await
        }
        "machine.cordon" => {
            host.machine_cordon(caller, decode!(args, e, api::MachineCordonArgs))
                .await
        }
        "machine.uncordon" => {
            host.machine_uncordon(caller, decode!(args, e, api::MachineUncordonArgs))
                .await
        }
        "machine.drain" => {
            host.machine_drain(caller, decode!(args, e, api::MachineDrainArgs))
                .await
        }
        "machine.complete_drain" => {
            host.machine_complete_drain(caller, decode!(args, e, api::MachineCompleteDrainArgs))
                .await
        }
        "machine.hide" => {
            host.machine_hide(caller, decode!(args, e, api::MachineHideArgs))
                .await
        }
        "machine.unhide" => {
            host.machine_unhide(caller, decode!(args, e, api::MachineHideArgs))
                .await
        }
        "machine.decommission" => {
            host.machine_decommission(caller, decode!(args, e, api::MachineDecommissionArgs))
                .await
        }
        "machine.decommission_status" => {
            host.machine_decommission_status(
                caller,
                decode!(args, e, api::MachineDecommissionStatusArgs),
            )
            .await
        }
        "machine.placement" => {
            host.machine_placement(caller, decode!(args, e, api::MachinePlacementArgs))
                .await
        }
        "appearance.theme_read" => {
            host.appearance_theme_read(caller, decode!(args, e, api::AppearanceThemeReadArgs))
                .await
        }
        "appearance.theme_set" => {
            host.appearance_theme_set(
                caller,
                decode!(args, e, goat2_contracts::AppearanceThemeSetInput),
            )
            .await
        }
        "machine.color_set" => {
            host.machine_color_set(
                caller,
                decode!(args, e, goat2_contracts::MachineColorSetInput),
            )
            .await
        }
        // A Slack tool the host's Slack gate holds back (not connected, opt-in off, no allowlisted
        // channel or user token) is refused here, after every fence, also when called by name.
        _ if goat2_contracts::SlackToolTier::of_path(path).is_some() => {
            let gate = host.slack_tool_gate(Some(caller));
            match goat2_contracts::SlackToolTier::of_path(path).and_then(|t| gate.refusal(t)) {
                Some(no) => SurfaceResult::err(ErrorCode::Unavailable, no.code, no.message, false),
                None => host.slack_tool(caller, path, args).await,
            }
        }
        // Gate both native channel groups on a usable managed binding or BYOB credential.
        _ if goat2_contracts::is_discord_tool_path(path) => {
            match host.discord_tool_gate().refusal() {
                Some(no) => SurfaceResult::err(ErrorCode::Unavailable, no.code, no.message, false),
                None => host.discord_tool(caller, path, args).await,
            }
        }
        _ if goat2_contracts::is_telegram_tool_path(path) => {
            match host.telegram_tool_gate().refusal() {
                Some(no) => SurfaceResult::err(ErrorCode::Unavailable, no.code, no.message, false),
                None => host.telegram_tool(caller, path, args).await,
            }
        }
        _ if path.starts_with("connector.") => host.connector_tool(caller, path, args).await,
        _ if part5_ops::is_part5_path(path) => {
            part5_ops::dispatch(service, caller, path, args, e).await
        }
        _ if pending_request::handles(path) => {
            pending_request::dispatch(host, caller, path, args).await
        }
        _ if artifacts::handles(path) => artifacts::dispatch(service, caller, path, args).await,
        _ if media_gen::handles(path) => media_gen::dispatch(service, caller, path, args).await,
        _ => {
            if control_extended::handles(path) {
                control_extended::dispatch(service, caller, path, args, e)
                    .await
                    .unwrap_or_else(|| {
                        SurfaceResult::err(
                            ErrorCode::InvalidRequest,
                            "unknown_path",
                            "Unknown path",
                            false,
                        )
                    })
            } else if let Some(result) =
                extra_dispatch::dispatch(service, caller, path, args, e).await
            {
                result
            } else {
                SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "unknown_path",
                    "Unknown path",
                    false,
                )
            }
        }
    }
}
