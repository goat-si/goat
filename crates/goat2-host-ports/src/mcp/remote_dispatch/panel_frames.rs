//! Request compatibility and reply handling for remote panels and machine settings.
//! The caller owns the stream, deadlines, and checks of the caller's live authority.

use std::time::Duration;

use goat2_contracts::{ClientFrame, CommandError, MachineRef, PullRequestAction};
use goat2_host_peer::client::PeerRpcClient;
use goat2_host_peer::machine_surface::{RemoteMachineSurface, accepted_rerun_count};
use goat2_host_peer::remote_settings;
use goat2_host_peer::rpc::PeerRpcResponse;
use serde_json::Value;

use crate::api::{ErrorCode, Reason, SurfaceResult, command_error};
use crate::ws::remote_panel;

pub fn label(machine: &MachineRef) -> &str {
    if machine.name.trim().is_empty() {
        &machine.node_id
    } else {
        machine.name.trim()
    }
}

fn unreachable(label: &str) -> CommandError {
    CommandError {
        code: ErrorCode::Unavailable,
        reason: "remote_unreachable".into(),
        message: format!("{label} is offline or unreachable"),
        retryable: true,
        details: None,
    }
}

fn outdated(message: String) -> CommandError {
    CommandError {
        code: ErrorCode::FailedPrecondition,
        reason: "remote_outdated".into(),
        message,
        retryable: false,
        details: None,
    }
}

fn outdated_panel_message(label: &str) -> String {
    format!("{label} runs an older GOAT 2; update it to use remote Files, terminal and Git")
}

pub fn connection_error(
    label: &str,
    surface: Option<RemoteMachineSurface>,
    result: SurfaceResult,
) -> CommandError {
    match result {
        SurfaceResult::Error { error } => {
            let reason = if error.reason == "peer_unreachable" {
                "remote_unreachable".to_owned()
            } else {
                error.reason
            };
            let message = if reason == "remote_unreachable" {
                format!("{label} is offline or unreachable")
            } else if reason == "remote_outdated" {
                surface.map_or_else(
                    || outdated_panel_message(label),
                    |s| s.outdated_message(label),
                )
            } else {
                error.message
            };
            CommandError {
                code: error.code,
                reason,
                message,
                retryable: error.retryable,
                details: error.details,
            }
        }
        _ => command_error(Reason::Internal, "Invalid peer error"),
    }
}

/// After checking identity, close the stream on a capability refusal. Frame
/// validation runs separately, just before the caller checks its authority.
#[allow(clippy::result_large_err)] // reason: return the shared CommandError directly to the host command handler
pub fn check_panel(
    client: &PeerRpcClient,
    frame: &ClientFrame,
    label: &str,
) -> Result<(), CommandError> {
    if !client.supports_ui_remote_panels {
        return Err(outdated(outdated_panel_message(label)));
    }
    // Old peers must never receive an unfamiliar deployment read or review mutation.
    let deployment_action = matches!(
        frame,
        ClientFrame::PullRequestRunAction { input, .. }
            if matches!(input.action, PullRequestAction::ApproveDeployment | PullRequestAction::RejectDeployment)
    );
    if (matches!(frame, ClientFrame::PullRequestDeployments { .. }) || deployment_action)
        && !client.supports_ui_remote_pr_deployments
    {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to review deployments there"
        )));
    }
    if remote_panel::requires_pr_templates(frame) && !client.supports_ui_remote_pr_templates {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to use pull request templates there"
        )));
    }
    if matches!(
        frame,
        ClientFrame::GitStatus {
            include_repository_parent: Some(_),
            ..
        }
    ) && !client.supports_ui_remote_repository_parent
    {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to read fork parents there"
        )));
    }
    if remote_panel::requires_fork_create(frame) && !client.supports_ui_remote_create_pr_fork {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to create pull requests in a fork parent"
        )));
    }
    if matches!(frame, ClientFrame::RescanGlobalSkills { .. }) && !client.supports_ui_remote_skills
    {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to use its skills from here"
        )));
    }
    if is_checkpoint(frame) && !client.supports_ui_branch {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to restore files of its threads from here"
        )));
    }
    if matches!(frame, ClientFrame::CodexHooks { .. }) && !client.supports_ui_remote_codex_hooks {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to manage its Codex hooks from here"
        )));
    }
    if matches!(frame, ClientFrame::IssueGet { .. }) && !client.supports_ui_issue_get {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to read issues there"
        )));
    }
    if matches!(frame, ClientFrame::IssueWrite { .. }) && !client.supports_ui_issue_write {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to write issues there"
        )));
    }
    if matches!(frame, ClientFrame::IssueComments { .. }) && !client.supports_ui_issue_comments {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to read issue comments there"
        )));
    }
    if matches!(frame, ClientFrame::IssueSearch { .. }) && !client.supports_ui_issue_search {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to search issues there"
        )));
    }
    // An owner without MESH_CAP_UI_REMOTE_PR_WORKTREE refuses a worktree checkout; it is never sent one.
    if matches!(
        frame,
        ClientFrame::GitPreparePullRequestThread {
            mode: goat2_contracts::GitPreparePullRequestThreadMode::Worktree,
            ..
        }
    ) && !client.supports_ui_remote_pr_worktree
    {
        return Err(outdated(format!(
            "Update GOAT 2 on {label} to check out pull requests into a worktree there"
        )));
    }
    Ok(())
}

