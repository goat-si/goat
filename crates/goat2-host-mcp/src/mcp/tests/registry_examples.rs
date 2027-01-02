/// Mirror of goat2-host-mcp-dispatch's private `project_secrets::SecretsCheckArgs` (the handler lives
/// beside the real host), used to decode the catalog example and check its field parity.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[allow(dead_code)] // reason: fields are only read back through serde in the parity checks
struct ProjectSecretsCheckArgs {
    project_id: String,
    #[serde(default)]
    member_id: Option<String>,
    #[serde(default)]
    host: Option<String>,
}

#[test]
fn registry_examples_decode() {
    for e in registry() {
        for example in e["examples"].as_array().unwrap() {
            let a = example["args"].clone();
            let decoded: Result<(), _> = match e["path"].as_str().unwrap() {
                "thread.fork" => serde_json::from_value::<api::ThreadForkArgs>(a).map(|_| ()),
                "thread.merge_back" => {
                    serde_json::from_value::<api::ThreadMergeBackArgs>(a).map(|_| ())
                }
                "thread.organize" => {
                    serde_json::from_value::<goat2_contracts::ThreadOrganizeInput>(a).map(|_| ())
                }
                "thread.start" => serde_json::from_value::<api::ThreadStartMcpInput>(a).map(|_| ()),
                "thread.launch" => serde_json::from_value::<api::ThreadLaunchArgs>(a).map(|_| ()),
                "task.create" => serde_json::from_value::<api::TaskCreateArgs>(a).map(|_| ()),
                "thread.status" => {
                    serde_json::from_value::<api::ThreadStatusCallArgs>(a).map(|_| ())
                }
                "origin.report" => serde_json::from_value::<api::OriginReportArgs>(a).map(|_| ()),
                "artifact.pull" => serde_json::from_value::<api::ArtifactPullArgs>(a).map(|_| ()),
                "artifact.push" => serde_json::from_value::<api::ArtifactPushArgs>(a).map(|_| ()),
                "memory.search" => serde_json::from_value::<api::MemorySearchArgs>(a).map(|_| ()),
                "memory.read" => serde_json::from_value::<api::MemoryReadArgs>(a).map(|_| ()),
                "memory.edit" => serde_json::from_value::<api::MemoryEditArgs>(a).map(|_| ()),
                "memory.remember" => {
                    serde_json::from_value::<api::MemoryRememberArgs>(a).map(|_| ())
                }
                "memory.forget" => serde_json::from_value::<api::MemoryForgetArgs>(a).map(|_| ()),
                "memory.source" => serde_json::from_value::<api::MemorySourceArgs>(a).map(|_| ()),
                "memory.status" => serde_json::from_value::<api::MemoryStatusArgs>(a).map(|_| ()),
                "thread.send" => serde_json::from_value::<api::ThreadSendArgs>(a).map(|_| ()),
                "worktree.list" => serde_json::from_value::<api::WorktreeListArgs>(a).map(|_| ()),
                "thread.send_attachments" => {
                    serde_json::from_value::<api::ThreadSendAttachmentsArgs>(a).map(|_| ())
                }
                "attachment.prepare_upload" => {
                    serde_json::from_value::<api::AttachmentPrepareUploadArgs>(a).map(|_| ())
                }
                "attachment.deliver" => {
                    serde_json::from_value::<api::AttachmentDeliverArgs>(a).map(|_| ())
                }
                "attachment.pending_list" => {
                    serde_json::from_value::<api::AttachmentPendingListArgs>(a).map(|_| ())
                }
                "attachment.discard" => {
                    serde_json::from_value::<api::AttachmentDiscardArgs>(a).map(|_| ())
                }
                "worktree.inventory" => {
                    serde_json::from_value::<api::WorktreeInventoryArgs>(a).map(|_| ())
                }
                "worktree.remove" => {
                    serde_json::from_value::<api::WorktreeRemoveArgs>(a).map(|_| ())
                }
                "worktree.cleanup" => {
                    serde_json::from_value::<api::WorktreeCleanupArgs>(a).map(|_| ())
                }
                "workspace.list" => serde_json::from_value::<api::WorkspaceListArgs>(a).map(|_| ()),
                "workspace.search" => {
                    serde_json::from_value::<api::WorkspaceSearchArgs>(a).map(|_| ())
                }
                "workspace.write" => {
                    serde_json::from_value::<api::WorkspaceWriteArgs>(a).map(|_| ())
                }
                "workspace.read" => serde_json::from_value::<api::WorkspaceReadArgs>(a).map(|_| ()),
                "project.list" => serde_json::from_value::<api::ProjectListArgs>(a).map(|_| ()),
                "provider.list" => serde_json::from_value::<api::ProviderListArgs>(a).map(|_| ()),
                "provider.diagnose" => {
                    serde_json::from_value::<api::ProviderDiagnoseArgs>(a).map(|_| ())
                }
                "provider.addable_list" => {
                    serde_json::from_value::<api::ProviderAddableListArgs>(a).map(|_| ())
                }
                "terminal.list" => serde_json::from_value::<api::TerminalListArgs>(a).map(|_| ()),
                "terminal.read" => serde_json::from_value::<api::TerminalReadArgs>(a).map(|_| ()),
                "terminal.open" => serde_json::from_value::<api::TerminalOpenArgs>(a).map(|_| ()),
                "terminal.write" => serde_json::from_value::<api::TerminalWriteArgs>(a).map(|_| ()),
                "terminal.clear" | "terminal.restart" | "terminal.close" => {
                    serde_json::from_value::<api::TerminalHandleKeyedArgs>(a).map(|_| ())
                }
                "project.read" => {
                    serde_json::from_value::<goat2_contracts::ProjectReadInput>(a).map(|_| ())
                }
                "project.secrets_check" => {
                    serde_json::from_value::<ProjectSecretsCheckArgs>(a).map(|_| ())
                }
                "project.create" => serde_json::from_value::<api::ProjectCreateArgs>(a).map(|_| ()),
                "project.update" => serde_json::from_value::<api::ProjectUpdateArgs>(a).map(|_| ()),
                "thread.read" => serde_json::from_value::<api::ThreadReadArgs>(a).map(|_| ()),
                "thread.turn_diff" => {
                    serde_json::from_value::<api::ThreadTurnDiffArgs>(a).map(|_| ())
                }
                "thread.list" => serde_json::from_value::<api::ThreadListArgs>(a).map(|_| ()),
                "thread.wait" => serde_json::from_value::<api::ThreadWaitArgs>(a).map(|_| ()),
                "thread.replies_inbox" => {
                    serde_json::from_value::<api::ThreadRepliesInboxArgs>(a).map(|_| ())
                }
                "job.create" => serde_json::from_value::<api::JobCreateArgs>(a).map(|_| ()),
                "job.list" => serde_json::from_value::<api::JobListArgs>(a).map(|_| ()),
                "job.read" => serde_json::from_value::<api::JobReadArgs>(a).map(|_| ()),
                "job.stop_running" => {
                    serde_json::from_value::<api::JobStopRunningArgs>(a).map(|_| ())
                }
                "mailbox.register" => {
                    serde_json::from_value::<api::MailboxRegisterArgs>(a).map(|_| ())
                }
                "mailbox.send" => serde_json::from_value::<api::MailboxSendArgs>(a).map(|_| ()),
                "mailbox.read" => serde_json::from_value::<api::MailboxReadArgs>(a).map(|_| ()),
                "mailbox.wait" => serde_json::from_value::<api::MailboxWaitArgs>(a).map(|_| ()),
                "mailbox.close" => serde_json::from_value::<api::MailboxCloseArgs>(a).map(|_| ()),
                "thread.stop" => serde_json::from_value::<api::ThreadStopArgs>(a).map(|_| ()),
                "thread.interrupt" => {
                    serde_json::from_value::<api::ThreadInterruptArgs>(a).map(|_| ())
                }
                "thread.resend" => serde_json::from_value::<api::ThreadResendArgs>(a).map(|_| ()),
                "queued_run.start" => {
                    serde_json::from_value::<api::QueuedRunStartArgs>(a).map(|_| ())
                }
                "host.status" => serde_json::from_value::<api::HostStatusArgs>(a).map(|_| ()),
                "host.diagnostics" => {
                    serde_json::from_value::<api::HostDiagnosticsArgs>(a).map(|_| ())
                }
                "environment.settings_read" => {
                    serde_json::from_value::<api::EnvironmentSettingsReadArgs>(a).map(|_| ())
                }
                "environment.settings_update" => {
                    serde_json::from_value::<api::EnvironmentSettingsUpdateArgs>(a).map(|_| ())
                }
                "environment.usage" => {
                    serde_json::from_value::<api::EnvironmentUsageArgs>(a).map(|_| ())
                }
                "provider.set_enabled" => {
                    serde_json::from_value::<api::ProviderSetEnabledArgs>(a).map(|_| ())
                }
                "provider.update" => {
                    serde_json::from_value::<api::ProviderUpdateArgs>(a).map(|_| ())
                }
                "provider.set_default" => {
                    serde_json::from_value::<api::ProviderSetDefaultArgs>(a).map(|_| ())
                }
                "provider.use" => serde_json::from_value::<api::ProviderUseArgs>(a).map(|_| ()),
                "provider.check" => serde_json::from_value::<api::ProviderCheckArgs>(a).map(|_| ()),
                "provider.add" => serde_json::from_value::<
                    goat2_host_ports::mcp::provider_lifecycle::ProviderAddArgs,
                >(a)
                .map(|_| ()),
                "provider.remove" => serde_json::from_value::<
                    goat2_host_ports::mcp::provider_lifecycle::ProviderRemoveArgs,
                >(a)
                .map(|_| ()),
                "provider.install" => serde_json::from_value::<
                    goat2_host_ports::mcp::provider_lifecycle::ProviderInstallArgs,
                >(a)
                .map(|_| ()),
                "provider.login" => serde_json::from_value::<
                    goat2_host_ports::mcp::provider_lifecycle::ProviderLoginArgs,
                >(a)
                .map(|_| ()),
                "provider.auth_respond" => serde_json::from_value::<
                    goat2_host_ports::mcp::provider_lifecycle::ProviderAuthRespondArgs,
                >(a)
                .map(|_| ()),
                "provider.logout" => serde_json::from_value::<
                    goat2_host_ports::mcp::provider_lifecycle::ProviderLogoutArgs,
                >(a)
                .map(|_| ()),
                "pen.phone_pairings" => serde_json::from_value::<
                    goat2_host_ports::mcp::pen_pairing::PenPhonePairingsArgs,
                >(a)
                .map(|_| ()),
                "pen.pair_machine" => serde_json::from_value::<
                    goat2_host_ports::mcp::pen_pairing::PenPairMachineArgs,
                >(a)
                .map(|_| ()),
                "pen.unpair_machine" => serde_json::from_value::<
                    goat2_host_ports::mcp::pen_pairing::PenUnpairMachineArgs,
                >(a)
                .map(|_| ()),
                "pen.create_phone_invite" => serde_json::from_value::<
                    goat2_host_ports::mcp::pen_pairing::PenCreatePhoneInviteArgs,
                >(a)
                .map(|_| ()),
                "pen.answer_phone_pairing" => serde_json::from_value::<
                    goat2_host_ports::mcp::pen_pairing::PenAnswerPhonePairingArgs,
                >(a)
                .map(|_| ()),
                "pen.cancel_phone_invite" => serde_json::from_value::<
                    goat2_host_ports::mcp::pen_pairing::PenCancelPhoneInviteArgs,
                >(a)
                .map(|_| ()),
                "machine.status" => serde_json::from_value::<api::MachineStatusArgs>(a).map(|_| ()),
                "machine.connect" => {
                    serde_json::from_value::<api::MachineConnectArgs>(a).map(|_| ())
                }
                "machine.trust" => serde_json::from_value::<api::MachineTrustArgs>(a).map(|_| ()),
                "machine.forget" => serde_json::from_value::<api::MachineForgetArgs>(a).map(|_| ()),
                "machine.cordon" => serde_json::from_value::<api::MachineCordonArgs>(a).map(|_| ()),
                "machine.uncordon" => {
                    serde_json::from_value::<api::MachineUncordonArgs>(a).map(|_| ())
                }
                "machine.drain" => serde_json::from_value::<api::MachineDrainArgs>(a).map(|_| ()),
                "machine.complete_drain" => {
                    serde_json::from_value::<api::MachineCompleteDrainArgs>(a).map(|_| ())
                }
                "machine.hide" | "machine.unhide" => {
                    serde_json::from_value::<api::MachineHideArgs>(a).map(|_| ())
                }
                "machine.decommission" => {
                    serde_json::from_value::<api::MachineDecommissionArgs>(a).map(|_| ())
                }
                "machine.decommission_status" => {
                    serde_json::from_value::<api::MachineDecommissionStatusArgs>(a).map(|_| ())
                }
                "machine.placement" => {
                    serde_json::from_value::<api::MachinePlacementArgs>(a).map(|_| ())
                }
                "thread.report_result" => {
                    serde_json::from_value::<api::ReportResultArgs>(a).map(|_| ())
                }
                "user.send" => serde_json::from_value::<api::UserSendArgs>(a).map(|_| ()),
                "request.ask" => serde_json::from_value::<api::RequestAskArgs>(a).map(|_| ()),
                "screen.run" => {
                    serde_json::from_value::<goat2_contracts::ScreenRunRequest>(a).map(|_| ())
                }
                "code.run" => {
                    serde_json::from_value::<goat2_contracts::CodeRunRequest>(a).map(|_| ())
                }
                "html.render" => serde_json::from_value::<api::HtmlRenderArgs>(a)
                    .map(|a| assert_eq!(a.check(), Ok(()))),
                "html.list" => serde_json::from_value::<api::HtmlListArgs>(a).map(|_| ()),
                "html.preview" => {
                    serde_json::from_value::<crate::html_render::preview::PreviewArgs>(a)
                        .map(|_| ())
                }
                "handoff.create" => {
                    serde_json::from_value::<goat2_contracts::RequestSecretInput>(a).map(|_| ())
                }
                "handoff.withdraw" => {
                    serde_json::from_value::<api::HandoffWithdrawArgs>(a).map(|_| ())
                }
                "decision.list" => {
                    serde_json::from_value::<crate::bot::decisions::DecisionListArgs>(a).map(|_| ())
                }
                "decision.read" => {
                    serde_json::from_value::<crate::bot::decisions::DecisionReadArgs>(a).map(|_| ())
                }
                "decision.answer" => {
                    serde_json::from_value::<goat2_contracts::DecisionAnswerInput>(a).map(|_| ())
                }
                "decision.escalate" => {
                    serde_json::from_value::<goat2_contracts::DecisionEscalateInput>(a).map(|_| ())
                }
                "bot.notes_read" => serde_json::from_value::<api::BotNotesReadArgs>(a).map(|_| ()),
                "bot.wait_until" => serde_json::from_value::<api::BotWaitUntilArgs>(a).map(|_| ()),
                "bot.list_waits" => serde_json::from_value::<api::BotListWaitsArgs>(a).map(|_| ()),
                "bot.cancel_wait" => {
                    serde_json::from_value::<api::BotCancelWaitArgs>(a).map(|_| ())
                }
                "bot.propose" => serde_json::from_value::<api::BotProposeArgs>(a).map(|_| ()),
                "bot.proposals" => serde_json::from_value::<api::BotProposalsArgs>(a).map(|_| ()),
                "bot.notes_change" => {
                    serde_json::from_value::<api::BotNotesChangeArgs>(a).map(|_| ())
                }
                "bot.proactive_update" => {
                    serde_json::from_value::<api::BotProactiveUpdateArgs>(a).map(|_| ())
                }
                "operation.read" => serde_json::from_value::<operations::ReadArgs>(a).map(|_| ()),
                "operation.wait" => serde_json::from_value::<operations::WaitArgs>(a).map(|_| ()),
                "operation.cancel" => {
                    serde_json::from_value::<operations::CancelArgs>(a).map(|_| ())
                }
                "schedule.create" => serde_json::from_value::<schedule::ScheduleCreateArgs>(a)
                    .map(|a| assert_eq!(schedule::validate_create(&a), Ok(()))),
                "schedule.list" => serde_json::from_value::<schedule::ScheduleListArgs>(a)
                    .map(|a| assert_eq!(schedule::validate_list(&a), Ok(()))),
                "schedule.update" => serde_json::from_value::<schedule::ScheduleUpdateArgs>(a)
                    .map(|a| assert_eq!(schedule::validate_update(&a), Ok(()))),
                "schedule.delete" => serde_json::from_value::<schedule::ScheduleDeleteArgs>(a)
                    .map(|a| assert_eq!(schedule::validate_delete(&a), Ok(()))),
                "schedule.run" => serde_json::from_value::<schedule::ScheduleRunArgs>(a)
                    .map(|a| assert_eq!(schedule::validate_run(&a), Ok(()))),
                "schedule.delivery_list" => {
                    serde_json::from_value::<schedule::ScheduleDeliveryListArgs>(a)
                        .map(|a| assert_eq!(schedule::validate_delivery_list(&a), Ok(())))
                }
                "schedule.test_filter" => {
                    serde_json::from_value::<schedule::ScheduleTestFilterArgs>(a)
                        .map(|a| assert_eq!(schedule::validate_test_filter(&a), Ok(())))
                }
                "scheduler.status" => {
                    serde_json::from_value::<schedule::SchedulerStatusArgs>(a).map(|_| ())
                }
                "decision.request" => {
                    serde_json::from_value::<api::DecisionRequestArgs>(a).map(|_| ())
                }
                "task.read" => serde_json::from_value::<api::TaskReadArgs>(a).map(|_| ()),
                "task.cancel" => serde_json::from_value::<api::TaskCancelArgs>(a).map(|_| ()),
                "thread.search" => serde_json::from_value::<api::ThreadSearchArgs>(a).map(|_| ()),
                "thread.unwatch" => serde_json::from_value::<api::ThreadUnwatchArgs>(a).map(|_| ()),
                "pull_request.link" => {
                    serde_json::from_value::<extra_dispatch::PullRequestLinkArgs>(a).map(|_| ())
                }
                "pull_request.list" => {
                    serde_json::from_value::<extra_dispatch::PullRequestListArgs>(a).map(|_| ())
                }
                "pull_request.watch" => {
                    serde_json::from_value::<extra_dispatch::PullRequestWatchArgs>(a).map(|_| ())
                }
                "pull_request.unwatch" => {
                    serde_json::from_value::<extra_dispatch::PullRequestUnwatchArgs>(a).map(|_| ())
                }
                "pull_request.read" => {
                    serde_json::from_value::<extra_dispatch::PullRequestReadArgs>(a).map(|_| ())
                }
                "pull_request.checks" => {
                    serde_json::from_value::<extra_dispatch::PullRequestChecksArgs>(a).map(|_| ())
                }
                "pull_request.activity" => {
                    serde_json::from_value::<extra_dispatch::PullRequestActivityArgs>(a).map(|_| ())
                }
                "pull_request.action" => {
                    serde_json::from_value::<goat2_contracts::PullRequestActionMcpInput>(a)
                        .map(|_| ())
                }
                "pull_request.create" => {
                    serde_json::from_value::<goat2_contracts::PullRequestCreateMcpInput>(a)
                        .map(|_| ())
                }
                "review_findings.record" => {
                    serde_json::from_value::<goat2_contracts::ReviewFindingsRecordMcpInput>(a)
                        .map(|_| ())
                }
                p if goat2_host_ports::mcp::cloud::handles(p) => {
                    goat2_host_ports::mcp::cloud::step(p, &a)
                        .expect("a cloud path")
                        .map(|_| ())
                }
                "review_findings.export" => {
                    serde_json::from_value::<extra_dispatch::ReviewFindingsExportArgs>(a)
                        .map(|_| ())
                }
                "computer_use.request" => {
                    serde_json::from_value::<extra_dispatch::ComputerUseRequestArgs>(a).map(|_| ())
                }
                "computer_use.update" => {
                    serde_json::from_value::<extra_dispatch::ComputerUseUpdateArgs>(a).map(|_| ())
                }
                "browser.export_state" => {
                    serde_json::from_value::<extra_dispatch::BrowserExportStateArgs>(a).map(|_| ())
                }
                "browser.import_state" => {
                    serde_json::from_value::<extra_dispatch::BrowserImportStateArgs>(a).map(|_| ())
                }
                "queue.list" => {
                    serde_json::from_value::<extra_dispatch::QueueListArgs>(a).map(|_| ())
                }
                "queue.read" => {
                    serde_json::from_value::<extra_dispatch::QueueReadArgs>(a).map(|_| ())
                }
                "queue.hold" => {
                    serde_json::from_value::<extra_dispatch::QueueHoldArgs>(a).map(|_| ())
                }
                "queue.edit" => {
                    serde_json::from_value::<extra_dispatch::QueueEditArgs>(a).map(|_| ())
                }
                "queue.cancel" => {
                    serde_json::from_value::<extra_dispatch::QueueCancelArgs>(a).map(|_| ())
                }
                "queue.reorder" => {
                    serde_json::from_value::<extra_dispatch::QueueReorderArgs>(a).map(|_| ())
                }
                "queue.resume" => {
                    serde_json::from_value::<extra_dispatch::QueueResumeArgs>(a).map(|_| ())
                }
                "goal.pause" => {
                    serde_json::from_value::<extra_dispatch::GoalPauseArgs>(a).map(|_| ())
                }
                "goal.resume" => {
                    serde_json::from_value::<extra_dispatch::GoalResumeArgs>(a).map(|_| ())
                }
                "thread.side_chat.create" => {
                    serde_json::from_value::<extra_dispatch::ThreadSideChatCreateArgs>(a)
                        .map(|_| ())
                }
                "thread.pre_compact_fork" => {
                    serde_json::from_value::<extra_dispatch::ThreadPreCompactForkArgs>(a)
                        .map(|_| ())
                }
                "ssh.thread_launch" => {
                    serde_json::from_value::<extra_dispatch::SshThreadLaunchArgs>(a).map(|_| ())
                }
                "ssh.host_list" => {
                    serde_json::from_value::<extra_dispatch::SshHostListArgs>(a).map(|_| ())
                }
                "ssh.host_status" => {
                    serde_json::from_value::<extra_dispatch::SshHostStatusArgs>(a).map(|_| ())
                }
                "ssh.host_prepare" => {
                    serde_json::from_value::<extra_dispatch::SshHostPrepareArgs>(a).map(|_| ())
                }
                "ssh.host_add" => {
                    serde_json::from_value::<extra_dispatch::SshHostAddArgs>(a).map(|_| ())
                }
                "ssh.host_forget" => {
                    serde_json::from_value::<extra_dispatch::SshHostForgetArgs>(a).map(|_| ())
                }
                "appearance.theme_read" => {
                    serde_json::from_value::<api::AppearanceThemeReadArgs>(a).map(|_| ())
                }
                "appearance.theme_set" => {
                    serde_json::from_value::<goat2_contracts::AppearanceThemeSetInput>(a)
                        .map(|_| ())
                }
                "machine.color_set" => {
                    serde_json::from_value::<goat2_contracts::MachineColorSetInput>(a).map(|_| ())
                }
                "repo.map" => {
                    serde_json::from_value::<goat2_host_ports::mcp::repo_map::RepoMapArgs>(a)
                        .map(|_| ())
                }
                "docs.search" => serde_json::from_value::<docs::DocsSearchArgs>(a).map(|_| ()),
                "docs.read" => serde_json::from_value::<docs::DocsReadArgs>(a).map(|_| ()),
                "environment.read" => {
                    serde_json::from_value::<environment::EnvironmentReadArgs>(a).map(|_| ())
                }
                "environment.settings_schema" => {
                    serde_json::from_value::<control_extended::EnvironmentSettingsSchemaArgs>(a)
                        .map(|_| ())
                }
                "bot.list" => {
                    serde_json::from_value::<control_extended::BotListArgs>(a).map(|_| ())
                }
                "bot.read" => {
                    serde_json::from_value::<control_extended::BotReadArgs>(a).map(|_| ())
                }
                "bot.create" => {
                    serde_json::from_value::<control_extended::BotCreateArgs>(a).map(|_| ())
                }
                "bot.update" => {
                    serde_json::from_value::<control_extended::BotUpdateArgs>(a).map(|_| ())
                }
                "mcp_server.list" => {
                    serde_json::from_value::<control_extended::McpServerListArgs>(a).map(|_| ())
                }
                "mcp_server.status" => {
                    serde_json::from_value::<control_extended::McpServerStatusArgs>(a).map(|_| ())
                }
                "mcp.events" => {
                    serde_json::from_value::<control_extended::McpEventsArgs>(a).map(|_| ())
                }
                "workflow.run" => {
                    serde_json::from_value::<control_extended::WorkflowRunArgs>(a).map(|_| ())
                }
                "skill.list" => {
                    serde_json::from_value::<control_extended::SkillListArgs>(a).map(|_| ())
                }
                "skill.set_enabled" => {
                    serde_json::from_value::<control_extended::SkillSetEnabledArgs>(a).map(|_| ())
                }
                "secret.list" => {
                    serde_json::from_value::<control_extended::SecretListArgs>(a).map(|_| ())
                }
                "secret.fetch" => {
                    serde_json::from_value::<control_extended::SecretFetchArgs>(a).map(|_| ())
                }
                "secret.set" | "secret.create" | "secret.rotate" => {
                    serde_json::from_value::<control_extended::SecretSaveArgs>(a).map(|_| ())
                }
                "secret.update" => {
                    serde_json::from_value::<control_extended::SecretUpdateArgs>(a).map(|_| ())
                }
                "secret.restore_previous_password" => serde_json::from_value::<
                    control_extended::SecretRestorePreviousPasswordArgs,
                >(a)
                .map(|_| ()),
                "secret.prepare_fill" => {
                    serde_json::from_value::<control_extended::SecretPrepareFillArgs>(a).map(|_| ())
                }
                "secret.enroll_totp" => {
                    serde_json::from_value::<control_extended::SecretEnrollTotpArgs>(a).map(|_| ())
                }
                "secret.delete" => {
                    serde_json::from_value::<control_extended::SecretDeleteArgs>(a).map(|_| ())
                }
                "secret.locate_peer_vault" => serde_json::from_value::<
                    goat2_host_ports::mcp::remote_vault::LocatePeerVaultArgs,
                >(a)
                .map(|_| ()),
                "channel.list" => {
                    serde_json::from_value::<control_extended::ChannelListArgs>(a).map(|_| ())
                }
                path if goat2_host_ports::mcp::control_plane::handles(path) => {
                    assert_eq!(goat2_host_ports::mcp::control_plane::problem(path, &a), None);
                    Ok(())
                }
                "channel.status" => {
                    serde_json::from_value::<control_extended::ChannelStatusArgs>(a).map(|_| ())
                }
                "worktree.status" => {
                    serde_json::from_value::<part5_ops::WorktreeStatusArgs>(a).map(|_| ())
                }
                "worktree.handoff" => {
                    serde_json::from_value::<part5_ops::WorktreeHandoffArgs>(a).map(|_| ())
                }
                "worktree.restore" => {
                    serde_json::from_value::<part5_ops::WorktreeRestoreArgs>(a).map(|_| ())
                }
                "project.clone" => {
                    serde_json::from_value::<part5_ops::ProjectCloneArgs>(a).map(|_| ())
                }
                "project.delete" => {
                    serde_json::from_value::<part5_ops::ProjectDeleteArgs>(a).map(|_| ())
                }
                "thread.delete" => {
                    serde_json::from_value::<part5_ops::ThreadDeleteArgs>(a).map(|_| ())
                }
                "thread.delete_finished" => {
                    serde_json::from_value::<part5_ops::ThreadDeleteFinishedArgs>(a).map(|_| ())
                }
                "thread.diff" => serde_json::from_value::<part5_ops::ThreadDiffArgs>(a).map(|_| ()),
                "queue.promote_to_steer" => {
                    serde_json::from_value::<part5_ops::QueuePromoteToSteerArgs>(a).map(|_| ())
                }
                "device.list" => {
                    serde_json::from_value::<device_dispatch::DeviceListArgs>(a).map(|_| ())
                }
                "device.open" => {
                    serde_json::from_value::<device_dispatch::DeviceOpenArgs>(a).map(|_| ())
                }
                "device.screenshot" => {
                    serde_json::from_value::<device_dispatch::DeviceScreenshotArgs>(a).map(|_| ())
                }
                "device.close" => {
                    serde_json::from_value::<device_dispatch::DeviceCloseArgs>(a).map(|_| ())
                }
                "artifact.create" => {
                    serde_json::from_value::<artifacts::ArtifactCreateArgs>(a).map(|_| ())
                }
                "artifact.update" => {
                    serde_json::from_value::<artifacts::ArtifactUpdateArgs>(a).map(|_| ())
                }
                "artifact.read" => {
                    serde_json::from_value::<artifacts::ArtifactReadArgs>(a).map(|_| ())
                }
                "goat_apps.discover" => {
                    serde_json::from_value::<goat_apps::DiscoverArgs>(a).map(|_| ())
                }
                "goat_apps.list" => serde_json::from_value::<goat_apps::ListArgs>(a).map(|_| ()),
                "goat_apps.manage" => {
                    serde_json::from_value::<goat_apps::ManageArgs>(a).map(|_| ())
                }
                "artifact.list" => {
                    serde_json::from_value::<artifacts::ArtifactListArgs>(a).map(|_| ())
                }
                "artifact.delete" => {
                    serde_json::from_value::<artifacts::ArtifactDeleteArgs>(a).map(|_| ())
                }
                "artifact.rename" => {
                    serde_json::from_value::<artifacts::ArtifactRenameArgs>(a).map(|_| ())
                }
                "artifact.promote" => {
                    serde_json::from_value::<artifacts::ArtifactPromoteArgs>(a).map(|_| ())
                }
                "storage.usage" => serde_json::from_value::<api::StorageUsageArgs>(a).map(|_| ()),
                "thread.set_model" => {
                    serde_json::from_value::<api::ThreadSetModelArgs>(a).map(|_| ())
                }
                "storage.clean" => serde_json::from_value::<api::StorageCleanArgs>(a)
                    .map_err(|e| e.to_string())
                    .and_then(|a| a.check())
                    .map_err(|e| serde_json::Error::io(std::io::Error::other(e))),
                "pending_request.list" => {
                    serde_json::from_value::<pending_request::PendingRequestListArgs>(a).map(|_| ())
                }
                "pending_request.read" => {
                    serde_json::from_value::<pending_request::PendingRequestReadArgs>(a).map(|_| ())
                }
                "pending_request.respond" => {
                    serde_json::from_value::<pending_request::PendingRequestRespondArgs>(a)
                        .map(|_| ())
                }
                "media.generate_image" => {
                    serde_json::from_value::<goat2_contracts::MediaGenerateImageArgs>(a).map(|_| ())
                }
                "media.edit_image" => {
                    serde_json::from_value::<goat2_contracts::MediaEditImageArgs>(a).map(|_| ())
                }
                "media.generate_video" => {
                    serde_json::from_value::<goat2_contracts::MediaGenerateVideoArgs>(a).map(|_| ())
                }
                "process.run" => {
                    serde_json::from_value::<extra_dispatch::ProcessRunArgs>(a).map(|_| ())
                }
                "process.read" => {
                    serde_json::from_value::<extra_dispatch::ProcessReadArgs>(a).map(|_| ())
                }
                "process.list" => {
                    serde_json::from_value::<extra_dispatch::ProcessListArgs>(a).map(|_| ())
                }
                "process.stop" => {
                    serde_json::from_value::<extra_dispatch::ProcessStopArgs>(a).map(|_| ())
                }
                "server.start" => {
                    serde_json::from_value::<extra_dispatch::ServerStartArgs>(a).map(|_| ())
                }
                "server.list" => {
                    serde_json::from_value::<extra_dispatch::ServerListArgs>(a).map(|_| ())
                }
                "server.open" => {
                    serde_json::from_value::<extra_dispatch::ServerOpenArgs>(a).map(|_| ())
                }
                "server.logs" => {
                    serde_json::from_value::<extra_dispatch::ServerLogsArgs>(a).map(|_| ())
                }
                "server.restart" | "server.stop" => {
                    serde_json::from_value::<extra_dispatch::ServerWriteArgs>(a).map(|_| ())
                }
                "server.stop_all" => {
                    serde_json::from_value::<extra_dispatch::ServerStopAllArgs>(a).map(|_| ())
                }
                // Thread groups and force stop (P15-6, #5674): goat2-contracts owns the inputs.
                "thread_group.create" => {
                    serde_json::from_value::<goat2_contracts::ThreadGroupCreateInput>(a).map(|_| ())
                }
                "thread_group.list" => {
                    serde_json::from_value::<goat2_contracts::ThreadGroupListInput>(a).map(|_| ())
                }
                "thread_group.read" => {
                    serde_json::from_value::<goat2_contracts::ThreadGroupReadInput>(a).map(|_| ())
                }
                "thread_group.update" => {
                    serde_json::from_value::<goat2_contracts::ThreadGroupUpdateInput>(a).map(|_| ())
                }
                "thread_group.delete" => {
                    serde_json::from_value::<goat2_contracts::ThreadGroupDeleteInput>(a).map(|_| ())
                }
                "thread_group.spawn" => {
                    serde_json::from_value::<goat2_contracts::ThreadGroupSpawnInput>(a).map(|_| ())
                }
                "thread.force_stop" => {
                    serde_json::from_value::<goat2_contracts::ThreadForceStopInput>(a).map(|_| ())
                }
                "board.read" => {
                    serde_json::from_value::<goat2_contracts::BoardReadInput>(a).map(|_| ())
                }
                "board.post" => {
                    serde_json::from_value::<goat2_contracts::BoardPostInput>(a).map(|_| ())
                }
                "board.wait" => {
                    serde_json::from_value::<goat2_contracts::BoardWaitInput>(a).map(|_| ())
                }
                "board.ack" => {
                    serde_json::from_value::<goat2_contracts::BoardAckInput>(a).map(|_| ())
                }
                "board.channel" => {
                    serde_json::from_value::<goat2_contracts::BoardChannelInput>(a).map(|_| ())
                }
                "board.members" => {
                    serde_json::from_value::<goat2_contracts::BoardMembersInput>(a).map(|_| ())
                }
                "board.join" => {
                    serde_json::from_value::<goat2_contracts::BoardJoinInput>(a).map(|_| ())
                }
                "board.leave" => {
                    serde_json::from_value::<goat2_contracts::BoardLeaveInput>(a).map(|_| ())
                }
                "board.plan.read" => {
                    serde_json::from_value::<goat2_contracts::BoardPlanReadInput>(a).map(|_| ())
                }
                "board.plan.update" => {
                    serde_json::from_value::<goat2_contracts::BoardPlanUpdateInput>(a).map(|_| ())
                }
                // These meta tools use JSON values directly instead of dedicated serde types; the
                // Slack and Discord tools are decoded by goat2-host-channels behind McpHost.
                p if matches!(p, "surface.describe" | "surface.call")
                    || goat2_contracts::SlackToolTier::of_path(p).is_some()
                    || goat2_contracts::is_discord_tool_path(p)
                    || goat2_contracts::is_telegram_tool_path(p)
                    || p.starts_with("connector.") =>
                {
                    let validator = jsonschema::validator_for(&e["inputSchema"]).unwrap();
                    assert!(
                        validator.is_valid(&a),
                        "{}: {:?}",
                        e["path"],
                        validator.validate(&a)
                    );
                    Ok(())
                }
                path => panic!("no example decoder for {path}"),
            };
            assert!(decoded.is_ok(), "{}: {decoded:?}", e["path"]);
        }
    }
}

