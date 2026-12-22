//! Peer panel-frame helpers (moved from goat2-host `ws/remote_panel/mod.rs`, PART_HOT Wave 2 W2-ports):
//! the MCP remote dispatch and the host's panel functions both use them.

use goat2_contracts::ClientFrame;

pub use goat2_host_peer::remote_panel::{panel_machine, panel_thread_id};

pub mod validate;

pub fn clear_panel_machine(frame: &mut ClientFrame) -> bool {
    match frame {
        ClientFrame::WorkspaceListEntries { machine, .. }
        | ClientFrame::WorkspaceReadFile { machine, .. }
        | ClientFrame::WorkspaceWriteFile { machine, .. }
        | ClientFrame::WorkspaceCreateDirectory { machine, .. }
        | ClientFrame::WorkspaceAssetUrl { machine, .. }
        | ClientFrame::WorkspaceGitStatus { machine, .. }
        | ClientFrame::WorkspaceSearchEntries { machine, .. }
        | ClientFrame::WorkspaceSearchContents { machine, .. }
        | ClientFrame::SubscribeWorkspace { machine, .. }
        | ClientFrame::TerminalOpen { machine, .. }
        | ClientFrame::TerminalOpenTui { machine, .. }
        | ClientFrame::TerminalList { machine, .. }
        | ClientFrame::TerminalClose { machine, .. }
        | ClientFrame::TerminalClear { machine, .. }
        | ClientFrame::TerminalRestart { machine, .. }
        | ClientFrame::SubscribeTerminal { machine, .. }
        | ClientFrame::TerminalInput { machine, .. }
        | ClientFrame::TerminalResize { machine, .. }
        | ClientFrame::VcsCommits { machine, .. }
        | ClientFrame::VcsDiff { machine, .. }
        | ClientFrame::VcsPatch { machine, .. }
        | ClientFrame::VcsDiffFileContents { machine, .. }
        | ClientFrame::CheckpointRestore { machine, .. }
        | ClientFrame::CheckpointRedo { machine, .. }
        | ClientFrame::ListRefs { machine, .. }
        | ClientFrame::GitStatus { machine, .. }
        | ClientFrame::GitPull { machine, .. }
        | ClientFrame::GitRunAction { machine, .. }
        | ClientFrame::GitCreateBranch { machine, .. }
        | ClientFrame::GitCheckoutBranch { machine, .. }
        | ClientFrame::GitPreparePullRequestThread { machine, .. }
        | ClientFrame::ChangeThreadWorkspace { machine, .. }
        | ClientFrame::GitInit { machine, .. }
        | ClientFrame::GitApplyPatch { machine, .. }
        | ClientFrame::PublishRepository { machine, .. }
        | ClientFrame::GitDeleteBranch { machine, .. }
        | ClientFrame::ForgeProviders { machine, .. }
        | ClientFrame::PullRequestList { machine, .. }
        | ClientFrame::PullRequestSearch { machine, .. }
        | ClientFrame::PullRequestGet { machine, .. }
        | ClientFrame::IssueWrite { machine, .. }
        | ClientFrame::PullRequestRunAction { machine, .. }
        | ClientFrame::PullRequestUpdate { machine, .. }
        | ClientFrame::PullRequestComment { machine, .. }
        | ClientFrame::PullRequestUpdateComment { machine, .. }
        | ClientFrame::PullRequestSubmitReview { machine, .. }
        | ClientFrame::PullRequestReplyThread { machine, .. }
        | ClientFrame::PullRequestSetThreadResolution { machine, .. }
        | ClientFrame::PullRequestSetReaction { machine, .. }
        | ClientFrame::PullRequestSetFileViewed { machine, .. }
        | ClientFrame::PullRequestRequestReviewers { machine, .. }
        | ClientFrame::PullRequestSetLabels { machine, .. }
        | ClientFrame::PullRequestSetMilestone { machine, .. }
        | ClientFrame::PullRequestSetAssignees { machine, .. }
        | ClientFrame::PullRequestCapabilities { machine, .. }
        | ClientFrame::PullRequestReviewerCandidates { machine, .. }
        | ClientFrame::PullRequestLabelCandidates { machine, .. }
        | ClientFrame::PullRequestBaseCandidates { machine, .. }
        | ClientFrame::PullRequestMilestoneCandidates { machine, .. }
        | ClientFrame::PullRequestAssigneeCandidates { machine, .. }
        | ClientFrame::PullRequestCheckLog { machine, .. }
        | ClientFrame::IssueGet { machine, .. }
        | ClientFrame::IssueComments { machine, .. }
        | ClientFrame::IssueSearch { machine, .. }
        | ClientFrame::PullRequestWorkflowRuns { machine, .. }
        | ClientFrame::PullRequestDeployments { machine, .. }
        | ClientFrame::PullRequestTimeline { machine, .. }
        | ClientFrame::PullRequestViewedFiles { machine, .. }
        | ClientFrame::PullRequestDiff { machine, .. }
        | ClientFrame::PullRequestDiffFileContents { machine, .. }
        | ClientFrame::PullRequestLinkedThreads { machine, .. }
        | ClientFrame::ThreadPullRequest { machine, .. }
        | ClientFrame::LinkThreadPullRequest { machine, .. }
        | ClientFrame::UnlinkThreadPullRequest { machine, .. }
        | ClientFrame::WatchThreadPullRequest { machine, .. }
        | ClientFrame::SubscribePullRequest { machine, .. }
        | ClientFrame::SubscribeVcsStatus { machine, .. }
        | ClientFrame::SubscribeVcsBranch { machine, .. }
        | ClientFrame::VcsRefreshUpstream { machine, .. }
        | ClientFrame::RescanGlobalSkills { machine, .. }
        | ClientFrame::CodexHooks { machine, .. }
        | ClientFrame::SubscribePreviewFrames { machine, .. }
        | ClientFrame::LiveViewTakeControl { machine, .. }
        | ClientFrame::LiveViewReleaseControl { machine, .. }
        | ClientFrame::LiveViewInput { machine, .. }
        | ClientFrame::LiveViewNavigate { machine, .. }
        | ClientFrame::LiveViewCloseTab { machine, .. } => {
            *machine = None;
            true
        }
        _ => false,
    }
}