/// Even a dry run needs the checkpoint capability and the longer deadline.
pub fn is_checkpoint(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::CheckpointRestore { .. } | ClientFrame::CheckpointRedo { .. }
    )
}

/// The frame is consumed on send. Keep just the information that determines how to
/// interpret an ambiguous response or a lost connection.
#[derive(Clone, Copy)]
pub enum PanelReply {
    Read,
    Mutation,
    CheckpointWrite,
    ForgeWrite { issue: bool, rerun_all: bool },
}

impl PanelReply {
    #[allow(clippy::result_large_err)] // reason: return the shared CommandError directly to the host command handler
    pub fn prepare(frame: &mut ClientFrame) -> Result<Self, CommandError> {
        let policy = if remote_panel::is_forge_write_panel_frame(frame) {
            Self::ForgeWrite {
                issue: matches!(frame, ClientFrame::IssueWrite { .. }),
                rerun_all: matches!(
                    frame,
                    ClientFrame::PullRequestRunAction { input, .. }
                        if matches!(input.action, PullRequestAction::RerunAllChecks)
                ),
            }
        } else if remote_panel::is_checkpoint_write_panel_frame(frame) {
            Self::CheckpointWrite
        } else if remote_panel::is_mutating_panel_frame(frame) {
            Self::Mutation
        } else {
            Self::Read
        };
        if !remote_panel::clear_panel_machine(frame)
            || remote_panel::panel_thread_id(frame).is_none()
        {
            return Err(command_error(
                Reason::InvalidRequest,
                "Unsupported remote panel request",
            ));
        }

        Ok(policy)
    }

    fn unknown_forge(self) -> CommandError {
        command_error(
            Reason::UnknownOutcome,
            if matches!(self, Self::ForgeWrite { issue: true, .. }) {
                "The change may have been applied. Check the issue before trying again."
            } else {
                "The change may have been applied. Check the pull request or repository before trying again."
            },
        )
    }

    pub fn send_error(
        self,
        label: &str,
        result: SurfaceResult,
        timeout: Option<Duration>,
    ) -> CommandError {
        if is_local_error(&result) {
            return connection_error(label, None, result);
        }
        match self {
            Self::ForgeWrite { .. } => self.unknown_forge(),
            Self::CheckpointWrite => command_error(
                Reason::UnknownOutcome,
                format!("The files on {label} may have changed. Check them before trying again."),
            ),
            Self::Mutation => unknown_mutation(),
            Self::Read => read_error(label, timeout),
        }
    }

    #[allow(clippy::result_large_err)] // reason: return the shared CommandError directly to the host command handler
    pub fn decode(self, label: &str, response: PeerRpcResponse) -> Result<Value, CommandError> {
        let forge_write = matches!(self, Self::ForgeWrite { .. });
        if forge_write
            && ((response.ok && response.error.is_some())
                || (!response.ok && response.value.is_some()))
        {
            return Err(self.unknown_forge());
        }
        if !response.ok {
            let error = response.error.ok_or_else(|| {
                if forge_write {
                    self.unknown_forge()
                } else {
                    command_error(Reason::Internal, format!("{label} returned no result"))
                }
            })?;
            if forge_write
                && (error.reason == "unknown_outcome" || error.code == ErrorCode::UnknownOutcome)
            {
                return Err(self.unknown_forge());
            }
            return Err(CommandError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: None,
            });
        }
        let inner: Result<Value, CommandError> =
            serde_json::from_value(response.value.unwrap_or(Value::Null)).map_err(|_| {
                if forge_write {
                    self.unknown_forge()
                } else {
                    command_error(
                        Reason::Internal,
                        format!("{label} returned an invalid panel result"),
                    )
                }
            })?;
        if forge_write
            && let Ok(value) = &inner
            && serde_json::from_value::<crate::api::CommandValue>(value.clone()).is_err()
        {
            return Err(self.unknown_forge());
        }
        inner.map_err(|error| {
            if forge_write
                && (error.reason == "unknown_outcome" || error.code == ErrorCode::UnknownOutcome)
            {
                let mut unknown = self.unknown_forge();
                if matches!(
                    self,
                    Self::ForgeWrite {
                        rerun_all: true,
                        ..
                    }
                ) && let Some(count) = accepted_rerun_count(error.details.as_ref())
                {
                    unknown.details = Some(serde_json::json!({"acceptedRuns": count}));
                }
                unknown
            } else {
                error
            }
        })
    }
}

