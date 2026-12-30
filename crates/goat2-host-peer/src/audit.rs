//! Source-level metadata extraction for Pen 2 `/mesh/rpc` invocations into the owner-only
//! [`goat2_host_kit::remote_audit`] log.
//!
//! Security invariants:
//! - Exhaustive `match` over every [`PeerRpcBody`] variant (no wildcard arm): adding a new RPC
//!   variant requires explicitly classifying its allowlisted metadata.
//! - Extracts ONLY static action names, optional sanitized `threadId` / `projectId` identifiers,
//!   and caller `nodeId` / `PeerRole` — NEVER prompts, message text, file contents, secrets,
//!   tokens, credentials, `UiProviderFlow` answers, `FleetHub.scope`, or raw JSON arguments.

use std::path::{Path, PathBuf};

use goat2_contracts::ClientFrame;
use goat2_host_api::ErrorCode;
use goat2_host_kit::remote_audit::{
    RemoteAuditInput, RemoteAuditOutcome, RemoteAuditSurface, extract_safe_json_id,
    record_remote_audit_best_effort_with_sync, record_remote_audit_durable_async,
    sanitize_audit_identifier,
};

use crate::peer::PeerRole;
use crate::rpc::{AgentAttachmentOp, PeerRpcBody, PeerRpcResponse, VaultPeerCall};

/// Allowlisted metadata extracted from a [`PeerRpcBody`] before dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerRpcAuditMeta {
    pub surface: RemoteAuditSurface,
    pub action: String,
    pub target_thread_id: Option<String>,
    pub target_project_id: Option<String>,
}

/// Stable role label for [`PeerRole`].
pub fn peer_role_label(role: Option<PeerRole>) -> &'static str {
    match role {
        Some(PeerRole::Peer) => "peer",
        Some(PeerRole::Voter) => "voter",
        Some(PeerRole::Worker) => "worker",
        Some(PeerRole::Phone) => "phone",
        None => "unknown",
    }
}

fn safe_path_action(prefix: &str, raw_path: &str) -> String {
    match sanitize_audit_identifier(raw_path, 96) {
        Some(clean) => format!("{prefix}:{clean}"),
        None => prefix.to_owned(),
    }
}