pub fn is_mutating_panel_frame(frame: &ClientFrame) -> bool {
    matches!(frame, ClientFrame::IssueWrite { input, .. } if input.is_mutation())
        || matches!(
            frame,
            ClientFrame::CodexHooks {
                request: goat2_contracts::CodexHooksRequest::Update { .. },
                ..
            }
        )
        || matches!(
            frame,
            ClientFrame::WorkspaceWriteFile { .. }
                | ClientFrame::WorkspaceCreateDirectory { .. }
                | ClientFrame::TerminalOpen { .. }
                | ClientFrame::TerminalOpenTui { .. }
                | ClientFrame::TerminalRestart { .. }
                | ClientFrame::TerminalInput { .. }
                | ClientFrame::TerminalResize { .. }
                | ClientFrame::LiveViewTakeControl { .. }
                | ClientFrame::LiveViewReleaseControl { .. }
                | ClientFrame::LiveViewInput { .. }
                | ClientFrame::LiveViewNavigate { .. }
                | ClientFrame::LiveViewCloseTab { .. }
                | ClientFrame::PullRequestRunAction { .. }
                | ClientFrame::PullRequestUpdate { .. }
                | ClientFrame::PullRequestComment { .. }
                | ClientFrame::PullRequestUpdateComment { .. }
                | ClientFrame::PullRequestSubmitReview { .. }
                | ClientFrame::PullRequestReplyThread { .. }
                | ClientFrame::PullRequestSetThreadResolution { .. }
                | ClientFrame::PullRequestSetReaction { .. }
                | ClientFrame::PullRequestSetFileViewed { .. }
                | ClientFrame::PullRequestRequestReviewers { .. }
                | ClientFrame::PullRequestSetLabels { .. }
                | ClientFrame::PullRequestSetMilestone { .. }
                | ClientFrame::PullRequestSetAssignees { .. }
                | ClientFrame::GitPull { .. }
                | ClientFrame::GitRunAction { .. }
                | ClientFrame::GitCreateBranch { .. }
                | ClientFrame::GitCheckoutBranch { .. }
                | ClientFrame::GitPreparePullRequestThread { .. }
                | ClientFrame::ChangeThreadWorkspace { .. }
                | ClientFrame::GitInit { .. }
                | ClientFrame::GitApplyPatch { .. }
                | ClientFrame::PublishRepository { .. }
                | ClientFrame::GitDeleteBranch { .. }
                | ClientFrame::LinkThreadPullRequest { .. }
                | ClientFrame::UnlinkThreadPullRequest { .. }
                | ClientFrame::WatchThreadPullRequest { .. }
        )
        || is_checkpoint_write_panel_frame(frame)
}

