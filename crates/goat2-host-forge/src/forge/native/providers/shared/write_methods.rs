//! Shared PR/issue write-method allowlists, mutation classification, and field tables.
//!
//! GitHub alone dispatches `pr.stack_action` (29 methods); all other providers use the 28-method
//! base table (`BASE_WRITE_METHODS`).

/// The 28 base write/candidate methods shared across non-GitHub providers.
pub(crate) const BASE_WRITE_METHODS: [&str; 28] = [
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
];

/// GitHub's 29 write/candidate methods (the 28 base methods plus `pr.stack_action`).
pub(crate) const GITHUB_WRITE_METHODS: [&str; 29] = [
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
];

/// Write methods that only read (`isMutationMethod` in `pr-writes.ts`).
pub(crate) const READ_ONLY_WRITE_METHODS: [&str; 11] = [
    "issue.capabilities",
    "issue.candidates",
    "pr.capabilities",
    "pr.routing_identity",
    "pr.merge_hold",
    "pr.reviewer_candidates",
    "pr.label_candidates",
    "pr.base_candidates",
    "pr.assignee_candidates",
    "pr.milestone_candidates",
    "pr.watch_fingerprints",
];

pub(crate) fn is_base_write_method(method: &str) -> bool {
    BASE_WRITE_METHODS.contains(&method)
}

pub(crate) fn is_github_write_method(method: &str) -> bool {
    GITHUB_WRITE_METHODS.contains(&method)
}

pub(crate) fn is_mutation_method(method: &str, allow_stack_action: bool) -> bool {
    let known = if allow_stack_action {
        is_github_write_method(method)
    } else {
        is_base_write_method(method)
    };
    known && !READ_ONLY_WRITE_METHODS.contains(&method)
}

/// Write methods available on GitHub only (refused as `Unavailable` on other providers).
pub(crate) fn is_github_only_method(method: &str) -> bool {
    method.starts_with("issue.")
        || matches!(
            method,
            "pr.assignee_candidates"
                | "pr.set_assignees"
                | "pr.milestone_candidates"
                | "pr.set_milestone"
                | "pr.watch_fingerprints"
        )
}

/// Allowed input field names for the 28 base write methods (`parseWriteRequest` / `METHODS`).
pub(crate) fn allowed_base_write_fields(method: &str) -> Option<&'static [&'static str]> {
    Some(match method {
        "issue.capabilities"
        | "pr.capabilities"
        | "pr.routing_identity"
        | "pr.merge_hold"
        | "pr.label_candidates"
        | "pr.base_candidates" => &[],
        "issue.candidates"
        | "pr.reviewer_candidates"
        | "pr.assignee_candidates"
        | "pr.milestone_candidates" => &["query"],
        "issue.create" | "issue.update" => &["title", "body", "labels", "assignees"],
        "issue.comment" | "pr.comment" => &["body"],
        "issue.state" => &["state", "stateReason"],
        "pr.run_action" => &[
            "action",
            "headSha",
            "mergeMethod",
            "updateMethod",
            "stackNumber",
            "expectedStackHeads",
            "replyWithSummary",
            "runId",
            "reviewId",
            "message",
            "workflowId",
            "workflowInputs",
            "environmentIds",
        ],
        "pr.update" => &["title", "body", "maintainerCanModify", "baseRefName"],
        "pr.update_comment" => &["commentId", "kind", "body"],
        "pr.submit_review" => &["expectedHeadSha", "verdict", "body", "comments", "revision"],
        "pr.reply_thread" => &["threadId", "body"],
        "pr.set_thread_resolution" => &["threadId", "resolved"],
        "pr.set_reaction" => &["subjectId", "content", "reacted"],
        "pr.set_file_viewed" => &["path", "viewed"],
        "pr.request_reviewers" => &["reviewers", "requested"],
        "pr.set_labels" => &["labels", "applied"],
        "pr.set_assignees" => &["assignees", "assigned"],
        "pr.set_milestone" => &["milestone"],
        "pr.watch_fingerprints" => &["items"],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_action_is_github_only_and_mutating() {
        assert!(!is_base_write_method("pr.stack_action"));
        assert!(is_github_write_method("pr.stack_action"));
        assert!(!is_mutation_method("pr.stack_action", false));
        assert!(is_mutation_method("pr.stack_action", true));
        assert!(!is_mutation_method("pr.capabilities", true));
        assert!(is_github_only_method("issue.create"));
        assert!(is_github_only_method("pr.watch_fingerprints"));
        assert!(!is_github_only_method("pr.comment"));
    }
}