/// Extract ONLY allowlisted metadata (surface, action, optional `threadId`/`projectId`) from a
/// [`PeerRpcBody`]. Never reads prompts, message text, secrets, tokens, or raw arguments.
pub fn peer_rpc_audit_metadata(body: &PeerRpcBody) -> PeerRpcAuditMeta {
    let mut surface = RemoteAuditSurface::PeerRpc;
    let mut target_thread_id: Option<String> = None;
    let mut target_project_id: Option<String> = None;

    let action: String = match body {
        PeerRpcBody::UiNewThreadOptions {} => "ui_new_thread_options".to_owned(),
        PeerRpcBody::UiListRefs { .. } => "ui_list_refs".to_owned(),
        PeerRpcBody::UiStartThread { request } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_project_id = request.project_id.as_ref().map(|p| p.as_str().to_owned());
            "ui_start_thread".to_owned()
        }
        PeerRpcBody::UiThreadControl { .. } => "ui_thread_control".to_owned(),
        PeerRpcBody::UiThreadPanel { .. } => "ui_thread_panel".to_owned(),
        PeerRpcBody::UiSettings { .. } => "ui_settings".to_owned(),
        PeerRpcBody::UiProjects { .. } => "ui_projects".to_owned(),
        PeerRpcBody::UiPatchProviderInstance { .. } => "ui_patch_provider_instance".to_owned(),
        PeerRpcBody::UiPatchProviderAccounts { .. } => "ui_patch_provider_accounts".to_owned(),
        PeerRpcBody::UiProviderFlow { .. } => "ui_provider_flow".to_owned(),
        PeerRpcBody::OpenProviderSecret { .. } => "open_provider_secret".to_owned(),
        PeerRpcBody::AnswerProviderSecret { .. } => "answer_provider_secret".to_owned(),
        PeerRpcBody::OpencodexChildSync { .. } => "opencodex_child_sync".to_owned(),
        PeerRpcBody::OpencodexChildLink { .. } => "opencodex_child_link".to_owned(),
        PeerRpcBody::FleetUpdateReport { .. } => "fleet_update_report".to_owned(),
        PeerRpcBody::MachineDrain { action, .. } => {
            format!("machine_drain:{}", action.path())
        }
        PeerRpcBody::MachineDecommission { .. } => "machine_decommission".to_owned(),
        PeerRpcBody::MachineForget { .. } => "machine_forget".to_owned(),
        PeerRpcBody::FleetUpdateApply { .. } => "fleet_update_apply".to_owned(),
        PeerRpcBody::UiAttachmentOffer { thread_id, .. } => {
            target_thread_id = thread_id.as_ref().map(|t| t.as_str().to_owned());
            "ui_attachment_offer".to_owned()
        }
        PeerRpcBody::UiAttachmentChunk { thread_id, .. } => {
            target_thread_id = thread_id.as_ref().map(|t| t.as_str().to_owned());
            "ui_attachment_chunk".to_owned()
        }
        PeerRpcBody::UiAssetOpen { .. } => "ui_asset_open".to_owned(),
        PeerRpcBody::UiAssetRead { .. } => "ui_asset_read".to_owned(),
        PeerRpcBody::AgentAttachmentPrepare { operation, .. } => {
            target_thread_id = match operation {
                AgentAttachmentOp::Send { thread_id } => Some(thread_id.as_str().to_owned()),
                AgentAttachmentOp::Report {
                    remote_thread_id, ..
                } => Some(remote_thread_id.as_str().to_owned()),
                AgentAttachmentOp::Launch { .. } => None,
            };
            "agent_attachment_prepare".to_owned()
        }
        PeerRpcBody::AgentAttachmentOffer { .. } => "agent_attachment_offer".to_owned(),
        PeerRpcBody::AgentAttachmentChunk { .. } => "agent_attachment_chunk".to_owned(),
        PeerRpcBody::ArtifactOpen { thread_id, .. } => {
            target_thread_id = Some(thread_id.as_str().to_owned());
            "artifact_open".to_owned()
        }
        PeerRpcBody::ArtifactRead { .. } => "artifact_read".to_owned(),
        PeerRpcBody::ArtifactPutBegin { thread_id, .. } => {
            target_thread_id = Some(thread_id.as_str().to_owned());
            "artifact_put_begin".to_owned()
        }
        PeerRpcBody::ArtifactPutChunk { .. } => "artifact_put_chunk".to_owned(),
        PeerRpcBody::UiArtifactRead { .. } => "ui_artifact_read".to_owned(),
        PeerRpcBody::LaunchThread { project_id, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_project_id = project_id.as_ref().map(|p| p.as_str().to_owned());
            "launch_thread".to_owned()
        }
        PeerRpcBody::SendThread { thread_id, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = Some(thread_id.as_str().to_owned());
            "send_thread".to_owned()
        }
        PeerRpcBody::ReadThread { thread_id, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = Some(thread_id.as_str().to_owned());
            "read_thread".to_owned()
        }
        PeerRpcBody::ReadThreadOptions { args, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = Some(args.thread_id.as_str().to_owned());
            "read_thread_options".to_owned()
        }
        PeerRpcBody::ListThreads { args, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_project_id = args.project_id.as_ref().map(|p| p.as_str().to_owned());
            "list_threads".to_owned()
        }
        PeerRpcBody::StatusThread { thread_id, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = Some(thread_id.as_str().to_owned());
            "status_thread".to_owned()
        }
        PeerRpcBody::WaitThread { args, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = Some(args.thread_id.as_str().to_owned());
            "wait_thread".to_owned()
        }
        PeerRpcBody::StopThread { thread_id, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = Some(thread_id.as_str().to_owned());
            "stop_thread".to_owned()
        }
        PeerRpcBody::ForceStopThread { thread_id, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = Some(thread_id.as_str().to_owned());
            "force_stop_thread".to_owned()
        }
        PeerRpcBody::PackHandoff { action, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            safe_path_action("pack_handoff", action)
        }
        PeerRpcBody::CancelThread { thread_id, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = thread_id.as_ref().map(|t| t.as_str().to_owned());
            "cancel_thread".to_owned()
        }
        PeerRpcBody::HostDiagnostics { .. } => "host_diagnostics".to_owned(),
        PeerRpcBody::PhoneCall { .. } => "phone_call".to_owned(),
        PeerRpcBody::InterruptThread { thread_id, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = Some(thread_id.as_str().to_owned());
            "interrupt_thread".to_owned()
        }
        PeerRpcBody::QueueRead { path, args, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = extract_safe_json_id(args, "threadId");
            safe_path_action("queue_read", path)
        }
        PeerRpcBody::QueueWrite { path, args, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = extract_safe_json_id(args, "threadId");
            safe_path_action("queue_write", path)
        }
        PeerRpcBody::ProjectRead { path, args, .. } => {
            target_project_id = extract_safe_json_id(args, "projectId");
            safe_path_action("project_read", path)
        }
        PeerRpcBody::SurfaceRead { path, args, .. } => {
            target_thread_id = extract_safe_json_id(args, "threadId");
            target_project_id = extract_safe_json_id(args, "projectId");
            safe_path_action("surface_read", path)
        }
        PeerRpcBody::SurfaceWrite { path, args, .. } => {
            target_thread_id = extract_safe_json_id(args, "threadId");
            target_project_id = extract_safe_json_id(args, "projectId");
            safe_path_action("surface_write", path)
        }
        PeerRpcBody::OrganizeThread { input, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = input.thread_id().map(|t| t.as_str().to_owned());
            "organize_thread".to_owned()
        }
        PeerRpcBody::ResendThread { thread_id, .. } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = Some(thread_id.as_str().to_owned());
            "resend_thread".to_owned()
        }
        PeerRpcBody::VaultPeer { call } => {
            if let VaultPeerCall::TransferOnce { thread_id, .. } = call {
                target_thread_id = Some(thread_id.as_str().to_owned());
            }
            call.name().to_owned()
        }
        PeerRpcBody::DecisionList { .. } => "decision_list".to_owned(),
        PeerRpcBody::DecisionRead { .. } => "decision_read".to_owned(),
        PeerRpcBody::DecisionAnswer { .. } => "decision_answer".to_owned(),
        PeerRpcBody::RemoteApp { .. } => "remote_app".to_owned(),
        PeerRpcBody::DeliverOriginReport {
            remote_thread_id, ..
        } => {
            surface = RemoteAuditSurface::ThreadDispatch;
            target_thread_id = Some(remote_thread_id.as_str().to_owned());
            "deliver_origin_report".to_owned()
        }
        PeerRpcBody::PoolReplicaPush { .. } => "pool_replica_push".to_owned(),
        PeerRpcBody::BrainFenceConfirm { .. } => "brain_fence_confirm".to_owned(),
        PeerRpcBody::FleetHub { .. } => "fleet_hub".to_owned(),
        PeerRpcBody::BoardCall { .. } => "board_call".to_owned(),
        PeerRpcBody::BoardPushWake { .. } => "board_push_wake".to_owned(),
    };

    PeerRpcAuditMeta {
        surface,
        action,
        target_thread_id,
        target_project_id,
    }
}

