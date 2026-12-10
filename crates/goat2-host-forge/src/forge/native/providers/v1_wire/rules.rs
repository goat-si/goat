//! The helper server's write rules and credential echo check (`apps/forge-helper/src/server.ts`,
//! `pr-writes.ts`), shared by [super::backend::WireBackend].

use serde_json::Value;

use crate::forge::ForgeError;
use crate::secrets::SecretValue;

/// Every PR write method `HelperBackend::dispatch_pr_write` forwards.
pub(super) const WRITE_METHODS: [&str; 28] = [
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

/// Write methods that read only (`pr-writes.ts` `isMutationMethod`).
const READ_ONLY_WRITES: [&str; 11] = [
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

/// Write methods the helper server refuses as `unavailable` for every provider but GitHub.
pub(super) fn github_only(method: &str) -> bool {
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

/// The helper server's `parseWriteRequest` rules that depend on the provider not being GitHub, and
/// its head-guard rules (shapes are already checked by the host's `pr_writes_validation.rs`).
pub(super) fn server_write_checks(method: &str, input: &Value) -> Result<(), ForgeError> {
    let has = |key: &str| input.get(key).is_some();
    let nonempty = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty() && value.trim() == value)
    };
    let only = |keys: &[&str]| {
        input
            .as_object()
            .is_some_and(|object| object.keys().all(|key| keys.contains(&key.as_str())))
    };
    match method {
        "pr.run_action" => {
            let action = input.get("action").and_then(Value::as_str).unwrap_or("");
            let valid = match action {
                // GitHub-only actions.
                "dismiss-review" | "approve-deployment" | "reject-deployment"
                | "dispatch-workflow" => false,
                "cancel-workflow-run" => {
                    nonempty("headSha")
                        && input.get("runId").is_some_and(Value::is_number)
                        && only(&["action", "headSha", "runId"])
                }
                "rerun-failed-checks" => {
                    nonempty("headSha")
                        && !has("stackNumber")
                        && !has("mergeMethod")
                        && !has("updateMethod")
                        && !has("runId")
                }
                "rerun-all-checks" | "enqueue-merge-queue" | "dequeue-merge-queue" => {
                    nonempty("headSha") && only(&["action", "headSha"])
                }
                _ => !has("runId"),
            };
            if !valid || has("workflowId") || has("workflowInputs") {
                return Err(ForgeError::BadRequest);
            }
            let guarded = matches!(
                action,
                "merge"
                    | "enable-auto-merge"
                    | "rerun-failed-checks"
                    | "cancel-workflow-run"
                    | "rerun-all-checks"
                    | "enqueue-merge-queue"
                    | "dequeue-merge-queue"
            );
            if has("headSha") && (!guarded || has("stackNumber")) {
                return Err(ForgeError::WritePrecondition);
            }
        }
        "pr.update_comment" => {
            if matches!(
                input.get("kind").and_then(Value::as_str),
                Some("delete-issue-comment" | "delete-review-comment")
            ) {
                return Err(ForgeError::BadRequest);
            }
        }
        // v1 refuses revision-specific reviews outside GitHub.
        "pr.submit_review" if has("revision") => return Err(ForgeError::WritePrecondition),
        _ => {}
    }
    Ok(())
}

pub(in super::super::super) fn is_write_method(method: &str) -> bool {
    WRITE_METHODS.contains(&method)
}

pub(super) fn is_mutation(method: &str) -> bool {
    is_write_method(method) && !READ_ONLY_WRITES.contains(&method)
}

/// True when any string in `value` (key or value) carries the credential (`containsCredential`).
pub(super) fn contains_secret(value: &Value, secret: &SecretValue) -> bool {
    let secret = secret.expose();
    if secret.is_empty() {
        return false;
    }
    match value {
        Value::String(text) => text.contains(secret),
        Value::Array(items) => items.iter().any(|item| contains_secret_str(item, secret)),
        Value::Object(map) => map
            .iter()
            .any(|(key, item)| key.contains(secret) || contains_secret_str(item, secret)),
        _ => false,
    }
}

fn contains_secret_str(value: &Value, secret: &str) -> bool {
    match value {
        Value::String(text) => text.contains(secret),
        Value::Array(items) => items.iter().any(|item| contains_secret_str(item, secret)),
        Value::Object(map) => map
            .iter()
            .any(|(key, item)| key.contains(secret) || contains_secret_str(item, secret)),
        _ => false,
    }
}
