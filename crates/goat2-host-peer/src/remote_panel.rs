//! The closed deserializer for peer UI panel frames (`PeerRpcBody::UiThreadPanel`) and the panel
//! frame's thread id and machine, moved unchanged from goat2-host `ws/remote_panel/mod.rs` (PART_HOT Wave 0b).

use goat2_contracts::{ClientFrame, MachineRef, ThreadId};
use serde_json::Value;

const ALLOWED_PANEL_TYPES: &[&str] = &[
    "workspace_list_entries",
    "workspace_read_file",
    "workspace_write_file",
    "workspace_create_directory",
    "workspace_git_status",
    "workspace_search_entries",
    "workspace_search_contents",
    "terminal_open",
    "terminal_open_tui",
    "terminal_list",
    "terminal_close",
    "terminal_clear",
    "terminal_restart",
    "terminal_input",
    "terminal_resize",
    "vcs_commits",
    "vcs_diff",
    "vcs_patch",
    "vcs_diff_file_contents",
    // ui_thread_control.branch/1: the restore plan of a thread, its apply and its undo.
    "checkpoint_restore",
    "checkpoint_redo",
    "vcs_refresh_upstream",
    "list_refs",
    "git_status",
    "git_run_action",
    "git_pull",
    "git_create_branch",
    "git_checkout_branch",
    "git_prepare_pull_request_thread",
    "git_init",
    "git_apply_patch",
    "publish_repository",
    "git_delete_branch",
    "forge_providers",
    "pull_request_list",
    "pull_request_search",
    "pull_request_get",
    "pull_request_run_action",
    "pull_request_update",
    "pull_request_comment",
    "pull_request_update_comment",
    "pull_request_submit_review",
    "pull_request_reply_thread",
    "pull_request_set_thread_resolution",
    "pull_request_set_reaction",
    "pull_request_set_file_viewed",
    "pull_request_request_reviewers",
    "pull_request_set_labels",
    "pull_request_capabilities",
    "pull_request_reviewer_candidates",
    "pull_request_set_assignees",
    "pull_request_assignee_candidates",
    "pull_request_milestone_candidates",
    "pull_request_set_milestone",
    "pull_request_label_candidates",
    "pull_request_base_candidates",
    "pull_request_workflow_runs",
    "pull_request_deployments",
    "issue_get",
    "issue_comments",
    "issue_search",
    "issue_write",
    "pull_request_check_log",
    "pull_request_timeline",
    "pull_request_viewed_files",
    "pull_request_diff",
    "pull_request_diff_file_contents",
    "pull_request_linked_threads",
    "thread_pull_request",
    "link_thread_pull_request",
    "unlink_thread_pull_request",
    "watch_thread_pull_request",
    // ui_remote_panels.skills/1: the thread's own skill roots (the owner ignores any cwd).
    "rescan_global_skills",
    // ui_remote_settings.codex_hooks/1: thread-scoped Codex hooks (the owner ignores any cwd).
    "codex_hooks",
    // The person closed a Browser tab of the thread (its host-served live view) on another machine.
    "live_view_close_tab",
];

/// Closed deserializer for `PeerRpcBody::UiThreadPanel`: accepts only thread-scoped panel frames
/// and refuses any frame targeting a third host (`machine` must be absent on the owning host).
pub fn deserialize_ui_thread_panel<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Box<ClientFrame>, D::Error> {
    use serde::Deserialize;
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("expected UI panel frame"))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| D::Error::custom("missing UI panel frame type"))?;
    if !ALLOWED_PANEL_TYPES.contains(&kind) {
        return Err(D::Error::custom("unsupported UI panel frame"));
    }
    if object.contains_key("machine") {
        return Err(D::Error::custom("peer panel frame must not carry machine"));
    }
    let frame: ClientFrame = serde_json::from_value(value).map_err(D::Error::custom)?;
    if panel_thread_id(&frame).is_none() {
        return Err(D::Error::custom("peer panel frame requires threadId"));
    }
    Ok(Box::new(frame))
}

