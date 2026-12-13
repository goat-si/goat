//! `pr.run_action`: the helper's request checks (`parseWriteRequest` in
//! `apps/forge-helper/src/pr-writes.ts`), then one handler per family of actions:
//!
//! - [v1]: actions v1 `GitHubPullRequestProvider.runAction` performs (merge, ready, draft, close,
//!   reopen, delete-branch, update-branch, enable/disable-auto-merge, revert, approve-workflows);
//! - [ci]: actions on checks, runs and deployments the helper performs itself (rerun-failed-checks,
//!   rerun-all-checks, cancel-workflow-run, dispatch-workflow, approve/reject-deployment);
//! - [queue]: dismiss-review and enqueue/dequeue-merge-queue.

use serde_json::{Map, Value};

use super::transport::Ctx;
use crate::forge::ForgeError;

#[path = "actions_ci.rs"]
mod ci;
#[path = "actions_layers.rs"]
pub(super) mod layers;
#[path = "actions_queue.rs"]
mod queue;
#[cfg(test)]
#[path = "actions_tests.rs"]
mod tests;
#[path = "actions_v1.rs"]
mod v1;

/// Every action the helper accepts.
pub(crate) const ACTIONS: [&str; 20] = [
    "merge",
    "ready",
    "draft",
    "close",
    "reopen",
    "delete-branch",
    "update-branch",
    "enable-auto-merge",
    "disable-auto-merge",
    "revert",
    "approve-workflows",
    "rerun-failed-checks",
    "cancel-workflow-run",
    "dismiss-review",
    "rerun-all-checks",
    "enqueue-merge-queue",
    "dequeue-merge-queue",
    "dispatch-workflow",
    "approve-deployment",
    "reject-deployment",
];

const FIELDS: [&str; 13] = [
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
];
const BASE: [&str; 6] = [
    "cwd",
    "host",
    "repository",
    "number",
    "credential",
    "pauses",
];
/// Actions that may name the head the caller saw.
const HEAD_GUARDED: [&str; 10] = [
    "merge",
    "enable-auto-merge",
    "rerun-failed-checks",
    "cancel-workflow-run",
    "rerun-all-checks",
    "enqueue-merge-queue",
    "dequeue-merge-queue",
    "dispatch-workflow",
    "approve-deployment",
    "reject-deployment",
];

fn js_len(value: &str) -> usize {
    value.encode_utf16().count()
}
/// `text(value, max)`.
fn text(value: Option<&Value>, max: usize) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|s| js_len(s) <= max)
}
/// `nonempty(value)`: a non-empty string without surrounding whitespace.
fn nonempty(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty() && s.trim() == s)
}
fn one_of(value: Option<&Value>, values: &[&str]) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|s| values.contains(&s))
}
/// `positive(value)`: a safe integer above zero.
fn positive(value: &Value) -> bool {
    let integral = value
        .as_u64()
        .map(|n| n as f64)
        .or_else(|| value.as_f64().filter(|f| f.fract() == 0.0));
    integral.is_some_and(|n| n > 0.0 && n <= 9_007_199_254_740_991.0)
}
fn optional(input: &Map<String, Value>, key: &str, check: impl Fn(&Value) -> bool) -> bool {
    input.get(key).is_none_or(check)
}
fn only_keys(input: &Map<String, Value>, keys: &[&str]) -> bool {
    input.keys().all(|key| keys.contains(&key.as_str()))
}

