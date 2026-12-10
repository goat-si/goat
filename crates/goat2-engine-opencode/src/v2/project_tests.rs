use super::{
    completion::{Context, Subagent, project_tool_completion},
    todo_list,
};
use serde_json::json;

#[test]
fn todos_preserve_native_positions_and_reject_invalid_states() {
    let data = json!({"todos":[{"content":" first ","status":"pending"},{"content":"skip","status":"cancelled"},{"content":" ","status":"in_progress"},{"content":"done","status":"completed"}]});
    let item = todo_list(
        &data,
        "session",
        "turn",
        "call",
        Some("plan"),
        "2026-01-01T00:00:01Z",
        None,
    )
    .unwrap();
    assert_eq!(item["planId"], "plan");
    assert_eq!(
        item["steps"],
        json!([{"id":"call:1","text":"first","status":"pending"},{"id":"call:3","text":"Todo 3","status":"running"},{"id":"call:4","text":"done","status":"completed"}])
    );
    assert!(
        todo_list(
            &json!({"todos":[{"content":"x","status":"other"}]}),
            "session",
            "turn",
            "call",
            Some("plan"),
            "now",
            None
        )
        .is_none()
    );
    assert!(todo_list(&data, "session", "turn", "call", None, "now", None).is_none());
}

fn context<'a>(name: &'a str, input: &'a serde_json::Value) -> Context<'a> {
    Context {
        turn_id: "turn",
        session_id: "session",
        message_id: "message",
        tool_id: "call",
        name,
        input,
        now: "2026-01-01T00:00:01Z",
        started_at: Some("2026-01-01T00:00:00Z"),
        title: None,
        todo_plan_id: Some("plan"),
        subagent: None,
    }
}

fn success(content: serde_json::Value, metadata: serde_json::Value) -> serde_json::Value {
    json!({"type":"session.tool.success","data":{"id":"call","sessionID":"session","assistantMessageID":"message","executed":true,"content":content,"metadata":metadata}})
}

#[test]
fn shell_failures_file_diffs_and_mismatched_events() {
    let input = json!({"command":"echo ok"});
    let ctx = context("bash", &input);
    let event = success(
        json!([{"type":"text","text":"out"},{"type":"text","text":"err"}]),
        json!({"exit":7}),
    );
    let projected = project_tool_completion(&event, &ctx).unwrap().unwrap();
    assert_eq!(projected["item"]["type"], "command_execution");
    assert_eq!(projected["item"]["status"], "failed");
    assert_eq!(projected["item"]["output"], "out\nerr");
    assert_eq!(projected["item"]["exitCode"], 7);
    let failed = json!({"type":"session.tool.failed","data":{"id":"call","sessionID":"session","assistantMessageID":"message","executed":true,"error":{"type":"aborted","message":"cancelled"}}});
    assert_eq!(
        project_tool_completion(&failed, &ctx).unwrap().unwrap()["item"]["status"],
        "interrupted"
    );
    let edit_input = json!({"filePath":"x.ts"});
    let edit = project_tool_completion(
        &success(
            json!([{"type":"text","text":"done"}]),
            json!({"diff":"-old\n+new"}),
        ),
        &context("edit", &edit_input),
    )
    .unwrap()
    .unwrap();
    assert_eq!(edit["item"]["diffStr"], "-old\n+new");
    let mut mismatch = event;
    mismatch["data"]["id"] = json!("other");
    assert!(project_tool_completion(&mismatch, &ctx).unwrap().is_none());
    assert!(
        project_tool_completion(&success(json!([]), json!({})), &ctx)
            .unwrap()
            .is_none()
    );
}

#[test]
fn dynamic_image_read_envelope_and_subagents() {
    let input = json!({"arg":3});
    let image = success(
        json!([{"type":"text","text":"view"},{"type":"file","uri":"data:image/png;base64,YQ==","mime":"image/png"}]),
        json!({}),
    );
    let projected = project_tool_completion(&image, &context("mcp__shell", &input))
        .unwrap()
        .unwrap();
    assert_eq!(
        projected["item"]["output"],
        json!([{"type":"text","text":"view"},{"type":"image","mimeType":"image/png","data":"YQ=="}])
    );
    let read = success(
        json!([{"type":"text","text":"<path>x</path>\n<type>file</type>\n<content>\n1: line\n</content>\nextra"}]),
        json!({}),
    );
    let projected = project_tool_completion(&read, &context("read", &input))
        .unwrap()
        .unwrap();
    assert_eq!(projected["item"]["output"], "1: line\nextra");
    let sub_input = json!({"prompt":"investigate","description":"Investigate"});
    let mut sub = context("subagent", &sub_input);
    sub.subagent = Some(Subagent {
        id: "node",
        instance_id: "instance",
        child_thread_id: Some("child"),
    });
    let event = success(
        json!([{"type":"text","text":"<subagent>\nanswer\n</subagent>"}]),
        json!({}),
    );
    assert_eq!(
        project_tool_completion(&event, &sub).unwrap().unwrap()["item"]["result"],
        "answer"
    );
    let running = success(
        json!([{"type":"text","text":"launched"}]),
        json!({"status":"running"}),
    );
    assert_eq!(
        project_tool_completion(&running, &sub).unwrap().unwrap()["type"],
        "subagent_update"
    );
}

#[test]
fn oversized_tool_output_is_omitted_whole() {
    use crate::common::items::TOOL_OUTPUT_READ_MAX_BYTES;
    let output = "a".repeat(TOOL_OUTPUT_READ_MAX_BYTES);
    let event = success(json!([{"type":"text","text":output}]), json!({}));
    let input = json!({"command":"echo"});
    let item = project_tool_completion(&event, &context("bash", &input))
        .unwrap()
        .unwrap();
    assert!(item["item"].get("output").is_none());
    assert_eq!(item["item"]["outputOmitted"], true);
}

#[test]
fn search_preview_is_bounded_and_surrogate_split_is_reported() {
    let input = json!({"url":"https://example.test"});
    let event = success(json!([{"type":"text","text":"x".repeat(9000)}]), json!({}));
    let result = project_tool_completion(&event, &context("webfetch", &input))
        .unwrap()
        .unwrap();
    assert_eq!(
        result["item"]["results"][0]["snippet"]
            .as_str()
            .unwrap()
            .len(),
        8000
    );
    let boundary = format!("{}😀", "x".repeat(7999));
    let event = success(json!([{"type":"text","text":boundary}]), json!({}));
    assert!(project_tool_completion(&event, &context("webfetch", &input)).is_err());
}