/// A checkpoint restore or redo that writes files; a dry run only reads. These frames carry no
/// request key, so a lost answer is never retried blindly.
pub fn is_checkpoint_write_panel_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::CheckpointRestore { dry_run: false, .. } | ClientFrame::CheckpointRedo { .. }
    )
}

/// Forge mutations must never be automatically retried after an ambiguous peer reply.
pub fn is_forge_write_panel_frame(frame: &ClientFrame) -> bool {
    matches!(frame, ClientFrame::IssueWrite { input, .. } if input.is_mutation())
        || matches!(
            frame,
            ClientFrame::CodexHooks {
                request: goat2_contracts::CodexHooksRequest::Update { .. },
                ..
            }
        )
        || matches!(
            frame,
            ClientFrame::GitRunAction { .. }
                | ClientFrame::GitPreparePullRequestThread { .. }
                | ClientFrame::GitPull { .. }
                | ClientFrame::PublishRepository { .. }
                | ClientFrame::PullRequestRunAction { .. }
                | ClientFrame::PullRequestUpdate { .. }
                | ClientFrame::PullRequestComment { .. }
                | ClientFrame::PullRequestUpdateComment { .. }
                | ClientFrame::PullRequestSubmitReview { .. }
                | ClientFrame::PullRequestReplyThread { .. }
                | ClientFrame::PullRequestSetThreadResolution { .. }
                | ClientFrame::PullRequestSetReaction { .. }
                | ClientFrame::PullRequestSetFileViewed { .. }
                | ClientFrame::PullRequestRequestReviewers { .. }
                | ClientFrame::PullRequestSetLabels { .. }
                | ClientFrame::PullRequestSetMilestone { .. }
                | ClientFrame::PullRequestSetAssignees { .. }
        )
}

/// Template-specific fields must never be sent to an older peer.
pub fn requires_pr_templates(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::GitStatus {
            pr_templates_base: Some(_),
            ..
        } | ClientFrame::GitRunAction {
            pr_template_path: Some(_),
            ..
        }
    )
}

/// Fork-specific fields must not reach an older peer, including explicit false.
pub fn requires_fork_create(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::GitRunAction {
            pr_target_parent: Some(_),
            ..
        } | ClientFrame::GitStatus {
            pr_templates_target_parent: Some(_),
            ..
        }
    )
}

/// Log a remote `VcsDiff` failure on the owner host (#5532).
pub fn log_remote_vcs_diff_error(
    thread_id: &goat2_contracts::ThreadId,
    scope: &goat2_contracts::DiffScope,
    stage: &str,
    err: &goat2_contracts::CommandError,
) {
    tracing::warn!(
        target: "goat2_host_core::ws::remote_panel",
        thread = %thread_id,
        scope = %scope.as_str(),
        stage,
        reason = %err.reason,
        message = %err.message,
        "remote checkpoint diff failed"
    );
}