/// Explicit fail-closed allowlist of strictly read-only `UiThreadPanel` frames.
/// Any frame not listed here (including `TerminalClose`, `TerminalClear`, `VcsRefreshUpstream`,
/// `RescanGlobalSkills`, writes, and future variants) defaults to `sync_now = true`.
fn is_read_only_panel_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::WorkspaceListEntries { .. }
            | ClientFrame::WorkspaceReadFile { .. }
            | ClientFrame::WorkspaceGitStatus { .. }
            | ClientFrame::WorkspaceSearchEntries { .. }
            | ClientFrame::WorkspaceSearchContents { .. }
            | ClientFrame::TerminalList { .. }
            | ClientFrame::VcsCommits { .. }
            | ClientFrame::VcsDiff { .. }
            | ClientFrame::VcsPatch { .. }
            | ClientFrame::VcsDiffFileContents { .. }
            | ClientFrame::ListRefs { .. }
            | ClientFrame::GitStatus { .. }
            | ClientFrame::CheckpointRestore { dry_run: true, .. }
            | ClientFrame::ForgeProviders { .. }
            | ClientFrame::PullRequestList { .. }
            | ClientFrame::PullRequestSearch { .. }
            | ClientFrame::PullRequestGet { .. }
            | ClientFrame::PullRequestCapabilities { .. }
            | ClientFrame::PullRequestReviewerCandidates { .. }
            | ClientFrame::PullRequestAssigneeCandidates { .. }
            | ClientFrame::PullRequestMilestoneCandidates { .. }
            | ClientFrame::PullRequestLabelCandidates { .. }
            | ClientFrame::PullRequestBaseCandidates { .. }
            | ClientFrame::PullRequestWorkflowRuns { .. }
            | ClientFrame::PullRequestDeployments { .. }
            | ClientFrame::PullRequestCheckLog { .. }
            | ClientFrame::PullRequestTimeline { .. }
            | ClientFrame::PullRequestViewedFiles { .. }
            | ClientFrame::PullRequestDiff { .. }
            | ClientFrame::PullRequestDiffFileContents { .. }
            | ClientFrame::PullRequestLinkedThreads { .. }
            | ClientFrame::ThreadPullRequest { .. }
            | ClientFrame::IssueGet { .. }
            | ClientFrame::IssueComments { .. }
            | ClientFrame::IssueSearch { .. }
            | ClientFrame::CodexHooks {
                request: goat2_contracts::CodexHooksRequest::List { .. },
                ..
            }
    )
}