/// `parseWriteRequest("pr.run_action", ...)`: the action input (the fields the helper copies), or
/// the helper's refusal: `bad_request` (the host sees Transport) or `write_precondition`.
pub(crate) fn parse_input(params: &Value) -> Result<Map<String, Value>, ForgeError> {
    let bad = ForgeError::Transport;
    let object = params.as_object().ok_or(bad)?;
    if !object
        .keys()
        .all(|key| BASE.contains(&key.as_str()) || FIELDS.contains(&key.as_str()))
    {
        return Err(bad);
    }
    let input: Map<String, Value> = object
        .iter()
        .filter(|(key, _)| FIELDS.contains(&key.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let action = input
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut valid = ACTIONS.contains(&action)
        && optional(&input, "headSha", |v| nonempty(Some(v)))
        && optional(&input, "mergeMethod", |v| {
            one_of(Some(v), &["merge", "squash", "rebase", "fast-forward"])
        })
        && optional(&input, "updateMethod", |v| {
            one_of(Some(v), &["merge", "rebase"])
        })
        && optional(&input, "stackNumber", positive)
        && optional(&input, "expectedStackHeads", |v| {
            v.as_array().is_some_and(|items| {
                items.iter().all(|item| {
                    item.as_object().is_some_and(|o| {
                        only_keys(o, &["number", "headSha"])
                            && o.get("number").is_some_and(positive)
                            && nonempty(o.get("headSha"))
                    })
                })
            })
        })
        && optional(&input, "replyWithSummary", |v| v == &Value::Bool(true))
        && optional(&input, "runId", positive);
    valid = valid
        && if action == "dismiss-review" {
            nonempty(input.get("reviewId"))
                && text(input.get("message"), 1024)
                && input
                    .get("message")
                    .and_then(Value::as_str)
                    .is_some_and(|m| !m.trim().is_empty())
                && only_keys(&input, &["action", "reviewId", "message"])
        } else if matches!(action, "approve-deployment" | "reject-deployment") {
            !input.contains_key("reviewId")
                && optional(&input, "message", |v| text(Some(v), 1024))
                && input
                    .get("environmentIds")
                    .and_then(Value::as_array)
                    .is_some_and(|ids| {
                        let unique: std::collections::HashSet<String> =
                            ids.iter().map(Value::to_string).collect();
                        (1..=30).contains(&ids.len())
                            && ids.iter().all(positive)
                            && unique.len() == ids.len()
                    })
        } else {
            !input.contains_key("reviewId")
                && !input.contains_key("message")
                && !input.contains_key("environmentIds")
        };
    if !valid {
        return Err(bad);
    }
    if action == "dispatch-workflow" {
        let inputs_ok = input
            .get("workflowInputs")
            .and_then(Value::as_object)
            .is_some_and(|inputs| {
                inputs.len() <= 10
                    && inputs.iter().all(|(key, value)| {
                        let mut chars = key.chars();
                        chars
                            .next()
                            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                            && key.len() <= 100
                            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                            && text(Some(value), 1024)
                    })
            });
        if !nonempty(input.get("headSha"))
            || !input.get("workflowId").is_some_and(positive)
            || !inputs_ok
            || !only_keys(
                &input,
                &["action", "headSha", "workflowId", "workflowInputs"],
            )
        {
            return Err(bad);
        }
    } else if input.contains_key("workflowId") || input.contains_key("workflowInputs") {
        return Err(bad);
    }
    let run_id_number = input.get("runId").is_some_and(Value::is_number);
    let run_id_bad = if matches!(action, "approve-deployment" | "reject-deployment") {
        !nonempty(input.get("headSha"))
            || !run_id_number
            || !only_keys(
                &input,
                &["action", "headSha", "runId", "environmentIds", "message"],
            )
    } else if action == "cancel-workflow-run" {
        !nonempty(input.get("headSha"))
            || !run_id_number
            || !only_keys(&input, &["action", "headSha", "runId"])
    } else {
        input.contains_key("runId")
    };
    if run_id_bad {
        return Err(bad);
    }
    if action == "rerun-failed-checks"
        && (!nonempty(input.get("headSha"))
            || input.contains_key("stackNumber")
            || input.contains_key("mergeMethod")
            || input.contains_key("updateMethod"))
    {
        return Err(bad);
    }
    if matches!(
        action,
        "rerun-all-checks" | "enqueue-merge-queue" | "dequeue-merge-queue"
    ) && (!nonempty(input.get("headSha")) || !only_keys(&input, &["action", "headSha"]))
    {
        return Err(bad);
    }
    if input.contains_key("headSha")
        && (!HEAD_GUARDED.contains(&action) || input.contains_key("stackNumber"))
    {
        return Err(ForgeError::WritePrecondition);
    }
    Ok(input)
}

pub(crate) async fn rpc_run_action(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let input = parse_input(params)?;
    match input
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "rerun-failed-checks"
        | "rerun-all-checks"
        | "cancel-workflow-run"
        | "dispatch-workflow"
        | "approve-deployment"
        | "reject-deployment" => ci::run(cx, params, &input).await,
        "dismiss-review" | "enqueue-merge-queue" | "dequeue-merge-queue" => {
            queue::run(cx, params, &input).await
        }
        _ => v1::run(cx, params, &input).await,
    }
}

#[cfg(test)]
#[path = "actions_layers_tests.rs"]
mod layers_tests;
