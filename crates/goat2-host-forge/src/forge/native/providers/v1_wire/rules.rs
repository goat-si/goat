//! The helper server's write rules and credential echo check (`apps/forge-helper/src/server.ts`,
//! `pr-writes.ts`), shared by [super::backend::WireBackend].

use serde_json::Value;

use super::super::shared::write_methods::{
    is_base_write_method, is_github_only_method, is_mutation_method,
};
use crate::forge::ForgeError;
use crate::secrets::SecretValue;

pub(super) use super::super::shared::write_methods::BASE_WRITE_METHODS as WRITE_METHODS;

/// Write methods the helper server refuses as `unavailable` for every provider but GitHub.
pub(super) fn github_only(method: &str) -> bool {
    is_github_only_method(method)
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
    is_base_write_method(method)
}

pub(super) fn is_mutation(method: &str) -> bool {
    is_mutation_method(method, false)
}

/// True when any string in `value` (key or value) carries the credential (`containsCredential`).
pub(super) fn contains_secret(value: &Value, secret: &SecretValue) -> bool {
    crate::forge::json_contains_secret(value, secret.expose())
}
