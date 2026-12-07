//! Closed PR write frames. v1 apps/server/src/ws.ts:2564-2600.
use super::*;
macro_rules! closed_write {
    ($name:ident, $payload:ty) => {
        #[allow(clippy::type_complexity)]
        pub(super) fn $name<'de, D: serde::Deserializer<'de>>(
            d: D,
        ) -> Result<
            (
                String,
                String,
                crate::ProjectText,
                crate::PullRequestRef,
                $payload,
                Option<ThreadId>,
                Option<crate::MachineRef>,
            ),
            D::Error,
        > {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Raw {
                #[serde(deserialize_with = "client_frame_id")]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                client_request_id: String,
                cwd: crate::ProjectText,
                pull_request: crate::PullRequestRef,
                input: $payload,
                #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
                thread_id: Option<ThreadId>,
                #[serde(default, deserialize_with = "closed_optional_machine_ref")]
                machine: Option<crate::MachineRef>,
            }
            let r = Raw::deserialize(d)
                .map_err(|_| serde::de::Error::custom("invalid client frame"))?;
            if !valid_pr_ref(&r.pull_request) {
                return Err(serde::de::Error::custom("invalid client frame"));
            }
            Ok((
                r.req_id,
                r.client_request_id,
                r.cwd,
                r.pull_request,
                r.input,
                r.thread_id,
                r.machine,
            ))
        }
    };
}
closed_write!(closed_pr_run_action, crate::PullRequestActionWireInput);
closed_write!(closed_pr_update, crate::PullRequestUpdateWireInput);
closed_write!(closed_pr_comment, crate::PullRequestCommentWireInput);
closed_write!(
    closed_pr_update_comment,
    crate::PullRequestCommentUpdateWireInput
);
closed_write!(
    closed_pr_submit_review,
    crate::PullRequestSubmitReviewWireInput
);
closed_write!(
    closed_pr_reply_thread,
    crate::PullRequestThreadReplyWireInput
);
closed_write!(
    closed_pr_set_thread_resolution,
    crate::PullRequestThreadResolutionWireInput
);
closed_write!(closed_pr_set_reaction, crate::PullRequestReactionWireInput);
closed_write!(
    closed_pr_set_file_viewed,
    crate::PullRequestFileViewedWireInput
);
closed_write!(
    closed_pr_request_reviewers,
    crate::PullRequestReviewerRequestWireInput
);
closed_write!(closed_pr_set_labels, crate::PullRequestLabelChangeWireInput);
closed_write!(
    closed_pr_set_assignees,
    crate::PullRequestAssigneeChangeWireInput
);
closed_write!(
    closed_pr_assignee_candidates,
    crate::PullRequestAssigneeCandidatesWireInput
);
closed_write!(
    closed_pr_reviewer_candidates,
    crate::PullRequestReviewerCandidatesWireInput
);
closed_write!(
    closed_pr_label_candidates,
    crate::PullRequestLabelCandidatesWireInput
);
closed_write!(
    closed_pr_milestone_candidates,
    crate::PullRequestMilestoneCandidatesWireInput
);
closed_write!(
    closed_pr_set_milestone,
    crate::PullRequestMilestoneChangeWireInput
);
#[allow(clippy::type_complexity)]
pub(super) fn closed_pr_capabilities<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        crate::PullRequestRef,
        Option<String>,
        Option<ThreadId>,
        Option<crate::MachineRef>,
    ),
    D::Error,
> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        expected_account_id: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !valid_pr_ref(&r.pull_request) {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.pull_request,
        r.expected_account_id,
        r.thread_id,
        r.machine,
    ))
}