/// Explicit fail-closed allowlist of strictly read-only `UiSettings` frames.
/// Mutating and security-sensitive frames (including `SecretProviders::Set`/`Remove`/`Test`,
/// `RescanGlobalSkills`, `UpdateSettings`, secret/bot/MCP/channel edits, and future variants)
/// default to `sync_now = true`.
fn is_read_only_settings_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::SubscribeSettings { .. }
            | ClientFrame::SubscribeProviders { .. }
            | ClientFrame::SubscribeStorageCleanup { .. }
            | ClientFrame::SubscribeMemory { .. }
            | ClientFrame::ForgeProviders { .. }
            | ClientFrame::ForgeGithubApp {
                action: goat2_contracts::ForgeGithubAppAction::Status,
                ..
            }
            | ClientFrame::ComputerUsePermissions { .. }
            | ClientFrame::ListComputerUseApps { .. }
            | ClientFrame::MemoryListFiles { .. }
            | ClientFrame::MemoryReadFile { .. }
            | ClientFrame::MemorySearch { .. }
            | ClientFrame::MemoryExternalSources { .. }
            | ClientFrame::MemoryDreamPending { .. }
            | ClientFrame::MemoryListHistoryRuns { .. }
            | ClientFrame::MemoryEffectivePrompt { .. }
            | ClientFrame::ListBots { .. }
            | ClientFrame::ListSecrets { .. }
            | ClientFrame::ListCodexThreads { .. }
            | ClientFrame::ListScheduledTasks { .. }
            | ClientFrame::ListWebhookDeliveries { .. }
            | ClientFrame::SecretProviders {
                request: goat2_contracts::SecretProvidersRequest::List
                    | goat2_contracts::SecretProvidersRequest::WhereUsed { .. },
                ..
            }
            | ClientFrame::SlackChannel {
                request: goat2_contracts::SlackChannelOp::GetSettings
                    | goat2_contracts::SlackChannelOp::ListChannels { .. },
                ..
            }
            | ClientFrame::BotChannel {
                request: goat2_contracts::BotChannelOp::ListConnections { .. }
                    | goat2_contracts::BotChannelOp::GetConnection { .. }
                    | goat2_contracts::BotChannelOp::ListScopes { .. }
                    | goat2_contracts::BotChannelOp::ListSidecarSlots,
                ..
            }
            | ClientFrame::CodexHooks {
                request: goat2_contracts::CodexHooksRequest::List { .. },
                ..
            }
    ) || matches!(
        frame,
        ClientFrame::DeviceSettings { request, .. } if !request.changes_setup()
    ) || matches!(
        frame,
        ClientFrame::CloudAgent { request, .. } if !request.is_write()
    ) || matches!(
        frame,
        ClientFrame::FleetRouting { request, .. } if !request.changes_setup()
    )
}

