//! Initial argument decoding before keys are reserved.

use super::*;

pub(super) fn validate_decoding(path: &str, args: Value, e: &Value) -> Option<SurfaceResult> {
    let valid = match path {
        "screen.run" => {
            serde_json::from_value::<goat2_contracts::ScreenRunRequest>(args.clone()).map(|_| ())
        }
        "code.run" => {
            serde_json::from_value::<goat2_contracts::CodeRunRequest>(args.clone()).map(|_| ())
        }
        "thread.start" => {
            serde_json::from_value::<api::ThreadStartMcpInput>(args.clone()).map(|_| ())
        }
        "thread.launch" => {
            serde_json::from_value::<api::ThreadLaunchArgs>(args.clone()).map(|_| ())
        }
        "task.create" => serde_json::from_value::<api::TaskCreateArgs>(args.clone()).map(|_| ()),
        "thread.status" => {
            serde_json::from_value::<api::ThreadStatusCallArgs>(args.clone()).map(|_| ())
        }
        "origin.report" => {
            serde_json::from_value::<api::OriginReportArgs>(args.clone()).map(|_| ())
        }
        "artifact.pull" => {
            serde_json::from_value::<api::ArtifactPullArgs>(args.clone()).map(|_| ())
        }
        "artifact.push" => {
            serde_json::from_value::<api::ArtifactPushArgs>(args.clone()).map(|_| ())
        }
        "thread.fork" => serde_json::from_value::<api::ThreadForkArgs>(args.clone()).map(|_| ()),
        "thread.merge_back" => {
            serde_json::from_value::<api::ThreadMergeBackArgs>(args.clone()).map(|_| ())
        }
        "thread.organize" => {
            serde_json::from_value::<goat2_contracts::ThreadOrganizeInput>(args.clone()).map(|_| ())
        }
        "thread.resend" => {
            serde_json::from_value::<api::ThreadResendArgs>(args.clone()).map(|_| ())
        }
        "thread.send" => serde_json::from_value::<api::ThreadSendArgs>(args.clone()).map(|_| ()),
        "thread.send_attachments" => {
            serde_json::from_value::<api::ThreadSendAttachmentsArgs>(args.clone()).map(|_| ())
        }
        "attachment.prepare_upload" => {
            serde_json::from_value::<api::AttachmentPrepareUploadArgs>(args.clone()).map(|_| ())
        }
        "attachment.deliver" => {
            serde_json::from_value::<api::AttachmentDeliverArgs>(args.clone()).map(|_| ())
        }
        "attachment.pending_list" => {
            serde_json::from_value::<api::AttachmentPendingListArgs>(args.clone()).map(|_| ())
        }
        "attachment.discard" => {
            serde_json::from_value::<api::AttachmentDiscardArgs>(args.clone()).map(|_| ())
        }
        "workspace.list" => {
            serde_json::from_value::<api::WorkspaceListArgs>(args.clone()).map(|_| ())
        }
        "workspace.search" => {
            serde_json::from_value::<api::WorkspaceSearchArgs>(args.clone()).map(|_| ())
        }
        "workspace.write" => {
            serde_json::from_value::<api::WorkspaceWriteArgs>(args.clone()).map(|_| ())
        }
        "workspace.read" => {
            serde_json::from_value::<api::WorkspaceReadArgs>(args.clone()).map(|_| ())
        }
        "worktree.list" => {
            serde_json::from_value::<api::WorktreeListArgs>(args.clone()).map(|_| ())
        }
        "worktree.inventory" => {
            serde_json::from_value::<api::WorktreeInventoryArgs>(args.clone()).map(|_| ())
        }
        "worktree.remove" => {
            serde_json::from_value::<api::WorktreeRemoveArgs>(args.clone()).map(|_| ())
        }
        "worktree.cleanup" => {
            serde_json::from_value::<api::WorktreeCleanupArgs>(args.clone()).map(|_| ())
        }
        "project.list" => serde_json::from_value::<api::ProjectListArgs>(args.clone()).map(|_| ()),
        "provider.list" => {
            serde_json::from_value::<api::ProviderListArgs>(args.clone()).map(|_| ())
        }
        "provider.diagnose" => {
            serde_json::from_value::<api::ProviderDiagnoseArgs>(args.clone()).map(|_| ())
        }
        "provider.addable_list" => {
            serde_json::from_value::<api::ProviderAddableListArgs>(args.clone()).map(|_| ())
        }
        "terminal.list" => {
            serde_json::from_value::<api::TerminalListArgs>(args.clone()).map(|_| ())
        }
        "terminal.read" => {
            serde_json::from_value::<api::TerminalReadArgs>(args.clone()).map(|_| ())
        }
        "terminal.open" => {
            serde_json::from_value::<api::TerminalOpenArgs>(args.clone()).map(|_| ())
        }
        "terminal.write" => {
            serde_json::from_value::<api::TerminalWriteArgs>(args.clone()).map(|_| ())
        }
        "terminal.clear" | "terminal.restart" | "terminal.close" => {
            serde_json::from_value::<api::TerminalHandleKeyedArgs>(args.clone()).map(|_| ())
        }
        "device.list" => {
            serde_json::from_value::<device_dispatch::DeviceListArgs>(args.clone()).map(|_| ())
        }
        "device.open" => {
            serde_json::from_value::<device_dispatch::DeviceOpenArgs>(args.clone()).map(|_| ())
        }
        "device.screenshot" => {
            serde_json::from_value::<device_dispatch::DeviceScreenshotArgs>(args.clone())
                .map(|_| ())
        }
        "device.close" => {
            serde_json::from_value::<device_dispatch::DeviceCloseArgs>(args.clone()).map(|_| ())
        }
        "project.read" => {
            serde_json::from_value::<goat2_contracts::ProjectReadInput>(args.clone()).map(|_| ())
        }
        "project.create" => {
            serde_json::from_value::<api::ProjectCreateArgs>(args.clone()).map(|_| ())
        }
        "project.update" => {
            serde_json::from_value::<api::ProjectUpdateArgs>(args.clone()).map(|_| ())
        }
        "thread.read" => serde_json::from_value::<api::ThreadReadArgs>(args.clone()).map(|_| ()),
        "thread.turn_diff" => {
            serde_json::from_value::<api::ThreadTurnDiffArgs>(args.clone()).map(|_| ())
        }
        "thread.list" => serde_json::from_value::<api::ThreadListArgs>(args.clone()).map(|_| ()),
        "thread.wait" => serde_json::from_value::<api::ThreadWaitArgs>(args.clone()).map(|_| ()),
        "thread.replies_inbox" => {
            serde_json::from_value::<api::ThreadRepliesInboxArgs>(args.clone()).map(|_| ())
        }
        "mailbox.register" => {
            serde_json::from_value::<api::MailboxRegisterArgs>(args.clone()).map(|_| ())
        }
        "mailbox.send" => serde_json::from_value::<api::MailboxSendArgs>(args.clone()).map(|_| ()),
        "mailbox.read" => serde_json::from_value::<api::MailboxReadArgs>(args.clone()).map(|_| ()),
        "mailbox.wait" => serde_json::from_value::<api::MailboxWaitArgs>(args.clone()).map(|_| ()),
        "mailbox.close" => {
            serde_json::from_value::<api::MailboxCloseArgs>(args.clone()).map(|_| ())
        }
        "thread.stop" => serde_json::from_value::<api::ThreadStopArgs>(args.clone()).map(|_| ()),
        "thread.interrupt" => {
            serde_json::from_value::<api::ThreadInterruptArgs>(args.clone()).map(|_| ())
        }
        "thread.report_result" => {
            serde_json::from_value::<api::ReportResultArgs>(args.clone()).map(|_| ())
        }
        "user.send" => serde_json::from_value::<api::UserSendArgs>(args.clone()).map(|_| ()),
        "request.ask" => serde_json::from_value::<api::RequestAskArgs>(args.clone()).map(|_| ()),
        "html.render" => serde_json::from_value::<api::HtmlRenderArgs>(args.clone()).map(|_| ()),
        "handoff.create" => {
            serde_json::from_value::<goat2_contracts::RequestSecretInput>(args.clone()).map(|_| ())
        }
        "handoff.withdraw" => {
            serde_json::from_value::<api::HandoffWithdrawArgs>(args.clone()).map(|_| ())
        }
        "operation.read" => {
            serde_json::from_value::<operations::ReadArgs>(args.clone()).map(|_| ())
        }
        "operation.wait" => {
            serde_json::from_value::<operations::WaitArgs>(args.clone()).map(|_| ())
        }
        "operation.cancel" => {
            serde_json::from_value::<operations::CancelArgs>(args.clone()).map(|_| ())
        }
        "queued_run.start" => {
            serde_json::from_value::<api::QueuedRunStartArgs>(args.clone()).map(|_| ())
        }
        "host.status" => serde_json::from_value::<api::HostStatusArgs>(args.clone()).map(|_| ()),
        "environment.settings_read" => {
            serde_json::from_value::<api::EnvironmentSettingsReadArgs>(args.clone()).map(|_| ())
        }
        "environment.settings_update" => {
            serde_json::from_value::<api::EnvironmentSettingsUpdateArgs>(args.clone()).map(|_| ())
        }
        "environment.usage" => {
            serde_json::from_value::<api::EnvironmentUsageArgs>(args.clone()).map(|_| ())
        }
        "provider.set_enabled" => {
            serde_json::from_value::<api::ProviderSetEnabledArgs>(args.clone()).map(|_| ())
        }
        "provider.update" => {
            serde_json::from_value::<api::ProviderUpdateArgs>(args.clone()).map(|_| ())
        }
        "provider.set_default" => {
            serde_json::from_value::<api::ProviderSetDefaultArgs>(args.clone()).map(|_| ())
        }
        "provider.use" => serde_json::from_value::<api::ProviderUseArgs>(args.clone()).map(|_| ()),
        "provider.check" => {
            serde_json::from_value::<api::ProviderCheckArgs>(args.clone()).map(|_| ())
        }
        "provider.add" => serde_json::from_value::<
            goat2_host_ports::mcp::provider_lifecycle::ProviderAddArgs,
        >(args.clone())
        .map(|_| ()),
        "provider.remove" => serde_json::from_value::<
            goat2_host_ports::mcp::provider_lifecycle::ProviderRemoveArgs,
        >(args.clone())
        .map(|_| ()),
        "provider.install" => serde_json::from_value::<
            goat2_host_ports::mcp::provider_lifecycle::ProviderInstallArgs,
        >(args.clone())
        .map(|_| ()),
        "provider.login" => serde_json::from_value::<
            goat2_host_ports::mcp::provider_lifecycle::ProviderLoginArgs,
        >(args.clone())
        .map(|_| ()),
        "provider.auth_respond" => serde_json::from_value::<
            goat2_host_ports::mcp::provider_lifecycle::ProviderAuthRespondArgs,
        >(args.clone())
        .map(|_| ()),
        "provider.logout" => serde_json::from_value::<
            goat2_host_ports::mcp::provider_lifecycle::ProviderLogoutArgs,
        >(args.clone())
        .map(|_| ()),
        "pen.phone_pairings" => serde_json::from_value::<
            goat2_host_ports::mcp::pen_pairing::PenPhonePairingsArgs,
        >(args.clone())
        .map(|_| ()),
        "pen.pair_machine" => serde_json::from_value::<
            goat2_host_ports::mcp::pen_pairing::PenPairMachineArgs,
        >(args.clone())
        .map(|_| ()),
        "pen.unpair_machine" => serde_json::from_value::<
            goat2_host_ports::mcp::pen_pairing::PenUnpairMachineArgs,
        >(args.clone())
        .map(|_| ()),
        "pen.create_phone_invite" => serde_json::from_value::<
            goat2_host_ports::mcp::pen_pairing::PenCreatePhoneInviteArgs,
        >(args.clone())
        .map(|_| ()),
        "pen.answer_phone_pairing" => serde_json::from_value::<
            goat2_host_ports::mcp::pen_pairing::PenAnswerPhonePairingArgs,
        >(args.clone())
        .map(|_| ()),
        "pen.cancel_phone_invite" => serde_json::from_value::<
            goat2_host_ports::mcp::pen_pairing::PenCancelPhoneInviteArgs,
        >(args.clone())
        .map(|_| ()),
        "machine.status" => {
            serde_json::from_value::<api::MachineStatusArgs>(args.clone()).map(|_| ())
        }
        "machine.connect" => {
            serde_json::from_value::<api::MachineConnectArgs>(args.clone()).map(|_| ())
        }
        "machine.trust" => {
            serde_json::from_value::<api::MachineTrustArgs>(args.clone()).map(|_| ())
        }
        "machine.forget" => {
            serde_json::from_value::<api::MachineForgetArgs>(args.clone()).map(|_| ())
        }
        "machine.cordon" => {
            serde_json::from_value::<api::MachineCordonArgs>(args.clone()).map(|_| ())
        }
        "machine.uncordon" => {
            serde_json::from_value::<api::MachineUncordonArgs>(args.clone()).map(|_| ())
        }
        "machine.drain" => {
            serde_json::from_value::<api::MachineDrainArgs>(args.clone()).map(|_| ())
        }
        "machine.complete_drain" => {
            serde_json::from_value::<api::MachineCompleteDrainArgs>(args.clone()).map(|_| ())
        }
        "machine.hide" | "machine.unhide" => {
            serde_json::from_value::<api::MachineHideArgs>(args.clone()).map(|_| ())
        }
        "machine.decommission" => {
            serde_json::from_value::<api::MachineDecommissionArgs>(args.clone()).map(|_| ())
        }
        "machine.decommission_status" => {
            serde_json::from_value::<api::MachineDecommissionStatusArgs>(args.clone()).map(|_| ())
        }
        "machine.placement" => {
            serde_json::from_value::<api::MachinePlacementArgs>(args.clone()).map(|_| ())
        }
        "schedule.create" => {
            serde_json::from_value::<schedule::ScheduleCreateArgs>(args.clone()).map(|_| ())
        }
        "schedule.list" => {
            serde_json::from_value::<schedule::ScheduleListArgs>(args.clone()).map(|_| ())
        }
        "schedule.update" => {
            serde_json::from_value::<schedule::ScheduleUpdateArgs>(args.clone()).map(|_| ())
        }
        "schedule.delete" => {
            serde_json::from_value::<schedule::ScheduleDeleteArgs>(args.clone()).map(|_| ())
        }
        "schedule.run" => {
            serde_json::from_value::<schedule::ScheduleRunArgs>(args.clone()).map(|_| ())
        }
        "schedule.delivery_list" => {
            serde_json::from_value::<schedule::ScheduleDeliveryListArgs>(args.clone()).map(|_| ())
        }
        "schedule.test_filter" => {
            serde_json::from_value::<schedule::ScheduleTestFilterArgs>(args.clone()).map(|_| ())
        }
        "scheduler.status" => {
            serde_json::from_value::<schedule::SchedulerStatusArgs>(args.clone()).map(|_| ())
        }
        "appearance.theme_read" => {
            serde_json::from_value::<api::AppearanceThemeReadArgs>(args.clone()).map(|_| ())
        }
        "appearance.theme_set" => {
            serde_json::from_value::<goat2_contracts::AppearanceThemeSetInput>(args.clone())
                .map(|_| ())
        }
        "machine.color_set" => {
            serde_json::from_value::<goat2_contracts::MachineColorSetInput>(args.clone())
                .map(|_| ())
        }
        "thread.set_model" => {
            serde_json::from_value::<api::ThreadSetModelArgs>(args.clone()).map(|_| ())
        }
        _ if part5_ops::is_part5_path(path) => {
            if let Err(message) = part5_ops::validate(path, &args) {
                return Some(invalid_args(e, &args, message));
            }
            Ok(())
        }
        _ if artifacts::handles(path) => {
            if let Some(Err(message)) = artifacts::validate(path, &args) {
                return Some(invalid_args(e, &args, message));
            }
            Ok(())
        }
        _ if pending_request::handles(path) => {
            if let Some(Err(message)) = pending_request::validate(path, &args) {
                return Some(invalid_args(e, &args, message));
            }
            Ok(())
        }
        _ if super::super::media_gen::handles(path) => {
            if let Some(Err(message)) = super::super::media_gen::validate(path, &args) {
                return Some(invalid_args(e, &args, message));
            }
            Ok(())
        }
        _ => control_extended::validate(path, &args)
            .or_else(|| extra_dispatch::validate(path, &args))
            .unwrap_or(Ok(())),
    };
    if let Err(err) = valid {
        if sensitive_arguments(path) {
            return Some(invalid(e, "Invalid arguments for this operation.".into()));
        }
        let message = if path == "screen.run" {
            "invalid screen run arguments".into()
        } else if path == "code.run" {
            "invalid code run arguments".into()
        } else if goat2_host_ports::mcp::pen_pairing::handles(path) {
            goat2_host_ports::mcp::pen_pairing::scrub_pairing_secrets(&err.to_string())
        } else {
            api::with_model_shape_hint(path, &args, err.to_string())
        };
        return Some(invalid_args(e, &args, message));
    }
    None
}