fn is_local_error(result: &SurfaceResult) -> bool {
    matches!(result, SurfaceResult::Error { error } if error.reason == "payload_too_large" || (error.code == ErrorCode::Internal && error.reason == "internal"))
}

fn unknown_mutation() -> CommandError {
    let mut error = command_error(
        Reason::UnknownOutcome,
        "The remote machine may have applied this command; retry with the same request key",
    );
    error.retryable = true;
    error
}

fn read_error(label: &str, timeout: Option<Duration>) -> CommandError {
    match timeout {
        Some(waited) => super::unanswered_read(label, waited),
        None => unreachable(label),
    }
}

#[allow(clippy::result_large_err)] // reason: return the shared CommandError directly to the host command handler
pub fn prepare_settings(
    machine: &MachineRef,
    frame: &mut ClientFrame,
) -> Result<(bool, RemoteMachineSurface), CommandError> {
    let mutating = remote_settings::is_mutating_settings_frame(frame);
    let surface = if remote_settings::is_live_access_frame(frame) {
        RemoteMachineSurface::LiveAccess
    } else if remote_settings::is_watch_policy_frame(frame) {
        RemoteMachineSurface::WatchPolicy
    } else if remote_settings::is_storage_frame(frame) {
        RemoteMachineSurface::Storage
    } else if remote_settings::is_provider_setup_frame(frame) {
        RemoteMachineSurface::ProviderSetup
    } else if remote_settings::is_source_control_frame(frame) {
        RemoteMachineSurface::SourceControl
    } else if remote_settings::is_phone_relay_frame(frame) {
        // Before the generic Devices surface: an owner with Devices but no phone relay is older.
        RemoteMachineSurface::PhoneRelay
    } else if remote_settings::is_devices_frame(frame) {
        RemoteMachineSurface::Devices
    } else if remote_settings::is_fleet_routing_frame(frame) {
        RemoteMachineSurface::FleetRouting
    } else if remote_settings::is_cloud_agent_frame(frame) {
        RemoteMachineSurface::CloudAgents
    } else if remote_settings::is_memory_frame(frame) {
        RemoteMachineSurface::Memory
    } else if let Some(capability) = remote_settings::hub_bot_capability(frame) {
        RemoteMachineSurface::HubBot(capability)
    } else if remote_settings::is_bots_frame(frame) {
        RemoteMachineSurface::BotsChannels
    } else if remote_settings::is_secrets_frame(frame) {
        RemoteMachineSurface::Secrets
    } else if matches!(frame, ClientFrame::SecretProviders { .. }) {
        RemoteMachineSurface::SecretProviders
    } else if remote_settings::is_computer_use_frame(frame) {
        RemoteMachineSurface::ComputerUse
    } else if remote_settings::is_codex_hooks_frame(frame) {
        RemoteMachineSurface::CodexHooks
    } else if remote_settings::is_codex_import_frame(frame) {
        RemoteMachineSurface::CodexImport
    } else if remote_settings::is_routines_frame(frame) {
        RemoteMachineSurface::Routines
    } else if remote_settings::is_mcp_edit_frame(frame) {
        RemoteMachineSurface::McpEdit
    } else if remote_settings::is_skills_mcp_frame(frame) {
        RemoteMachineSurface::SkillsMcp
    } else {
        RemoteMachineSurface::Settings
    };
    if let Some(refusal) = remote_settings::credential_refusal(frame)
        .or_else(|| remote_settings::routine_trigger_refusal(frame))
    {
        return Err(command_error(Reason::InvalidRequest, refusal));
    }
    // A rescan for another machine names only that machine's own roots: refused before dialing.
    if let Some(refusal) = remote_settings::skills_mcp_refusal(frame) {
        let label = label(machine);
        let mut error = command_error(
            Reason::InvalidRequest,
            format!("{refusal}; open its skills on {label}"),
        );
        error.reason = "local_only".into();
        return Err(error);
    }
    if !remote_settings::clear_settings_machine(frame) {
        return Err(command_error(
            Reason::InvalidRequest,
            "Unsupported remote settings request",
        ));
    }

    Ok((mutating, surface))
}

pub fn project_outdated(label: &str, feed: bool) -> CommandError {
    CommandError {
        code: ErrorCode::FailedPrecondition,
        reason: "remote_outdated".into(),
        message: if feed {
            format!(
                "{label} runs an older GOAT 2 that cannot show its projects on another machine; update it from Fleet"
            )
        } else {
            format!(
                "{label} runs an older GOAT 2 that cannot add projects from another machine; update it from Fleet"
            )
        },
        retryable: false,
        details: None,
    }
}

