//! `pr.run_action` request checks against the helper's `parseWriteRequest`.

use serde_json::json;

use super::parse_input;
use crate::forge::ForgeError;

fn params(input: serde_json::Value) -> serde_json::Value {
    let mut params =
        json!({"cwd": "/synthetic", "host": "github.com", "repository": "acme/web", "number": 7});
    for (key, value) in input.as_object().unwrap() {
        params[key] = value.clone();
    }
    params
}

#[test]
fn accepted_inputs_keep_only_action_fields() {
    for input in [
        json!({"action": "merge", "mergeMethod": "squash", "headSha": "abc"}),
        json!({"action": "update-branch", "updateMethod": "rebase"}),
        json!({"action": "merge", "stackNumber": 3, "expectedStackHeads": [{"number": 3, "headSha": "abc"}]}),
        json!({"action": "dismiss-review", "reviewId": "PRR_1", "message": "stale"}),
        json!({"action": "approve-deployment", "headSha": "abc", "runId": 9, "environmentIds": [4, 5], "message": "ship"}),
        json!({"action": "cancel-workflow-run", "headSha": "abc", "runId": 9}),
        json!({"action": "dispatch-workflow", "headSha": "abc", "workflowId": 12, "workflowInputs": {"env": "prod"}}),
        json!({"action": "rerun-all-checks", "headSha": "abc"}),
        json!({"action": "close", "replyWithSummary": true}),
    ] {
        let parsed =
            parse_input(&params(input.clone())).unwrap_or_else(|e| panic!("{input}: {e:?}"));
        assert_eq!(serde_json::Value::Object(parsed), input);
    }
}

#[test]
fn refused_inputs_answer_like_the_helper() {
    for input in [
        json!({"action": "explode"}),
        json!({"action": "merge", "mergeMethod": "octopus"}),
        json!({"action": "merge", "runId": 3}),
        json!({"action": "merge", "message": "x"}),
        json!({"action": "dismiss-review", "reviewId": "PRR_1", "message": "  "}),
        json!({"action": "dismiss-review", "reviewId": "PRR_1", "message": "x", "headSha": "abc"}),
        json!({"action": "approve-deployment", "headSha": "abc", "runId": 9, "environmentIds": [4, 4]}),
        json!({"action": "cancel-workflow-run", "headSha": "abc"}),
        json!({"action": "dispatch-workflow", "headSha": "abc", "workflowId": 12, "workflowInputs": {"1bad": "x"}}),
        json!({"action": "rerun-failed-checks"}),
        json!({"action": "rerun-all-checks", "headSha": "abc", "mergeMethod": "merge"}),
        json!({"action": "close", "workflowId": 1}),
        json!({"action": "close", "replyWithSummary": false}),
        json!({"action": "close", "unknown": true}),
    ] {
        assert_eq!(
            parse_input(&params(input.clone())).unwrap_err(),
            ForgeError::Transport,
            "{input}"
        );
    }
    for input in [
        json!({"action": "close", "headSha": "abc"}),
        json!({"action": "merge", "headSha": "abc", "stackNumber": 2}),
    ] {
        assert_eq!(
            parse_input(&params(input.clone())).unwrap_err(),
            ForgeError::WritePrecondition,
            "{input}"
        );
    }
}