pub fn panel_thread_id(frame: &ClientFrame) -> Option<&ThreadId> {
    match frame {
        ClientFrame::WorkspaceListEntries { thread_id, .. }
        | ClientFrame::WorkspaceReadFile { thread_id, .. }
        | ClientFrame::WorkspaceAssetUrl { thread_id, .. }
        | ClientFrame::WorkspaceGitStatus { thread_id, .. }
        | ClientFrame::WorkspaceSearchEntries { thread_id, .. }
        | ClientFrame::WorkspaceSearchContents { thread_id, .. }
        | ClientFrame::SubscribeWorkspace { thread_id, .. }
        | ClientFrame::TerminalClose { thread_id, .. }
        | ClientFrame::TerminalClear { thread_id, .. }
        | ClientFrame::TerminalRestart { thread_id, .. }
        | ClientFrame::SubscribeTerminal { thread_id, .. }
        | ClientFrame::TerminalInput { thread_id, .. }
        | ClientFrame::TerminalResize { thread_id, .. }
        | ClientFrame::ListRefs { thread_id, .. }
        | ClientFrame::GitStatus { thread_id, .. }
        | ClientFrame::GitPull { thread_id, .. }
        | ClientFrame::GitRunAction { thread_id, .. }
        | ClientFrame::GitCreateBranch { thread_id, .. }
        | ClientFrame::GitCheckoutBranch { thread_id, .. }
        | ClientFrame::GitPreparePullRequestThread { thread_id, .. }
        | ClientFrame::GitInit { thread_id, .. }
        | ClientFrame::GitApplyPatch { thread_id, .. }
        | ClientFrame::PublishRepository { thread_id, .. }
        | ClientFrame::GitDeleteBranch { thread_id, .. }
        | ClientFrame::ForgeProviders { thread_id, .. }
        | ClientFrame::PullRequestList { thread_id, .. }
        | ClientFrame::PullRequestSearch { thread_id, .. }
        | ClientFrame::PullRequestGet { thread_id, .. }
        | ClientFrame::IssueWrite { thread_id, .. }
        | ClientFrame::PullRequestRunAction { thread_id, .. }
        | ClientFrame::PullRequestUpdate { thread_id, .. }
        | ClientFrame::PullRequestComment { thread_id, .. }
        | ClientFrame::PullRequestUpdateComment { thread_id, .. }
        | ClientFrame::PullRequestSubmitReview { thread_id, .. }
        | ClientFrame::PullRequestReplyThread { thread_id, .. }
        | ClientFrame::PullRequestSetThreadResolution { thread_id, .. }
        | ClientFrame::PullRequestSetReaction { thread_id, .. }
        | ClientFrame::PullRequestSetFileViewed { thread_id, .. }
        | ClientFrame::PullRequestRequestReviewers { thread_id, .. }
        | ClientFrame::PullRequestSetLabels { thread_id, .. }
        | ClientFrame::PullRequestSetMilestone { thread_id, .. }
        | ClientFrame::PullRequestSetAssignees { thread_id, .. }
        | ClientFrame::PullRequestCapabilities { thread_id, .. }
        | ClientFrame::PullRequestReviewerCandidates { thread_id, .. }
        | ClientFrame::PullRequestLabelCandidates { thread_id, .. }
        | ClientFrame::PullRequestBaseCandidates { thread_id, .. }
        | ClientFrame::PullRequestMilestoneCandidates { thread_id, .. }
        | ClientFrame::PullRequestAssigneeCandidates { thread_id, .. }
        | ClientFrame::PullRequestCheckLog { thread_id, .. }
        | ClientFrame::IssueGet { thread_id, .. }
        | ClientFrame::IssueComments { thread_id, .. }
        | ClientFrame::IssueSearch { thread_id, .. }
        | ClientFrame::PullRequestWorkflowRuns { thread_id, .. }
        | ClientFrame::PullRequestDeployments { thread_id, .. }
        | ClientFrame::PullRequestTimeline { thread_id, .. }
        | ClientFrame::PullRequestViewedFiles { thread_id, .. }
        | ClientFrame::PullRequestDiff { thread_id, .. }
        | ClientFrame::PullRequestDiffFileContents { thread_id, .. }
        | ClientFrame::PullRequestLinkedThreads { thread_id, .. }
        | ClientFrame::SubscribePullRequest { thread_id, .. }
        | ClientFrame::SubscribeVcsStatus { thread_id, .. }
        | ClientFrame::SubscribeVcsBranch { thread_id, .. }
        | ClientFrame::VcsRefreshUpstream { thread_id, .. }
        | ClientFrame::RescanGlobalSkills { thread_id, .. }
        | ClientFrame::CodexHooks {
            request:
                goat2_contracts::CodexHooksRequest::List { thread_id, .. }
                | goat2_contracts::CodexHooksRequest::Update { thread_id, .. },
            ..
        } => thread_id.as_ref(),
        ClientFrame::WorkspaceWriteFile { thread_id, .. }
        | ClientFrame::WorkspaceCreateDirectory { thread_id, .. }
        | ClientFrame::TerminalOpen { thread_id, .. }
        | ClientFrame::TerminalOpenTui { thread_id, .. }
        | ClientFrame::TerminalList { thread_id, .. }
        | ClientFrame::VcsCommits { thread_id, .. }
        | ClientFrame::VcsDiff { thread_id, .. }
        | ClientFrame::VcsPatch { thread_id, .. }
        | ClientFrame::VcsDiffFileContents { thread_id, .. }
        | ClientFrame::CheckpointRestore { thread_id, .. }
        | ClientFrame::CheckpointRedo { thread_id, .. }
        | ClientFrame::ThreadPullRequest { thread_id, .. }
        | ClientFrame::LinkThreadPullRequest { thread_id, .. }
        | ClientFrame::UnlinkThreadPullRequest { thread_id, .. }
        | ClientFrame::WatchThreadPullRequest { thread_id, .. }
        | ClientFrame::SubscribePreviewFrames { thread_id, .. }
        | ClientFrame::LiveViewTakeControl { thread_id, .. }
        | ClientFrame::LiveViewReleaseControl { thread_id, .. }
        | ClientFrame::LiveViewInput { thread_id, .. }
        | ClientFrame::LiveViewNavigate { thread_id, .. }
        | ClientFrame::LiveViewCloseTab { thread_id, .. } => Some(thread_id),
        _ => None,
    }
}

pub fn panel_machine(frame: &ClientFrame) -> Option<&MachineRef> {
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
        | ClientFrame::LiveViewCloseTab { machine, .. } => machine.as_ref(),
        _ => None,
    }
}

#[cfg(test)]
#[path = "remote_panel_tests.rs"]
mod tests;