pub fn project_connection_error(label: &str, feed: bool, result: SurfaceResult) -> CommandError {
    match result {
        SurfaceResult::Error { error } if error.reason == "remote_outdated" => {
            project_outdated(label, feed)
        }
        SurfaceResult::Error { error } if error.reason != "peer_unreachable" => CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        },
        _ => unreachable(label),
    }
}

pub fn project_send_error(label: &str, mutating: bool, result: SurfaceResult) -> CommandError {
    if is_local_error(&result)
        && let SurfaceResult::Error { error } = result
    {
        return CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        };
    }
    if mutating {
        // The UI keeps this request's key and sends it again when the person adds the same folder again, so the
        // owner replays what it did instead of adding twice.
        let mut error = command_error(
            Reason::UnknownOutcome,
            format!("{label} may have added this project; add it again to check"),
        );
        error.retryable = true;
        error
    } else {
        unreachable(label)
    }
}

pub fn settings_send_error(
    label: &str,
    surface: RemoteMachineSurface,
    mutating: bool,
    result: SurfaceResult,
    timeout: Option<Duration>,
) -> CommandError {
    if is_local_error(&result) {
        connection_error(label, Some(surface), result)
    } else if mutating {
        unknown_mutation()
    } else {
        read_error(label, timeout)
    }
}

/// Project and settings calls carry a nested command result in the RPC envelope.
#[allow(clippy::result_large_err)] // reason: return the shared CommandError directly to the host command handler
pub fn decode_reply(
    label: &str,
    kind: &str,
    response: PeerRpcResponse,
) -> Result<Value, CommandError> {
    if !response.ok {
        let error = response.error.ok_or_else(|| {
            command_error(Reason::Internal, format!("{label} returned no result"))
        })?;
        return Err(CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        });
    }
    let inner: Result<Value, CommandError> =
        serde_json::from_value(response.value.unwrap_or(Value::Null)).map_err(|_| {
            command_error(
                Reason::Internal,
                format!("{label} returned an invalid {kind} result"),
            )
        })?;
    inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ThreadId;
    use serde_json::json;

    #[test]
    fn checkpoint_previews_time_out_but_lost_writes_are_ambiguous() {
        for dry_run in [true, false] {
            let mut frame = ClientFrame::CheckpointRestore {
                req_id: "restore".into(),
                thread_id: ThreadId::new("thread"),
                checkpoint_id: "turn:1".into(),
                dry_run,
                expected_plan_hash: (!dry_run).then(|| "a".repeat(64)),
                machine: Some(MachineRef {
                    node_id: "peer".into(),
                    name: "Desk".into(),
                }),
            };
            assert!(is_checkpoint(&frame));
            let reply = PanelReply::prepare(&mut frame).unwrap();
            assert!(matches!(
                frame,
                ClientFrame::CheckpointRestore { machine: None, .. }
            ));
            let lost = SurfaceResult::err(ErrorCode::Unavailable, "peer_unreachable", "lost", true);
            let error = reply.send_error("Desk", lost, Some(Duration::from_secs(8)));
            if dry_run {
                assert_eq!(error.code, ErrorCode::Timeout);
                assert!(error.retryable);
            } else {
                assert_eq!(error.code, ErrorCode::UnknownOutcome);
                assert!(!error.retryable);
            }
        }
    }

    #[test]
    fn ambiguous_forge_replies_keep_only_valid_rerun_counts() {
        let rerun = PanelReply::ForgeWrite {
            issue: false,
            rerun_all: true,
        };
        let other = PanelReply::ForgeWrite {
            issue: false,
            rerun_all: false,
        };
        for (policy, count, expected) in [(rerun, 2, Some(2)), (other, 2, None), (rerun, 51, None)]
        {
            let mut error = command_error(Reason::UnknownOutcome, "lost");
            error.details = Some(json!({"acceptedRuns": count}));
            let response = PeerRpcResponse::ok("request".into(), json!({"Err": error}));
            let refused = policy.decode("Desk", response).unwrap_err();
            assert_eq!(refused.code, ErrorCode::UnknownOutcome);
            assert!(!refused.retryable);
            assert_eq!(
                refused.details,
                expected.map(|n| json!({"acceptedRuns": n}))
            );
        }
        let malformed = PeerRpcResponse::ok("request".into(), json!({"Ok": "invalid"}));
        let refused = rerun.decode("Desk", malformed).unwrap_err();
        assert_eq!(refused.code, ErrorCode::UnknownOutcome);
        assert!(!refused.retryable);
    }
}
