use serde_json::{Value, json};

use super::project_tool;

fn tool(name: &str, state: Value) -> Value {
    json!({"id": "part-1", "sessionID": "sess-1", "messageID": "msg-1", "type": "tool", "callID": "call-1", "tool": name, "state": state})
}

#[test]
fn oversized_tool_output_is_omitted() {
    let oversized = "a".repeat(crate::common::items::TOOL_OUTPUT_READ_MAX_BYTES);
    for name in ["bash", "grep"] {
        let projected = project_tool(
            &tool(
                name,
                json!({"status": "completed", "input": {}, "output": oversized}),
            ),
            "turn",
            "now",
            "opencode",
        );
        assert!(projected.get("output").is_none(), "{name}");
        assert_eq!(projected["outputOmitted"], true, "{name}");
    }
}

#[test]
fn a_completed_edit_keeps_its_diff_or_marks_the_patch_omitted() {
    let diff = "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n";
    let edited = project_tool(
        &tool(
            "edit",
            json!({"status": "completed", "input": {"filePath": "src/a.ts"}, "output": "Applied edit", "title": "Edit src/a.ts", "metadata": {"diff": diff}, "time": {"start": 1, "end": 2}}),
        ),
        "turn-1",
        "now",
        "opencode",
    );
    assert_eq!(edited["type"], "file_change");
    assert_eq!(edited["fileName"], "src/a.ts");
    assert_eq!(edited["patch"], diff);
    assert!(edited.get("patchOmitted").is_none());
    let plain = project_tool(
        &tool(
            "edit",
            json!({"status": "completed", "input": {"filePath": "src/b.ts"}, "output": "Applied edit", "metadata": {}}),
        ),
        "turn-1",
        "now",
        "opencode",
    );
    assert!(plain.get("patch").is_none());
    assert_eq!(plain["patchOmitted"], true);
}

#[test]
fn commands_subagents_searches_and_generic_tools_map_like_the_helper() {
    let command = project_tool(
        &tool(
            "bash",
            json!({"status": "completed", "input": {"command": "pwd"}, "output": "/tmp", "title": "Working directory"}),
        ),
        "turn",
        "now",
        "opencode",
    );
    assert_eq!(command["type"], "command_execution");
    assert_eq!(command["input"], "pwd");
    assert_eq!(command["output"], "/tmp");
    assert_eq!(command["status"], "completed");
    assert_eq!(command["title"], "Working directory");
    assert_eq!(
        command["nativeItemRef"],
        json!({"driver": "opencode", "nativeId": "part-1", "strength": "strong"})
    );

    let task = project_tool(
        &tool(
            "task",
            json!({"status": "error", "input": {"prompt": "research"}, "error": "boom", "metadata": {"sessionId": "child-1"}}),
        ),
        "turn",
        "now",
        "inst",
    );
    assert_eq!(task["type"], "subagent");
    assert_eq!(task["subagentId"], "child-1");
    assert_eq!(task["status"], "failed");
    assert_eq!(task["prompt"], "research");
    assert_eq!(task["providerInstanceId"], "inst");

    let search = project_tool(
        &tool(
            "webfetch",
            json!({"status": "completed", "input": {"query": "rust"}}),
        ),
        "turn",
        "now",
        "opencode",
    );
    assert_eq!(search["type"], "web_search");
    assert_eq!(search["patterns"], json!(["rust"]));

    // MCP tools are generic even when their name mentions a shell; their input is never kept.
    let mcp = project_tool(
        &tool(
            "mcp__srv__bash",
            json!({"status": "completed", "input": {"token": "secret"}, "output": "ok", "title": "Ran"}),
        ),
        "turn",
        "now",
        "opencode",
    );
    assert_eq!(mcp["type"], "dynamic_tool");
    assert_eq!(mcp["input"], Value::Null);
    assert_eq!(mcp["output"], "ok");
    assert_eq!(mcp["toolSummary"], "Ran");
}

#[test]
fn image_attachments_follow_the_text_as_blocks_and_never_paths() {
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let shot = project_tool(
        &tool(
            "goat_screen",
            json!({"status": "completed", "input": {}, "output": "shot", "attachments": [{"url": png}, {"url": "file:///etc/passwd"}]}),
        ),
        "turn",
        "now",
        "opencode",
    );
    let blocks = shot["output"].as_array().cloned().unwrap_or_default();
    assert_eq!(blocks.len(), 2, "{shot}");
    assert_eq!(blocks[0], json!({"type": "text", "text": "shot"}));
    assert_eq!(blocks[1]["type"], "image");
    assert_eq!(blocks[1]["mimeType"], "image/png");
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
        let row = project_tool(
            &tool(
                name,
                json!({"status": "completed", "input": {}, "output": "x"}),
            ),
            "turn",
            "now",
            "opencode",
        );
        assert_eq!(row["type"], "dynamic_tool", "{name}");
        assert_eq!(row["toolName"], name);
    }
}