/// Annotate and log an `Unavailable` remote `VcsDiff` result on the owner host, surfacing critical
/// disk pressure when present (#5532).
pub fn finalize_remote_vcs_diff(
    thread_id: &goat2_contracts::ThreadId,
    scope: &goat2_contracts::DiffScope,
    diff: &mut goat2_contracts::DiffList,
    disk_critical: bool,
) {
    if diff.state != goat2_contracts::DiffListState::Unavailable {
        return;
    }
    if disk_critical {
        let mentions_disk = diff.message.as_deref().is_some_and(|m| {
            let lower = m.to_ascii_lowercase();
            lower.contains("disk_pressure") || lower.contains("disk space")
        });
        if !mentions_disk {
            let base = diff
                .message
                .take()
                .unwrap_or_else(|| "Checkpoint is unavailable.".to_owned());
            diff.message = Some(format!("{base} (disk_pressure: low disk space on host)"));
        }
    }
    tracing::warn!(
        target: "goat2_host_core::ws::remote_panel",
        thread = %thread_id,
        scope = %scope.as_str(),
        disk_critical,
        message = diff.message.as_deref().unwrap_or("unavailable"),
        "remote checkpoint diff returned unavailable"
    );
}

#[cfg(test)]
mod forge_write_tests {
    use super::*;
    #[test]
    fn template_specific_remote_frames_require_peer_capability() {
        for frame in [
            serde_json::json!({"type":"git_status","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","prTemplatesBase":""}),
            serde_json::json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","action":"create_pr","prTemplatePath":".github/pull_request_template.md"}),
        ] {
            let frame: ClientFrame = serde_json::from_value(frame).unwrap();
            assert!(requires_pr_templates(&frame));
        }
        let plain: ClientFrame = serde_json::from_value(serde_json::json!({"type":"git_status","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t"})).unwrap();
        assert!(!requires_pr_templates(&plain));
    }
    #[test]
    fn issue_write_is_an_ambiguous_remote_write() {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({"type":"issue_write","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","issue":{"host":"github.com","repository":"org/repo","number":7},"expectedAccountId":"viewer-1","input":{"kind":"comment","body":"hello"}})).unwrap();
        assert!(is_mutating_panel_frame(&frame));
        assert!(is_forge_write_panel_frame(&frame));
    }

    #[test]
    fn issue_capabilities_are_a_remote_read() {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({"type":"issue_write","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","issue":{"host":"github.com","repository":"org/repo","number":7},"input":{"kind":"capabilities"}})).unwrap();
        assert!(!is_mutating_panel_frame(&frame));
        assert!(!is_forge_write_panel_frame(&frame));
    }

    #[test]
    fn fork_target_fields_require_peer_capability() {
        for value in [true, false] {
            let frame: ClientFrame = serde_json::from_value(serde_json::json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","action":"create_pr","prTargetParent":value})).unwrap();
            assert!(requires_fork_create(&frame));
            let status: ClientFrame = serde_json::from_value(serde_json::json!({"type":"git_status","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","prTemplatesBase":"","prTemplatesTargetParent":value})).unwrap();
            assert!(requires_fork_create(&status));
            assert!(requires_pr_templates(&status));
        }
        let plain: ClientFrame = serde_json::from_value(serde_json::json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","action":"create_pr"})).unwrap();
        assert!(!requires_fork_create(&plain));
    }
    #[test]
    fn assignee_write_is_an_ambiguous_remote_write() {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({"type":"pull_request_set_assignees","reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"org/repo","number":1},"input":{"assignees":["alice"],"assigned":true},"threadId":"t"})).unwrap();
        assert!(is_mutating_panel_frame(&frame));
        assert!(is_forge_write_panel_frame(&frame));
    }
    #[test]
    fn git_pull_is_an_ambiguous_remote_write() {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({"type":"git_pull","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t"})).unwrap();
        assert!(is_mutating_panel_frame(&frame));
        assert!(is_forge_write_panel_frame(&frame));
    }
}

#[cfg(test)]
mod pr_checkout_peer_tests {
    use super::*;
    #[test]
    fn pr_checkout_is_an_ambiguous_remote_write() {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({"type":"git_prepare_pull_request_thread","reqId":"r","clientRequestId":"c","cwd":"/repo","reference":"7","mode":"local","threadId":"t"})).unwrap();
        assert!(is_mutating_panel_frame(&frame));
        assert!(is_forge_write_panel_frame(&frame));
    }
}