#[tokio::test]
async fn bot_proposal_paths_dispatch_through_mcp() {
    let (url, host) = serve().await;
    let created = call(
        &url,
        "good",
        "goat_call",
        json!({"path":"bot.propose", "args":{
            "name":"Helper", "purpose":"Help", "reason":"Useful", "clientRequestId":"proposal-1"
        }}),
    )
    .await;
    assert_eq!(created["status"], "ok", "{created}");
    let listed = call(
        &url,
        "good",
        "goat_call",
        json!({"path":"bot.proposals", "args":{"clientRequestId":"proposal-1"}}),
    )
    .await;
    assert_eq!(listed["status"], "ok", "{listed}");
    for path in ["bot.propose", "bot.proposals"] {
        let described = call(&url, "good", "goat_describe", json!({"path":path})).await;
        assert_eq!(described["value"]["entry"]["available"]["now"], false);
        assert!(
            described["value"]["entry"]["available"]["reason"]
                .as_str()
                .is_some()
        );
    }
    let routes = host.routes.lock().unwrap();
    assert!(routes.contains(&"bot.propose"));
    assert!(routes.contains(&"bot.proposals"));
}

/// thread.send names only the modes this build knows: an unknown one (`queue`, P0 "An invalid
/// send argument locks a thread until GOAT restarts") is `invalid_params` naming the argument,
/// never reaches the host and never quotes the value back.
#[tokio::test]
async fn thread_send_refuses_an_unknown_mode_before_dispatch() {
    let (url, host) = serve().await;
    for mode in [json!("queue"), json!("Steer"), json!(""), json!(1)] {
        let before = host.routes.lock().unwrap().len();
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path": "thread.send", "args": {"threadId": "t", "text": "hi", "mode": mode}}),
        )
        .await;
        assert_eq!(
            result["error"]["reason"], "invalid_params",
            "{mode}: {result}"
        );
        assert_eq!(
            result["error"]["details"]["argument"], "mode",
            "{mode}: {result}"
        );
        assert!(
            !result["error"]["message"]
                .as_str()
                .unwrap()
                .contains("queue"),
            "{result}"
        );
        assert_eq!(
            host.routes.lock().unwrap().len(),
            before,
            "{mode} reached the host"
        );
    }
    for mode in ["steer", "followup", "collect", "interrupt"] {
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path": "thread.send", "args": {"threadId": "t", "text": "hi", "mode": mode}}),
        )
        .await;
        assert!(result.get("error").is_none(), "{mode}: {result}");
    }
    assert_eq!(
        host.routes
            .lock()
            .unwrap()
            .iter()
            .filter(|r| **r == "thread.send")
            .count(),
        4
    );
}

