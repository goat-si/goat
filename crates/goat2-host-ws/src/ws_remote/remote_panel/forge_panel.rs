use goat2_contracts::{ClientFrame, CommandError, ThreadId};
use goat2_host_core::core::Host;
use goat2_host_ports::ws::remote_panel::validate::{
    WorkspaceAccess, canonical_project_text, validate_peer_git_repo_boundary,
    validate_peer_thread_cwd,
};
use serde_json::Value;

use crate::api::{Reason, WsHost, command_error};

pub(super) async fn execute_forge_panel(
    host: &Host,
    thread_id: &ThreadId,
    frame: Box<ClientFrame>,
) -> Result<Value, CommandError> {
    match *frame {
        mut frame @ (ClientFrame::GitStatus { .. }
        | ClientFrame::VcsRefreshUpstream { .. }
        | ClientFrame::ForgeProviders { .. }
        | ClientFrame::PullRequestList { .. }
        | ClientFrame::PullRequestSearch { .. }
        | ClientFrame::PullRequestGet { .. }
        | ClientFrame::PullRequestCapabilities { .. }
        | ClientFrame::PullRequestReviewerCandidates { .. }
        | ClientFrame::PullRequestLabelCandidates { .. }
        | ClientFrame::PullRequestBaseCandidates { .. }
        | ClientFrame::PullRequestMilestoneCandidates { .. }
        | ClientFrame::PullRequestAssigneeCandidates { .. }
        | ClientFrame::PullRequestCheckLog { .. }
        | ClientFrame::IssueGet { .. }
        | ClientFrame::IssueComments { .. }
        | ClientFrame::IssueSearch { .. }
        | ClientFrame::IssueWrite { .. }
        | ClientFrame::PullRequestWorkflowRuns { .. }
        | ClientFrame::PullRequestDeployments { .. }
        | ClientFrame::PullRequestTimeline { .. }
        | ClientFrame::PullRequestViewedFiles { .. }
        | ClientFrame::PullRequestDiff { .. }
        | ClientFrame::PullRequestDiffFileContents { .. }
        | ClientFrame::PullRequestLinkedThreads { .. }
        | ClientFrame::ThreadPullRequest { .. })
            if !matches!(&frame, ClientFrame::IssueWrite { input, .. } if input.is_mutation()) =>
        {
            let cwd_opt = match &frame {
                ClientFrame::GitStatus { cwd, .. }
                | ClientFrame::VcsRefreshUpstream { cwd, .. }
                | ClientFrame::PullRequestList { cwd, .. }
                | ClientFrame::PullRequestSearch { cwd, .. }
                | ClientFrame::PullRequestGet { cwd, .. }
                | ClientFrame::PullRequestCapabilities { cwd, .. }
                | ClientFrame::PullRequestReviewerCandidates { cwd, .. }
                | ClientFrame::PullRequestLabelCandidates { cwd, .. }
                | ClientFrame::PullRequestBaseCandidates { cwd, .. }
                | ClientFrame::PullRequestMilestoneCandidates { cwd, .. }
                | ClientFrame::PullRequestAssigneeCandidates { cwd, .. }
                | ClientFrame::PullRequestCheckLog { cwd, .. }
                | ClientFrame::IssueGet { cwd, .. }
                | ClientFrame::IssueComments { cwd, .. }
                | ClientFrame::IssueSearch { cwd, .. }
                | ClientFrame::IssueWrite { cwd, .. }
                | ClientFrame::PullRequestWorkflowRuns { cwd, .. }
                | ClientFrame::PullRequestDeployments { cwd, .. }
                | ClientFrame::PullRequestTimeline { cwd, .. }
                | ClientFrame::PullRequestViewedFiles { cwd, .. }
                | ClientFrame::PullRequestDiff { cwd, .. }
                | ClientFrame::PullRequestDiffFileContents { cwd, .. }
                | ClientFrame::PullRequestLinkedThreads { cwd, .. } => Some(cwd.as_str()),
                ClientFrame::ForgeProviders { cwd, .. } => cwd.as_ref().map(|c| c.as_str()),
                ClientFrame::ThreadPullRequest { .. } => None,
                _ => None,
            };
            if let Some(ws) =
                validate_peer_thread_cwd(host, thread_id, cwd_opt, WorkspaceAccess::Read).await?
            {
                validate_peer_git_repo_boundary(&ws).await?;
                let canonical = canonical_project_text(&ws.canonical_cwd)?;
                match &mut frame {
                    ClientFrame::GitStatus { cwd, .. }
                    | ClientFrame::VcsRefreshUpstream { cwd, .. }
                    | ClientFrame::PullRequestList { cwd, .. }
                    | ClientFrame::PullRequestSearch { cwd, .. }
                    | ClientFrame::PullRequestGet { cwd, .. }
                    | ClientFrame::PullRequestCapabilities { cwd, .. }
                    | ClientFrame::PullRequestReviewerCandidates { cwd, .. }
                    | ClientFrame::PullRequestLabelCandidates { cwd, .. }
                    | ClientFrame::PullRequestBaseCandidates { cwd, .. }
                    | ClientFrame::PullRequestMilestoneCandidates { cwd, .. }
                    | ClientFrame::PullRequestAssigneeCandidates { cwd, .. }
                    | ClientFrame::PullRequestCheckLog { cwd, .. }
                    | ClientFrame::IssueGet { cwd, .. }
                    | ClientFrame::IssueComments { cwd, .. }
                    | ClientFrame::IssueSearch { cwd, .. }
                    | ClientFrame::IssueWrite { cwd, .. }
                    | ClientFrame::PullRequestWorkflowRuns { cwd, .. }
                    | ClientFrame::PullRequestDeployments { cwd, .. }
                    | ClientFrame::PullRequestTimeline { cwd, .. }
                    | ClientFrame::PullRequestViewedFiles { cwd, .. }
                    | ClientFrame::PullRequestDiff { cwd, .. }
                    | ClientFrame::PullRequestDiffFileContents { cwd, .. }
                    | ClientFrame::PullRequestLinkedThreads { cwd, .. } => *cwd = canonical,
                    ClientFrame::ForgeProviders { cwd, .. } => *cwd = Some(canonical),
                    _ => {}
                }
            }
            let Ok(taken) = crate::forge::ws::take_read_frame(frame) else {
                return Err(command_error(Reason::InvalidRequest, "invalid forge read"));
            };
            host.reserve_read(taken.key(), taken.args()).await?;
            let forge = WsHost::forge(host)
                .ok_or_else(|| crate::forge::ws::missing_forge_error(&taken.request))?;
            let value = Box::pin(crate::forge::ws::execute_read_scoped(
                host,
                &forge,
                taken.request,
                Some(thread_id),
            ))
            .await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        mut frame @ (ClientFrame::GitPull { .. }
        | ClientFrame::IssueWrite { .. }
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
        | ClientFrame::GitRunAction { .. }
        | ClientFrame::GitCreateBranch { .. }
        | ClientFrame::GitCheckoutBranch { .. }
        | ClientFrame::GitPreparePullRequestThread { .. }
        | ClientFrame::GitInit { .. }
        | ClientFrame::GitApplyPatch { .. }
        | ClientFrame::PublishRepository { .. }
        | ClientFrame::GitDeleteBranch { .. }) => {
            // The pull request checkout checks the Git boundary in its durable command handler, after
            // its reservation is persisted; other panel writes check it here.
            let checks_boundary =
                !matches!(&frame, ClientFrame::GitPreparePullRequestThread { .. });
            let cwd = match &mut frame {
                ClientFrame::GitPull { cwd, .. }
                | ClientFrame::GitRunAction { cwd, .. }
                | ClientFrame::IssueWrite { cwd, .. }
                | ClientFrame::PullRequestRunAction { cwd, .. }
                | ClientFrame::PullRequestUpdate { cwd, .. }
                | ClientFrame::PullRequestComment { cwd, .. }
                | ClientFrame::PullRequestUpdateComment { cwd, .. }
                | ClientFrame::PullRequestSubmitReview { cwd, .. }
                | ClientFrame::PullRequestReplyThread { cwd, .. }
                | ClientFrame::PullRequestSetThreadResolution { cwd, .. }
                | ClientFrame::PullRequestSetReaction { cwd, .. }
                | ClientFrame::PullRequestSetFileViewed { cwd, .. }
                | ClientFrame::PullRequestRequestReviewers { cwd, .. }
                | ClientFrame::PullRequestSetLabels { cwd, .. }
                | ClientFrame::PullRequestSetMilestone { cwd, .. }
                | ClientFrame::PullRequestSetAssignees { cwd, .. }
                | ClientFrame::GitCreateBranch { cwd, .. }
                | ClientFrame::GitCheckoutBranch { cwd, .. }
                | ClientFrame::GitPreparePullRequestThread { cwd, .. }
                | ClientFrame::GitInit { cwd, .. }
                | ClientFrame::GitApplyPatch { cwd, .. }
                | ClientFrame::PublishRepository { cwd, .. }
                | ClientFrame::GitDeleteBranch { cwd, .. } => cwd,
                _ => unreachable!(),
            };
            let ws = validate_peer_thread_cwd(
                host,
                thread_id,
                Some(cwd.as_str()),
                WorkspaceAccess::Write,
            )
            .await?
            .ok_or_else(|| {
                command_error(Reason::NotAvailable, "Thread has no workspace folder.")
            })?;
            if checks_boundary {
                validate_peer_git_repo_boundary(&ws).await?;
            }
            *cwd = canonical_project_text(&ws.canonical_cwd)?;
            let value = super::super::remote_settings::boxed_command(host, frame).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        frame @ (ClientFrame::LinkThreadPullRequest { .. }
        | ClientFrame::UnlinkThreadPullRequest { .. }
        | ClientFrame::WatchThreadPullRequest { .. }) => {
            validate_peer_thread_cwd(host, thread_id, None, WorkspaceAccess::Write).await?;
            let value = super::super::remote_settings::boxed_command(host, frame).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote panel frame",
        )),
    }
}
