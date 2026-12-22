//! Wave 21-R R4: custom answers and tool input/output in typed feed items.

use super::*;
use serde_json::{Value, json};

fn item_json(item: Value) -> Value {
    let line = json!({"seq": 1, "type": "item.completed", "runId": "r1", "item": item}).to_string();
    let projected = classify_log_line(&line, None).expect("line projects");
    let event = serde_json::to_value(&projected.event).expect("event serializes");
    let back: ProjectedLogEvent = serde_json::from_value(event.clone()).expect("event reads back");
    assert_eq!(back, projected.event);
    event["item"].clone()
}

#[test]
fn feed_projection_custom_answer_defaults_to_true() {
    let item = item_json(json!({
        "type": "user_input_request", "id": "q", "requestId": "req",
        "questions": [
            {"id": "absent", "header": "", "question": "?", "options": []},
            {"id": "null", "header": "", "question": "?", "options": [], "allowCustomAnswer": null},
            {"id": "yes", "header": "", "question": "?", "options": [], "allowCustomAnswer": true},
            {"id": "no", "header": "", "question": "?", "options": [], "allowCustomAnswer": false},
        ],
    }));
    let allowed: Vec<_> = item["questions"]
        .as_array()
        .expect("questions")
        .iter()
        .map(|q| q["allowCustomAnswer"].as_bool())
        .collect();
    assert_eq!(allowed, [Some(true), Some(true), Some(true), Some(false)]);
}

#[test]
fn feed_projection_inbox_custom_answer_default() {
    let allowed = |kind: &str, extra: Value| {
        let mut item = json!({"id": "i", "kind": kind, "status": "open"});
        for (key, value) in extra.as_object().expect("object") {
            item[key] = value.clone();
        }
        project_inbox_item(&item.to_string())
            .expect("inbox item")
            .allow_custom_answer
    };
    let question = |v: Value| json!({"pending": {"requestId": "r", "questions": [v]}});
    assert!(allowed(
        "question",
        question(json!({"id": "q", "question": "?"}))
    ));
    assert!(!allowed(
        "question",
        question(json!({"id": "q", "question": "?", "allowCustomAnswer": false}))
    ));
    assert!(allowed("question", json!({"pending": {"requestId": "r"}})));
    assert!(!allowed("question", json!({"allowCustomAnswer": false})));
    assert!(!allowed("approval", json!({"pending": {"requestId": "r"}})));
}

#[test]
fn feed_projection_dynamic_tool_keeps_input_and_output() {
    let input = json!({"path": "/a", "nested": {"n": 1}});
    let output = json!({"content": [{"type": "text", "text": "ok"}]});
    let item = item_json(json!({
        "type": "dynamic_tool", "id": "t", "toolName": "read", "input": input, "output": output,
    }));
    assert_eq!(item["input"], input);
    assert_eq!(item["output"], output);
    assert_eq!(item["has_inline_output"], json!(true));

    let legacy = item_json(json!({
        "type": "dynamic_tool", "id": "t", "arguments": "ls", "result": "done",
    }));
    assert_eq!(legacy["input"], json!("ls"));
    assert_eq!(legacy["output"], json!("done"));
    assert_eq!(legacy["has_inline_output"], json!(true));

    let omitted = item_json(json!({
        "type": "dynamic_tool", "id": "t", "input": {}, "output": "stale", "outputOmitted": true,
    }));
    assert_eq!(omitted["input"], json!({}));
    assert_eq!(omitted["output"], Value::Null);

    let null_output = item_json(json!({
        "type": "dynamic_tool", "id": "t", "input": null, "output": null,
    }));
    assert_eq!(null_output["output"], Value::Null);
    assert_eq!(null_output["has_inline_output"], json!(true));

    let none = item_json(json!({"type": "dynamic_tool", "id": "t", "input": {}}));
    assert_eq!(none["has_inline_output"], json!(false));
}

#[test]
fn feed_projection_command_and_file_change_keep_details() {
    let command = item_json(json!({
        "type": "command_execution", "id": "c", "input": "rg x src", "output": "hit",
        "commandActions": [
            {"type": "search", "query": "x", "path": "src"},
            {"type": "read", "path": "a.rs"},
            {"type": "list"},
            "bad",
        ],
    }));
    assert_eq!(command["output"], json!("hit"));
    assert_eq!(
        command["command_actions"],
        json!([
            {"action": "search", "path": "src", "query": "x"},
            {"action": "read", "path": "a.rs", "query": null},
            {"action": "list", "path": null, "query": null},
        ])
    );

    let change = json!({
        "type": "file_change", "id": "f", "fileName": "a.rs", "diffStr": "failed: no match", "patch": "@@ -1 +1 @@",
        "changes": [{"operation": "rename", "path": "a.rs", "oldPath": "b.rs", "fileType": "text", "mimeType": "text/x-rust"}],
    });
    let kept = item_json(change.clone());
    assert_eq!(kept["diff_str"], json!("failed: no match"));
    assert_eq!(kept["patch"], json!("@@ -1 +1 @@"));
    assert_eq!(kept["change_count"], json!(1));
    assert_eq!(
        kept["changes"],
        json!([{"operation": "rename", "path": "a.rs", "oldPath": "b.rs", "fileType": "text", "mimeType": "text/x-rust"}])
    );
    let mut omitted = change;
    omitted["patchOmitted"] = json!(true);
    let omitted = item_json(omitted);
    assert_eq!(omitted["patch"], Value::Null);
    assert_eq!(omitted["diff_str"], json!("failed: no match"));
}

#[test]
fn feed_projection_searches_keep_results() {
    let web = item_json(json!({
        "type": "web_search", "id": "w", "patterns": ["goat"],
        "results": [{"title": "T", "url": "https://goat.si", "snippet": "S"}, {"url": "https://x.test"}],
    }));
    assert_eq!(web["result_count"], json!(2));
    assert_eq!(
        web["results"],
        json!([
            {"title": "T", "url": "https://goat.si", "snippet": "S"},
            {"title": null, "url": "https://x.test", "snippet": null},
        ])
    );
    let files = item_json(json!({
        "type": "file_search", "id": "s", "pattern": "x",
        "results": [{"fileName": "a.rs", "line": 3, "column": 7, "preview": "let x"}, {"fileName": "b.rs"}],
    }));
    assert_eq!(files["result_count"], json!(2));
    assert_eq!(
        files["results"],
        json!([
            {"fileName": "a.rs", "line": 3, "column": 7, "preview": "let x"},
            {"fileName": "b.rs", "line": null, "column": null, "preview": null},
        ])
    );
}
