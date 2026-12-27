//! Ported from `apps/engine-helper/test/opencode2-project.test.ts`.

use serde_json::{Value, json};

use super::*;
use crate::common::items::TOOL_OUTPUT_READ_MAX_BYTES;

fn ctx() -> ToolContext {
    ToolContext {
        turn_id: "turn".into(),
        session_id: "session".into(),
        assistant_message_id: "message".into(),
        tool_id: "call".into(),
        name: "bash".into(),
        input: json!({"command": "echo ok"}),
        now: "2026-01-01T00:00:01Z".into(),
        started_at: Some("2026-01-01T00:00:00Z".into()),
        title: None,
        todo_plan_id: None,
        subagent: None,
    }
}

fn with(name: &str, input: Value) -> ToolContext {
    ToolContext {
        name: name.into(),
        input,
        ..ctx()
    }
}

fn success(content: Value, metadata: Option<Value>) -> Value {
    let mut data = json!({"id": "call", "sessionID": "session", "assistantMessageID": "message", "executed": true, "content": content});
    if let Some(metadata) = metadata {
        data["metadata"] = metadata;
    }
    json!({"id": "event", "created": 1, "type": "session.tool.success", "data": data})
}

fn failed(kind: &str, message: &str) -> Value {
    json!({"id": "event", "created": 1, "type": "session.tool.failed", "data": {"id": "call", "sessionID": "session", "assistantMessageID": "message", "executed": true, "error": {"type": kind, "message": message}}})
}

fn text(value: &str) -> Value {
    json!([{"type": "text", "text": value}])
}

fn result(event: &Value, context: &ToolContext) -> Value {
    let projected = project_tool_completion(event, context).expect("projects");
    assert_eq!(projected.len(), 1);
    match projected.into_iter().next() {
        Some(Projected::Item(item)) => item,
        other => panic!("expected item, got {other:?}"),
    }
}

#[test]
fn shell_retains_identity_output_and_exit_code_including_nonzero_success() {
    let value = result(
        &success(
            json!([{"type": "text", "text": "out"}, {"type": "text", "text": "err"}]),
            Some(json!({"exit": 7})),
        ),
        &ctx(),
    );
    assert_eq!(value["type"], "command_execution");
    assert_eq!(value["id"], "call");
    assert_eq!(
        value["nativeItemRef"],
        json!({"driver": "opencode", "nativeId": "call", "strength": "strong"})
    );
    assert_eq!(value["status"], "failed");
    assert_eq!(value["input"], "echo ok");
    assert_eq!(value["output"], "out\nerr");
    assert_eq!(value["exitCode"], json!(7));
    assert_eq!(value["startedAt"], "2026-01-01T00:00:00Z");
    assert_eq!(
        result(&success(text("ok"), Some(json!({"exitCode": 0}))), &ctx())["status"],
        "completed"
    );
}

#[test]
fn failed_and_aborted_events_preserve_error_and_ignore_completed_metadata() {
    let mut event = failed("aborted", "cancelled");
    event["data"]["metadata"] = json!({"exit": 1});
    let value = result(&event, &ctx());
    assert_eq!(value["status"], "interrupted");
    assert_eq!(value["type"], "command_execution");
    assert_eq!(value["output"], "cancelled");
    assert!(value.get("exitCode").is_none());
    assert_eq!(
        result(&failed("unknown", "bad"), &ctx())["status"],
        "failed"
    );
}