/// Exhaustive fail-closed classification of whether a [`PeerRpcBody`] is strictly read-only so
/// high-frequency read-only UI polls do not trigger immediate `F_FULLFSYNC` barriers on every call
/// while mutating or security-sensitive RPCs continue to flush durably.
pub fn is_read_only_peer_rpc(body: &PeerRpcBody) -> bool {
    match body {
        PeerRpcBody::UiNewThreadOptions {}
        | PeerRpcBody::UiListRefs { .. }
        | PeerRpcBody::FleetUpdateReport { .. }
        | PeerRpcBody::HostDiagnostics { .. }
        | PeerRpcBody::BrainFenceConfirm { .. }
        | PeerRpcBody::ReadThread { .. }
        | PeerRpcBody::ReadThreadOptions { .. }
        | PeerRpcBody::ListThreads { .. }
        | PeerRpcBody::StatusThread { .. }
        | PeerRpcBody::WaitThread { .. }
        | PeerRpcBody::DecisionList { .. }
        | PeerRpcBody::DecisionRead { .. }
        | PeerRpcBody::ArtifactOpen { .. }
        | PeerRpcBody::ArtifactRead { .. }
        | PeerRpcBody::UiArtifactRead { .. }
        | PeerRpcBody::UiAssetOpen { .. }
        | PeerRpcBody::UiAssetRead { .. }
        | PeerRpcBody::QueueRead { .. }
        | PeerRpcBody::ProjectRead { .. }
        | PeerRpcBody::SurfaceRead { .. } => true,
        PeerRpcBody::UiThreadPanel { frame, .. } => is_read_only_panel_frame(frame),
        PeerRpcBody::UiSettings { frame } => is_read_only_settings_frame(frame),
        PeerRpcBody::UiProjects { frame } => matches!(
            frame.as_ref(),
            ClientFrame::BrowseDirectory { .. } | ClientFrame::SubscribeProjects { .. }
        ),
        PeerRpcBody::UiProviderFlow { frame } => matches!(
            frame.as_ref(),
            ClientFrame::SearchAcpRegistry { .. } | ClientFrame::ListAcpRegistrySessions { .. }
        ),
        PeerRpcBody::OpencodexChildLink { request } => matches!(
            request,
            goat2_contracts::opencodex_child_link::OpenCodexChildLinkRequest::Status {}
        ),
        PeerRpcBody::PhoneCall { request, .. } => !request.method.is_input(),
        PeerRpcBody::BoardCall { call, .. } => !call.writes(),
        PeerRpcBody::VaultPeer { call } => !call.writes(),
        PeerRpcBody::UiStartThread { .. }
        | PeerRpcBody::UiThreadControl { .. }
        | PeerRpcBody::UiPatchProviderInstance { .. }
        | PeerRpcBody::UiPatchProviderAccounts { .. }
        | PeerRpcBody::OpenProviderSecret { .. }
        | PeerRpcBody::AnswerProviderSecret { .. }
        | PeerRpcBody::OpencodexChildSync { .. }
        | PeerRpcBody::MachineDrain { .. }
        | PeerRpcBody::MachineDecommission { .. }
        | PeerRpcBody::MachineForget { .. }
        | PeerRpcBody::FleetUpdateApply { .. }
        | PeerRpcBody::UiAttachmentOffer { .. }
        | PeerRpcBody::UiAttachmentChunk { .. }
        | PeerRpcBody::AgentAttachmentPrepare { .. }
        | PeerRpcBody::AgentAttachmentOffer { .. }
        | PeerRpcBody::AgentAttachmentChunk { .. }
        | PeerRpcBody::ArtifactPutBegin { .. }
        | PeerRpcBody::ArtifactPutChunk { .. }
        | PeerRpcBody::LaunchThread { .. }
        | PeerRpcBody::SendThread { .. }
        | PeerRpcBody::StopThread { .. }
        | PeerRpcBody::ForceStopThread { .. }
        | PeerRpcBody::PackHandoff { .. }
        | PeerRpcBody::CancelThread { .. }
        | PeerRpcBody::InterruptThread { .. }
        | PeerRpcBody::QueueWrite { .. }
        | PeerRpcBody::SurfaceWrite { .. }
        | PeerRpcBody::OrganizeThread { .. }
        | PeerRpcBody::ResendThread { .. }
        | PeerRpcBody::DecisionAnswer { .. }
        | PeerRpcBody::RemoteApp { .. }
        | PeerRpcBody::DeliverOriginReport { .. }
        | PeerRpcBody::PoolReplicaPush { .. }
        | PeerRpcBody::FleetHub { .. }
        | PeerRpcBody::BoardPushWake { .. } => false,
    }
}

