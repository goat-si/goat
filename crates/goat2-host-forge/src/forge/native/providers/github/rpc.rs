//! The helper RPC surface of the GitHub driver, one handler per method. Each handler takes the
//! helper's params (without `credential`) and answers the JSON the helper answered, or the host
//! error `HelperBackend` made of the helper's error code.

use serde_json::Value;

use super::transport::Ctx;
use super::{
    actions, activity, activity_feed, capabilities, checkout, ci, detail, diff, identity,
    issue_writes, issues, list, metadata, people, quota, repository, review_writes, search, status,
    summary, timeline, viewed, watch,
};
use crate::forge::ForgeError;

/// Every helper method the GitHub driver serves (reads, writes and candidates); the replay
/// harness resolves fixture methods against it.
#[cfg(test)]
pub(crate) const METHODS: [&str; 49] = [
    "pr.get",
    "pr.checkout_info",
    "pr.detail",
    "pr.activity",
    "pr.list",
    "pr.search",
    "issue.get",
    "issue.comments",
    "issue.search",
    "pr.timeline",
    "pr.diff",
    "pr.diff_file_contents",
    "forge.providers",
    "repository.parent",
    "pr.viewed_files",
    "quota.spend",
    "pr.workflow_runs",
    "pr.check_log",
    "pr.deployments",
    "issue.capabilities",
    "issue.candidates",
    "issue.create",
    "issue.comment",
    "issue.update",
    "issue.state",
    "pr.capabilities",
    "pr.routing_identity",
    "pr.merge_hold",
    "pr.run_action",
    "pr.stack_action",
    "pr.update",
    "pr.comment",
    "pr.update_comment",
    "pr.submit_review",
    "pr.reply_thread",
    "pr.set_thread_resolution",
    "pr.set_reaction",
    "pr.set_file_viewed",
    "pr.reviewer_candidates",
    "pr.request_reviewers",
    "pr.label_candidates",
    "pr.base_candidates",
    "pr.set_labels",
    "pr.assignee_candidates",
    "pr.set_assignees",
    "pr.milestone_candidates",
    "pr.set_milestone",
    "pr.watch_fingerprints",
    "repo.activity_feed",
];

pub(crate) async fn call(cx: &Ctx, method: &str, params: &Value) -> Result<Value, ForgeError> {
    match method {
        "pr.get" => summary::rpc_get(cx, params).await,
        "pr.checkout_info" => checkout::rpc_checkout_info(cx, params).await,
        "pr.detail" => detail::rpc_detail(cx, params).await,
        "pr.activity" => activity::rpc_activity(cx, params).await,
        "pr.list" => list::rpc_list(cx, params).await,
        "pr.search" => search::rpc_search(cx, params).await,
        "issue.get" => issues::rpc_issue_get(cx, params).await,
        "issue.comments" => issues::rpc_issue_comments(cx, params).await,
        "issue.search" => issues::rpc_issue_search(cx, params).await,
        "pr.timeline" => timeline::rpc_timeline(cx, params).await,
        "pr.diff" => diff::rpc_diff(cx, params).await,
        "pr.diff_file_contents" => diff::rpc_diff_file_contents(cx, params).await,
        "forge.providers" => status::rpc_providers(cx, params).await,
        "repository.parent" => repository::rpc_repository_parent(cx, params).await,
        "pr.viewed_files" => viewed::rpc_viewed_files(cx, params).await,
        "quota.spend" => quota::rpc_quota_spend(cx, params).await,
        "pr.workflow_runs" => ci::rpc_workflow_runs(cx, params).await,
        "pr.check_log" => ci::rpc_check_log(cx, params).await,
        "pr.deployments" => ci::rpc_deployments(cx, params).await,
        "issue.capabilities" => issue_writes::rpc_issue_capabilities(cx, params).await,
        "issue.candidates" => issue_writes::rpc_issue_candidates(cx, params).await,
        "issue.create" | "issue.comment" | "issue.update" | "issue.state" => {
            issue_writes::rpc_issue_write(cx, params, method).await
        }
        "pr.capabilities" => capabilities::rpc_capabilities(cx, params).await,
        "pr.routing_identity" => identity::rpc_routing_identity(cx, params).await,
        "pr.merge_hold" => capabilities::rpc_merge_hold(cx, params).await,
        "pr.stack_action" => actions::layers::run(cx, params).await,
        "pr.run_action" => actions::rpc_run_action(cx, params).await,
        "pr.update" => review_writes::rpc_update(cx, params).await,
        "pr.comment" => review_writes::rpc_comment(cx, params).await,
        "pr.update_comment" => review_writes::rpc_update_comment(cx, params).await,
        "pr.submit_review" => review_writes::rpc_submit_review(cx, params).await,
        "pr.reply_thread" => review_writes::rpc_reply_thread(cx, params).await,
        "pr.set_thread_resolution" => review_writes::rpc_set_thread_resolution(cx, params).await,
        "pr.set_reaction" => review_writes::rpc_set_reaction(cx, params).await,
        "pr.set_file_viewed" => review_writes::rpc_set_file_viewed(cx, params).await,
        "pr.reviewer_candidates" => metadata::rpc_reviewer_candidates(cx, params).await,
        "pr.request_reviewers" => metadata::rpc_request_reviewers(cx, params).await,
        "pr.label_candidates" => metadata::rpc_label_candidates(cx, params).await,
        "pr.base_candidates" => metadata::rpc_base_candidates(cx, params).await,
        "pr.set_labels" => metadata::rpc_set_labels(cx, params).await,
        "pr.assignee_candidates" => people::rpc_assignee_candidates(cx, params).await,
        "pr.set_assignees" => people::rpc_set_assignees(cx, params).await,
        "pr.milestone_candidates" => people::rpc_milestone_candidates(cx, params).await,
        "pr.set_milestone" => people::rpc_set_milestone(cx, params).await,
        "pr.watch_fingerprints" => watch::rpc_watch_fingerprints(cx, params).await,
        "repo.activity_feed" => activity_feed::rpc_activity_feed(cx, params).await,
        _ => Err(ForgeError::BadRequest),
    }
}