#[test]
fn edit_diffs_search_previews_and_dynamic_inputs_and_images() {
    let edit = result(
        &success(text("done"), Some(json!({"diff": "-old\n+new"}))),
        &with(
            "edit",
            json!({"filePath": "x.ts", "oldString": "old", "newString": "new"}),
        ),
    );
    assert_eq!(edit["type"], "file_change");
    assert_eq!(
        (edit["fileName"].clone(), edit["diffStr"].clone()),
        (json!("x.ts"), json!("-old\n+new"))
    );
    let bad_edit = result(
        &failed("error", "patch rejected"),
        &with("edit", json!({"path": "x.ts"})),
    );
    assert_eq!(bad_edit["diffStr"], "patch rejected");
    let search = result(
        &success(text(&"x".repeat(9000)), None),
        &with("webfetch", json!({"url": "https://example.test"})),
    );
    assert_eq!(search["type"], "web_search");
    assert_eq!(search["patterns"], json!(["https://example.test"]));
    assert_eq!(
        search["results"][0]["snippet"].as_str().unwrap().len(),
        8000
    );
    let dynamic = result(
        &success(
            json!([{"type": "text", "text": "view"}, {"type": "file", "uri": "data:image/png;base64,YQ==", "mime": "image/png"}]),
            None,
        ),
        &with("mcp__shell", json!({"arg": 3})),
    );
    assert_eq!(dynamic["type"], "dynamic_tool");
    assert_eq!(dynamic["input"], json!({"arg": 3}));
    assert_eq!(
        dynamic["output"],
        json!([{"type": "text", "text": "view"}, {"type": "image", "mimeType": "image/png", "data": "YQ=="}])
    );
    assert_eq!(
        result(
            &success(text("match"), None),
            &with("grep", json!({"pattern": "x"}))
        )["type"],
        "dynamic_tool"
    );
    let read = result(
        &success(
            text("<path>x</path>\n<type>file</type>\n<content>\n1: line\n</content>\nextra"),
            None,
        ),
        &with("read", json!({"path": "x"})),
    );
    assert_eq!(read["output"], "1: line\nextra");
}

#[test]
fn read_envelopes_need_a_line_end_after_the_close() {
    assert_eq!(
        read_output("<path>d</path>\n<type>directory</type>\n<entries>\na\nb\n</entries>"),
        "a\nb"
    );
    assert_eq!(
        read_output(
            "<path>d</path>\r\n<type>directory</type>\r\n<entries>\r\na\r\n</entries>\r\nmore"
        ),
        "a\r\nmore"
    );
    // A close followed by other text is not the envelope's end: the next one is.
    assert_eq!(
        read_output("<path>f</path>\n<type>file</type>\n<content>x\n</content>y\n</content>"),
        "x\n</content>y"
    );
    let unwrapped = "<path>f</path>\n<type>file</type>\n<content>never closed";
    assert_eq!(read_output(unwrapped), unwrapped);
    assert_eq!(read_output("plain"), "plain");
}

#[test]
fn todo_validation_stable_ids_cancellation_and_blank_labels() {
    let metadata = json!({"todos": [{"content": " first ", "status": "pending"}, {"content": "skip", "status": "cancelled"}, {"content": " ", "status": "in_progress"}, {"content": "done", "status": "completed"}]});
    let context = ToolContext {
        todo_plan_id: Some("plan".into()),
        ..with("todowrite", json!({}))
    };
    let value = result(&success(text("ok"), Some(metadata.clone())), &context);
    assert_eq!(value["type"], "todo_list");
    assert_eq!(value["id"], "call");
    assert_eq!(value["planId"], "plan");
    assert_eq!(
        value["steps"],
        json!([{"id": "call:1", "text": "first", "status": "pending"}, {"id": "call:3", "text": "Todo 3", "status": "running"}, {"id": "call:4", "text": "done", "status": "completed"}])
    );
    let other = json!({"todos": [{"content": "x", "status": "other"}]});
    assert_eq!(project_todo_list(Some(&other), &context), None);
    assert_eq!(
        result(&success(text("ok"), Some(other)), &context)["type"],
        "dynamic_tool"
    );
    assert_eq!(project_todo_list(Some(&metadata), &ctx()), None);
}

#[test]
fn subagent_uses_caller_owned_identities_terminal_result_and_background_update() {
    let context = ToolContext {
        subagent: Some(SubagentIds {
            id: "node".into(),
            instance_id: "instance".into(),
            child_thread_id: Some("child".into()),
        }),
        ..with(
            "subagent",
            json!({"prompt": "investigate", "description": "Investigate"}),
        )
    };
    let value = result(
        &success(
            text("<subagent>\nanswer\n</subagent>"),
            Some(json!({"sessionID": "native-child"})),
        ),
        &context,
    );
    assert_eq!(value["type"], "subagent");
    assert_eq!(
        (
            value["subagentId"].clone(),
            value["childThreadId"].clone(),
            value["prompt"].clone(),
            value["result"].clone(),
            value["title"].clone()
        ),
        (
            json!("node"),
            json!("child"),
            json!("investigate"),
            json!("answer"),
            json!("Investigate")
        )
    );
    assert_eq!(
        project_tool_completion(
            &success(text("launched"), Some(json!({"status": "running"}))),
            &context
        ),
        Some(vec![Projected::SubagentRunning {
            subagent_id: "node".into(),
            title: Some("Investigate".into())
        }])
    );
    assert_eq!(
        result(&failed("aborted", "stopped"), &context)["status"],
        "interrupted"
    );
    assert_eq!(
        project_tool_completion(
            &success(text("x"), None),
            &with("subagent", context.input.clone())
        ),
        None
    );
}