/// Project reads refuse out-of-range pages before the host runs, and reach the host with host
/// (another machine answers them, owner directive 2026-12-09); creating a project stays local.
#[tokio::test]
async fn project_reads_refuse_bad_pages_before_dispatch_and_route_host() {
    let (url, host) = serve().await;
    for (path, args) in [
        ("project.list", json!({"limit": 0})),
        ("project.list", json!({"limit": 101})),
        ("project.list", json!({"detail": "bogus"})),
        ("project.list", json!({"bogus": 1})),
        ("thread.list", json!({"detail": "bogus"})),
        ("thread.search", json!({"query": "x", "detail": "bogus"})),
        ("project.read", json!({})),
    ] {
        let before = host.routes.lock().unwrap().len();
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path": path, "args": args}),
        )
        .await;
        assert_eq!(
            result["error"]["reason"], "invalid_params",
            "{path} {args}: {result}"
        );
        assert_eq!(
            host.routes.lock().unwrap().len(),
            before,
            "{path} {args} reached the host"
        );
    }
    for (path, args) in [
        ("project.list", json!({"host": "mac-studio"})),
        (
            "project.read",
            json!({"projectId": "p", "host": "mac-studio"}),
        ),
    ] {
        let before = host.routes.lock().unwrap().len();
        let _ = call(
            &url,
            "good",
            "goat_call",
            json!({"path": path, "args": args}),
        )
        .await;
        assert_eq!(
            host.routes.lock().unwrap().len(),
            before + 1,
            "{path} {args} must reach the host, which routes it to that machine"
        );
    }
    let result = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "project.create", "args": {"workspaceRoot": "/tmp/x", "clientRequestId": "k", "host": "mac-studio"}}),
    )
    .await;
    assert_eq!(result["error"]["reason"], "invalid_params", "{result}");
}
