//! Initial argument decoding before keys are reserved.

use goat2_host_ports::mcp::{pen_pairing, provider_lifecycle};
use serde::de::DeserializeOwned;

use super::*;

fn check_decode<T: DeserializeOwned>(args: &Value) -> Result<(), serde_json::Error> {
    T::deserialize(args).map(|_| ())
}

pub(super) fn validate_decoding(path: &str, args: Value, e: &Value) -> Option<SurfaceResult> {
    let valid = match path {
        "screen.run" => check_decode::<goat2_contracts::ScreenRunRequest>(&args),
        "code.run" => check_decode::<goat2_contracts::CodeRunRequest>(&args),
        "thread.start" => check_decode::<api::ThreadStartMcpInput>(&args),
        "thread.launch" => check_decode::<api::ThreadLaunchArgs>(&args),
        "task.create" => check_decode::<api::TaskCreateArgs>(&args),
        "thread.status" => check_decode::<api::ThreadStatusCallArgs>(&args),
        "origin.report" => check_decode::<api::OriginReportArgs>(&args),
        "artifact.pull" => check_decode::<api::ArtifactPullArgs>(&args),
        "artifact.push" => check_decode::<api::ArtifactPushArgs>(&args),
        "thread.fork" => check_decode::<api::ThreadForkArgs>(&args),
        "thread.merge_back" => check_decode::<api::ThreadMergeBackArgs>(&args),
        "thread.organize" => check_decode::<goat2_contracts::ThreadOrganizeInput>(&args),
        "thread.resend" => check_decode::<api::ThreadResendArgs>(&args),
        "thread.send" => check_decode::<api::ThreadSendArgs>(&args),
        "thread.send_attachments" => check_decode::<api::ThreadSendAttachmentsArgs>(&args),
        "attachment.prepare_upload" => check_decode::<api::AttachmentPrepareUploadArgs>(&args),
        "attachment.deliver" => check_decode::<api::AttachmentDeliverArgs>(&args),
        "attachment.pending_list" => check_decode::<api::AttachmentPendingListArgs>(&args),
        "attachment.discard" => check_decode::<api::AttachmentDiscardArgs>(&args),
        "workspace.list" => check_decode::<api::WorkspaceListArgs>(&args),
        "workspace.search" => check_decode::<api::WorkspaceSearchArgs>(&args),
        "workspace.write" => check_decode::<api::WorkspaceWriteArgs>(&args),
        "workspace.read" => check_decode::<api::WorkspaceReadArgs>(&args),
        "worktree.list" => check_decode::<api::WorktreeListArgs>(&args),
        "worktree.inventory" => check_decode::<api::WorktreeInventoryArgs>(&args),
        "worktree.remove" => check_decode::<api::WorktreeRemoveArgs>(&args),
        "worktree.cleanup" => check_decode::<api::WorktreeCleanupArgs>(&args),
        "project.list" => check_decode::<api::ProjectListArgs>(&args),
        "provider.list" => check_decode::<api::ProviderListArgs>(&args),
        "provider.diagnose" => check_decode::<api::ProviderDiagnoseArgs>(&args),
        "provider.addable_list" => check_decode::<api::ProviderAddableListArgs>(&args),
        "terminal.list" => check_decode::<api::TerminalListArgs>(&args),
        "terminal.read" => check_decode::<api::TerminalReadArgs>(&args),
        "terminal.open" => check_decode::<api::TerminalOpenArgs>(&args),
        "terminal.write" => check_decode::<api::TerminalWriteArgs>(&args),
        "terminal.clear" | "terminal.restart" | "terminal.close" => {
            check_decode::<api::TerminalHandleKeyedArgs>(&args)
        }
        "device.list" => check_decode::<device_dispatch::DeviceListArgs>(&args),
        "device.open" => check_decode::<device_dispatch::DeviceOpenArgs>(&args),
        "device.screenshot" => check_decode::<device_dispatch::DeviceScreenshotArgs>(&args),
        "device.close" => check_decode::<device_dispatch::DeviceCloseArgs>(&args),
        "project.read" => check_decode::<goat2_contracts::ProjectReadInput>(&args),
        "project.create" => check_decode::<api::ProjectCreateArgs>(&args),
        "project.update" => check_decode::<api::ProjectUpdateArgs>(&args),
        "thread.read" => check_decode::<api::ThreadReadArgs>(&args),
        "thread.turn_diff" => check_decode::<api::ThreadTurnDiffArgs>(&args),
        "thread.list" => check_decode::<api::ThreadListArgs>(&args),
        "thread.wait" => check_decode::<api::ThreadWaitArgs>(&args),
        "thread.replies_inbox" => check_decode::<api::ThreadRepliesInboxArgs>(&args),
        "mailbox.register" => check_decode::<api::MailboxRegisterArgs>(&args),
        "mailbox.send" => check_decode::<api::MailboxSendArgs>(&args),
        "mailbox.read" => check_decode::<api::MailboxReadArgs>(&args),
        "mailbox.wait" => check_decode::<api::MailboxWaitArgs>(&args),
        "mailbox.close" => check_decode::<api::MailboxCloseArgs>(&args),
        "thread.stop" => check_decode::<api::ThreadStopArgs>(&args),
        "thread.interrupt" => check_decode::<api::ThreadInterruptArgs>(&args),
        "thread.report_result" => check_decode::<api::ReportResultArgs>(&args),
        "user.send" => check_decode::<api::UserSendArgs>(&args),
        "request.ask" => check_decode::<api::RequestAskArgs>(&args),
        "html.render" => check_decode::<api::HtmlRenderArgs>(&args),
        "handoff.create" => check_decode::<goat2_contracts::RequestSecretInput>(&args),
        "handoff.withdraw" => check_decode::<api::HandoffWithdrawArgs>(&args),
        "operation.read" => check_decode::<operations::ReadArgs>(&args),
        "operation.wait" => check_decode::<operations::WaitArgs>(&args),
        "operation.cancel" => check_decode::<operations::CancelArgs>(&args),
        "queued_run.start" => check_decode::<api::QueuedRunStartArgs>(&args),
        "host.status" => check_decode::<api::HostStatusArgs>(&args),
        "environment.settings_read" => check_decode::<api::EnvironmentSettingsReadArgs>(&args),
        "environment.settings_update" => check_decode::<api::EnvironmentSettingsUpdateArgs>(&args),
        "environment.usage" => check_decode::<api::EnvironmentUsageArgs>(&args),
        "provider.set_enabled" => check_decode::<api::ProviderSetEnabledArgs>(&args),
        "provider.update" => check_decode::<api::ProviderUpdateArgs>(&args),
        "provider.set_default" => check_decode::<api::ProviderSetDefaultArgs>(&args),
        "provider.use" => check_decode::<api::ProviderUseArgs>(&args),
        "provider.check" => check_decode::<api::ProviderCheckArgs>(&args),
        "provider.add" => check_decode::<provider_lifecycle::ProviderAddArgs>(&args),
        "provider.remove" => check_decode::<provider_lifecycle::ProviderRemoveArgs>(&args),
        "provider.install" => check_decode::<provider_lifecycle::ProviderInstallArgs>(&args),
        "provider.login" => check_decode::<provider_lifecycle::ProviderLoginArgs>(&args),
        "provider.auth_respond" => {
            check_decode::<provider_lifecycle::ProviderAuthRespondArgs>(&args)
        }
        "provider.logout" => check_decode::<provider_lifecycle::ProviderLogoutArgs>(&args),
        "pen.phone_pairings" => check_decode::<pen_pairing::PenPhonePairingsArgs>(&args),
        "pen.pair_machine" => check_decode::<pen_pairing::PenPairMachineArgs>(&args),
        "pen.unpair_machine" => check_decode::<pen_pairing::PenUnpairMachineArgs>(&args),
        "pen.create_phone_invite" => check_decode::<pen_pairing::PenCreatePhoneInviteArgs>(&args),
        "pen.answer_phone_pairing" => check_decode::<pen_pairing::PenAnswerPhonePairingArgs>(&args),
        "pen.cancel_phone_invite" => check_decode::<pen_pairing::PenCancelPhoneInviteArgs>(&args),
        "machine.status" => check_decode::<api::MachineStatusArgs>(&args),
        "machine.connect" => check_decode::<api::MachineConnectArgs>(&args),
        "machine.trust" => check_decode::<api::MachineTrustArgs>(&args),
        "machine.forget" => check_decode::<api::MachineForgetArgs>(&args),
        "machine.cordon" => check_decode::<api::MachineCordonArgs>(&args),
        "machine.uncordon" => check_decode::<api::MachineUncordonArgs>(&args),
        "machine.drain" => check_decode::<api::MachineDrainArgs>(&args),
        "machine.complete_drain" => check_decode::<api::MachineCompleteDrainArgs>(&args),
        "machine.hide" | "machine.unhide" => check_decode::<api::MachineHideArgs>(&args),
        "machine.decommission" => check_decode::<api::MachineDecommissionArgs>(&args),
        "machine.decommission_status" => check_decode::<api::MachineDecommissionStatusArgs>(&args),
        "machine.placement" => check_decode::<api::MachinePlacementArgs>(&args),
        "schedule.create" => check_decode::<schedule::ScheduleCreateArgs>(&args),
        "schedule.list" => check_decode::<schedule::ScheduleListArgs>(&args),
        "schedule.update" => check_decode::<schedule::ScheduleUpdateArgs>(&args),
        "schedule.delete" => check_decode::<schedule::ScheduleDeleteArgs>(&args),
        "schedule.run" => check_decode::<schedule::ScheduleRunArgs>(&args),
        "schedule.delivery_list" => check_decode::<schedule::ScheduleDeliveryListArgs>(&args),
        "schedule.test_filter" => check_decode::<schedule::ScheduleTestFilterArgs>(&args),
        "scheduler.status" => check_decode::<schedule::SchedulerStatusArgs>(&args),
        "appearance.theme_read" => check_decode::<api::AppearanceThemeReadArgs>(&args),
        "appearance.theme_set" => check_decode::<goat2_contracts::AppearanceThemeSetInput>(&args),
        "machine.color_set" => check_decode::<goat2_contracts::MachineColorSetInput>(&args),
        "thread.set_model" => check_decode::<api::ThreadSetModelArgs>(&args),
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
        } else if pen_pairing::handles(path) {
            pen_pairing::scrub_pairing_secrets(&err.to_string())
        } else {
            api::with_model_shape_hint(path, &args, err.to_string())
        };
        return Some(invalid_args(e, &args, message));
    }
    None
}