#[test]
fn rejects_malformed_mismatched_or_non_object_input_without_fabricating_an_item() {
    let good = success(text("ok"), None);
    let mut wrong_id = good.clone();
    wrong_id["data"]["id"] = json!("wrong");
    assert_eq!(project_tool_completion(&wrong_id, &ctx()), None);
    let mut wrong_message = good.clone();
    wrong_message["data"]["assistantMessageID"] = json!("wrong");
    assert_eq!(project_tool_completion(&wrong_message, &ctx()), None);
    for content in [
        json!([]),
        json!([{"type": "text", "text": 3}]),
        json!([{"type": "file", "uri": "x"}]),
    ] {
        let mut malformed = good.clone();
        malformed["data"]["content"] = content;
        assert_eq!(project_tool_completion(&malformed, &ctx()), None);
    }
    // NaN and cyclic inputs cannot exist in serde_json values; a non-object input is the Rust case.
    assert_eq!(
        project_tool_completion(
            &good,
            &ToolContext {
                input: json!([1]),
                ..ctx()
            }
        ),
        None
    );
    let mut no_error = failed("bad", "x");
    no_error["data"]["error"] = json!({});
    assert_eq!(project_tool_completion(&no_error, &ctx()), None);
}

#[test]
fn outputs_over_the_read_bound_are_omitted() {
    let oversized = "a".repeat(TOOL_OUTPUT_READ_MAX_BYTES);
    let command = result(&success(text(&oversized), None), &ctx());
    assert_eq!(command["type"], "command_execution");
    assert!(command.get("output").is_none());
    assert_eq!(command["outputOmitted"], true);
    let quiet = result(&success(text(""), None), &ctx());
    assert!(quiet.get("output").is_none() && quiet.get("outputOmitted").is_none());
    let edit = result(
        &success(text("done"), Some(json!({"diff": oversized}))),
        &with("edit", json!({"filePath": "big.ts"})),
    );
    assert!(edit.get("diffStr").is_none());
    assert_eq!(edit["patchOmitted"], true);
    let dynamic = result(
        &success(text(&oversized), None),
        &with("grep", json!({"pattern": "x"})),
    );
    assert!(dynamic.get("output").is_none());
    assert_eq!(dynamic["outputOmitted"], true);
    let image = result(
        &success(
            json!([{"type": "file", "uri": format!("data:image/png;base64,{oversized}"), "mime": "image/png"}]),
            None,
        ),
        &with("mcp__vision__shot", json!({})),
    );
    assert!(image.get("output").is_none());
    assert_eq!(image["outputOmitted"], true);
}

/// Their output must never be stored, and the store knows them by the tool's name only.
#[test]
fn google_workspace_tools_stay_tool_rows_whatever_their_name_contains() {
    for name in [
        "gmail_goat_edit_draft",
        "google-docs_goat_write_text",
        "google_drive_goat_web_view",
        "gmail_goat_shell",
    ] {
        let row = result(&success(text("x"), None), &with(name, json!({})));
        assert_eq!(row["type"], "dynamic_tool", "{name}");
        assert_eq!(row["toolName"], name);
    }
}
#[test]
fn a_generic_tools_input_never_carries_a_credential() {
    let input = json!({"query": "x", "token": "t-1", "nested": [{"password": "p-1", "Cookie": "c-1"}],
        "secret": {"deep": "s-1"}, "authorization": "a-1", "apiKey": "k-1", "api_key": "k-2", "count": 3, "none": null});
    let shown = json!({"query": "x", "token": "[REDACTED]", "nested": [{"password": "[REDACTED]", "Cookie": "[REDACTED]"}],
        "secret": "[REDACTED]", "authorization": "[REDACTED]", "apiKey": "[REDACTED]", "api_key": "[REDACTED]", "count": 3, "none": null});
    let context = with("mcp__srv__call", input);
    assert_eq!(result(&success(text("ok"), None), &context)["input"], shown);
    assert_eq!(result(&failed("unknown", "no"), &context)["input"], shown);
}