/// Record one peer RPC outcome into `<data_dir>/audit/remote-calls.jsonl` using ONLY static
/// outcome and machine error reason (never `error.message`).
pub fn record_peer_rpc_audit(
    data_dir: &Path,
    node_id: &str,
    role: Option<PeerRole>,
    meta: &PeerRpcAuditMeta,
    response: &PeerRpcResponse,
) {
    let sync_now =
        !response.ok || !goat2_host_kit::remote_audit::is_read_only_audit_action(&meta.action);
    record_peer_rpc_audit_with_sync(data_dir, node_id, role, meta, response, sync_now);
}

/// Record one peer RPC outcome with an explicit sync hint (`sync_now = false` for read-only `Ok`
/// polls; `true` for mutating, security-sensitive, or failed/denied calls).
pub fn record_peer_rpc_audit_with_sync(
    data_dir: &Path,
    node_id: &str,
    role: Option<PeerRole>,
    meta: &PeerRpcAuditMeta,
    response: &PeerRpcResponse,
    sync_now: bool,
) {
    let (outcome, error_code) = if response.ok {
        (RemoteAuditOutcome::Ok, None)
    } else if let Some(ref err) = response.error {
        let outcome = match err.code {
            ErrorCode::PermissionDenied => RemoteAuditOutcome::Denied,
            _ => RemoteAuditOutcome::Error,
        };
        (outcome, Some(err.reason.clone()))
    } else {
        (RemoteAuditOutcome::Error, Some("remote_error".to_owned()))
    };

    record_remote_audit_best_effort_with_sync(
        data_dir,
        RemoteAuditInput {
            surface: meta.surface,
            caller_node_id: node_id.to_owned(),
            caller_role: peer_role_label(role).to_owned(),
            action: meta.action.clone(),
            target_thread_id: meta.target_thread_id.clone(),
            target_project_id: meta.target_project_id.clone(),
            outcome,
            error_code,
        },
        sync_now || outcome != RemoteAuditOutcome::Ok,
    );
}

