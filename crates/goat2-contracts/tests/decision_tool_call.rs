//! `DecisionPending` names the tool call that asks, only where the engine's item really holds one.

use goat2_contracts::{DecisionPending, TurnItem};
use serde_json::{Value, json};

fn request(driver: &str, native: Value, kind: &str, parent: Value) -> TurnItem {
    // Claude answers a tool request under the call's own id.
    let request_id = if driver == "claudeAgent" {
        "call_1"
    } else {
        "per_1"
    };
    let now = "2026-12-24T10:00:00.000Z";
    serde_json::from_value(json!({
        "id": "item-1", "threadId": "t", "runId": null, "nodeId": null, "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": {"driver": driver, "nativeId": native, "strength": "strong"},
        "parentItemId": parent, "ordinal": 1, "status": "waiting", "title": null, "startedAt": now,
        "completedAt": null, "updatedAt": now, "type": "approval_request", "requestId": request_id,
        "requestKind": kind, "prompt": null
    }))
    .unwrap()
}

fn ids(item: Option<&TurnItem>) -> (Option<String>, Option<String>) {
    let pending = DecisionPending::new("t".into(), "per_1".into(), Vec::new(), None, item);
    (pending.tool_call_id, pending.parent_tool_call_id)
}

#[test]
fn only_known_drivers_and_requests_name_a_call() {
    let call = Some("call_1".to_owned());
    for (driver, native, kind, expected) in [
        ("claudeAgent", json!("call_1"), "command", call.clone()),
        ("opencode", json!("call_1"), "command", call),
        // OpenCode's own request id, an unknown driver, an elicitation, nothing at all.
        ("opencode", json!("per_1"), "command", None),
        ("muse", json!("call_1"), "command", None),
        ("claudeAgent", json!("call_1"), "mcp-elicitation", None),
        ("claudeAgent", json!("call_1"), "a-later-kind", None),
        // Claude's prompts that no tool call asked for.
        (
            "claudeAgent",
            json!("mcp-elicitation:call_1"),
            "permission",
            None,
        ),
        (
            "claudeAgent",
            json!("cli-ui-request:call_1"),
            "permission",
            None,
        ),
        ("claudeAgent", json!(""), "command", None),
        ("claudeAgent", json!(null), "command", None),
        ("claudeAgent", json!("c".repeat(4096)), "command", None),
    ] {
        let item = request(driver, native, kind, json!(null));
        assert_eq!(ids(Some(&item)), (expected, None), "{driver} {kind}");
    }
    assert_eq!(ids(None), (None, None));
}

#[test]
fn a_parent_is_named_only_beside_its_call() {
    let named = request("claudeAgent", json!("call_1"), "command", json!("task_1"));
    assert_eq!(
        ids(Some(&named)),
        (Some("call_1".into()), Some("task_1".into()))
    );
    let unnamed = request("muse", json!("call_1"), "command", json!("task_1"));
    assert_eq!(ids(Some(&unnamed)), (None, None));
}

#[test]
fn absent_ids_stay_off_the_wire_and_older_records_still_read() {
    let old = json!({"threadId": "t", "requestId": "per_1", "questions": []});
    let read: DecisionPending = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(
        (&read.tool_call_id, &read.parent_tool_call_id),
        (&None, &None)
    );
    assert_eq!(serde_json::to_value(&read).unwrap(), old);
}

#[test]
fn a_claude_form_that_no_tool_asked_for_names_none() {
    let mut item =
        serde_json::to_value(request("claudeAgent", json!("x"), "command", json!(null))).unwrap();
    for (native, expected) in [
        ("mcp-elicitation:req_1", None),
        ("req_1", Some("req_1".to_owned())),
    ] {
        for key in ["requestKind", "prompt"] {
            item.as_object_mut().unwrap().remove(key);
        }
        item["type"] = json!("user_input_request");
        item["requestId"] = json!("req_1");
        item["questions"] = json!([]);
        item["nativeItemRef"]["nativeId"] = json!(native);
        let item: TurnItem = serde_json::from_value(item.clone()).unwrap();
        assert_eq!(ids(Some(&item)).0, expected, "{native}");
    }
}