fn vault_transfer_audit_input(
    asker: &str,
    thread_id: &str,
    approved_by: &'static str,
    failed: Option<&str>,
) -> RemoteAuditInput {
    RemoteAuditInput {
        surface: RemoteAuditSurface::PeerRpc,
        caller_node_id: asker.to_owned(),
        caller_role: "vault_owner".to_owned(),
        action: format!("vault_transfer:{approved_by}"),
        target_thread_id: sanitize_audit_identifier(thread_id, 128),
        target_project_id: None,
        outcome: if failed.is_none() {
            RemoteAuditOutcome::Ok
        } else {
            RemoteAuditOutcome::Error
        },
        error_code: failed.map(str::to_owned),
    }
}

/// Records that this machine sent one of its Vault items, or tried to. asker is the Pen node id of the machine that got
/// it, and the thread is one of that machine. Neither the item nor its site is recorded.
pub fn record_vault_transfer(
    data_dir: &Path,
    asker: &str,
    thread_id: &str,
    approved_by: &'static str,
    failed: Option<&str>,
) {
    record_remote_audit_best_effort_with_sync(
        data_dir,
        vault_transfer_audit_input(asker, thread_id, approved_by, failed),
        true,
    );
}

/// Async durable variant of [`record_vault_transfer`] that offloads disk I/O off Tokio async
/// workers while awaiting durable persistence before returning.
pub async fn record_vault_transfer_async(
    data_dir: PathBuf,
    asker: &str,
    thread_id: &str,
    approved_by: &'static str,
    failed: Option<&str>,
) {
    record_remote_audit_durable_async(
        data_dir,
        vault_transfer_audit_input(asker, thread_id, approved_by, failed),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{ProjectId, ThreadId};
    use serde_json::json;

    use super::*;
    use crate::rpc::RemoteWorkKind;

    #[test]
    fn peer_rpc_audit_metadata_extracts_allowlisted_fields_only_and_never_leaks_prompts() {
        let send = PeerRpcBody::SendThread {
            caller_thread_id: ThreadId::from("thr_caller"),
            caller_runtime_mode: None,
            thread_id: ThreadId::from("thr_target"),
            text: "SECRET PROMPT WITH sk-proj-1234567890".to_owned(),
            mode: None,
            client_request_id: Some("crid-1".to_owned()),
            reply_to: None,
            inside_origin: false,
            grant: Some("secret-grant-token".to_owned()),
            attachments: Vec::new(),
        };
        let meta = peer_rpc_audit_metadata(&send);
        assert_eq!(meta.surface, RemoteAuditSurface::ThreadDispatch);
        assert_eq!(meta.action, "send_thread");
        assert_eq!(meta.target_thread_id.as_deref(), Some("thr_target"));
        assert!(meta.target_project_id.is_none());

        let launch = PeerRpcBody::LaunchThread {
            caller_thread_id: ThreadId::from("thr_caller"),
            caller_runtime_mode: goat2_contracts::RuntimeMode::Auto,
            correlation_id: "corr_1".to_owned(),
            work_kind: RemoteWorkKind::Task,
            title: "Secret title".to_owned(),
            project_id: Some(ProjectId::from("prj_demo")),
            cwd: Some("/home/alice/secret".to_owned()),
            scratch: None,
            model_selection: None,
            fallback_model_selection: None,
            account_selector: None,
            runtime_mode: None,
            interaction_mode: None,
            workspace_strategy: None,
            message: Some("PRIVATE_TASK_PROMPT".to_owned()),
            notify_on_completion: true,
            report_delivery: goat2_host_api::ReportDeliveryMode::default(),
            client_request_id: None,
            caller_thread_title: None,
            launched_by: None,
            bot_work_kind: None,
            personal_origin: false,
            inside_origin: false,
            grant: None,
            attachments: Vec::new(),
        };
        let launch_meta = peer_rpc_audit_metadata(&launch);
        assert_eq!(launch_meta.action, "launch_thread");
        assert_eq!(launch_meta.target_project_id.as_deref(), Some("prj_demo"));

        let dir = tempfile::tempdir().unwrap();
        let resp = PeerRpcResponse::err(
            "req_1".into(),
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Free form message containing sk-proj-SECRET",
            false,
        );
        record_peer_rpc_audit(
            dir.path(),
            "node-worker-1",
            Some(PeerRole::Worker),
            &meta,
            &resp,
        );
        goat2_host_kit::remote_audit::flush_remote_audit_for(dir.path());
        let disk = std::fs::read_to_string(goat2_host_kit::remote_audit::remote_audit_log_path(
            dir.path(),
        ))
        .unwrap();
        assert!(disk.contains("\"callerNodeId\":\"node-worker-1\""));
        assert!(disk.contains("\"callerRole\":\"worker\""));
        assert!(disk.contains("\"outcome\":\"denied\""));
        assert!(disk.contains("\"errorCode\":\"not_allowed\""));
        assert!(!disk.contains("sk-proj-"));
        assert!(!disk.contains("SECRET PROMPT"));
        assert!(!disk.contains("Free form message"));

        // SurfaceRead strips raw args except sanitized threadId/projectId.
        let sr = PeerRpcBody::SurfaceRead {
            caller_thread_id: ThreadId::from("thr_c"),
            path: "workspace.read".into(),
            args: json!({
                "threadId": "thr_read_1",
                "projectId": "prj_read_2",
                "secret": "MUST_NOT_APPEAR"
            }),
        };
        let sr_meta = peer_rpc_audit_metadata(&sr);
        assert_eq!(sr_meta.action, "surface_read:workspace.read");
        assert_eq!(sr_meta.target_thread_id.as_deref(), Some("thr_read_1"));
        assert_eq!(sr_meta.target_project_id.as_deref(), Some("prj_read_2"));
    }

    #[test]
    fn read_only_peer_rpc_allowlist_fails_closed_on_security_sensitive_and_side_effect_frames() {
        let secret_remove: ClientFrame = serde_json::from_value(json!({
            "type": "secret_providers",
            "reqId": "r1",
            "clientRequestId": "c1",
            "request": { "op": "remove", "id": "op-1", "revision": "rev-1" }
        }))
        .unwrap();
        assert!(crate::remote_settings::is_mutating_settings_frame(
            &secret_remove
        ));
        assert!(!is_read_only_peer_rpc(&PeerRpcBody::UiSettings {
            frame: Box::new(secret_remove),
        }));

        let secret_list: ClientFrame = serde_json::from_value(json!({
            "type": "secret_providers",
            "reqId": "r2",
            "clientRequestId": "c2",
            "request": { "op": "list" }
        }))
        .unwrap();
        assert!(is_read_only_peer_rpc(&PeerRpcBody::UiSettings {
            frame: Box::new(secret_list),
        }));

        let term_close: ClientFrame = serde_json::from_value(json!({
            "type": "terminal_close",
            "reqId": "r3",
            "clientRequestId": "c3",
            "threadId": "thr_1",
            "terminalId": "term_1"
        }))
        .unwrap();
        assert!(!is_read_only_peer_rpc(&PeerRpcBody::UiThreadPanel {
            frame: Box::new(term_close),
            include_review_hunks: false,
        }));

        let vcs_refresh: ClientFrame = serde_json::from_value(json!({
            "type": "vcs_refresh_upstream",
            "reqId": "r4",
            "clientRequestId": "c4",
            "threadId": "thr_1",
            "cwd": "/repo"
        }))
        .unwrap();
        assert!(!is_read_only_peer_rpc(&PeerRpcBody::UiThreadPanel {
            frame: Box::new(vcs_refresh),
            include_review_hunks: false,
        }));

        let git_status: ClientFrame = serde_json::from_value(json!({
            "type": "git_status",
            "reqId": "r5",
            "clientRequestId": "c5",
            "threadId": "thr_1",
            "cwd": "/repo"
        }))
        .unwrap();
        assert!(is_read_only_peer_rpc(&PeerRpcBody::UiThreadPanel {
            frame: Box::new(git_status),
            include_review_hunks: false,
        }));
    }
}
