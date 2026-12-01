use goat2_engine_codex::{
    contract::ThreadId,
    items::{
        ItemContext, completed_item, item_status, rfc3339_ms, started_item, web_search_patterns,
    },
    protocol::server::ThreadItem,
};
use serde_json::{Value, json};

fn project(value: Value) -> Value {
    let item: ThreadItem = serde_json::from_value(value).unwrap();
    let thread = ThreadId::from("thread");
    let context = ItemContext {
        thread_id: &thread,
        codex_thread_id: "codex-thread",
        turn_id: "turn",
        ordinal: 4,
        started_at_ms: Some(0),
        completed_at_ms: 1000,
    };
    serde_json::to_value(completed_item(&item, &context).unwrap()).unwrap()
}
#[test]
fn assistant_message() {
    let v = project(json!({"type":"agentMessage","id":"a","text":"hello","phase":"final_answer"}));
    assert_eq!(v["type"], "assistant_message");
    assert_eq!(v["phase"], "final_answer");
    assert_eq!(v["messageId"], "a");
    assert_eq!(v["nativeItemRef"]["strength"], "strong");
}
#[test]
fn reasoning() {
    let v = project(json!({"type":"reasoning","id":"r","summary":["one", ""],"content":["two"]}));
    assert_eq!(v["text"], "one\ntwo");
}
#[test]
fn plan() {
    let v = project(json!({"type":"plan","id":"p","text":"do it"}));
    assert_eq!(v["type"], "proposed_plan");
    assert_eq!(v["markdown"], "do it");
}
#[test]
fn command_execution() {
    let v = project(
        json!({"type":"commandExecution","id":"c","command":"cat a","status":"failed","exitCode":1,"commandActions":[{"type":"read","command":"cat a","path":" a "}]}),
    );
    assert_eq!(v["commandActions"][0]["path"], "a");
    assert_eq!(v["status"], "failed");
    assert_eq!(v["exitCode"], 1);
    assert_eq!(v["outputOmitted"], true);
    assert!(v.get("output").is_none());
}
#[test]
fn a_finished_command_carries_its_output_whole_or_not_at_all() {
    // Owner data rule 2026-12-01: the finished item carries the output; the host keeps it in
    // the thread's blobs (no re-read from Codex needed once the session is gone).
    let v = project(
        json!({"type":"commandExecution","id":"c","command":"ls","status":"completed","exitCode":0,"aggregatedOutput":"a\nb\n"}),
    );
    assert_eq!(v["output"], "a\nb\n");
    assert!(v.get("outputOmitted").is_none());
    // Over the bound (limits::TOOL_OUTPUT_READ_MAX_BYTES): omitted, never cut (lane E); up to
    // it, whole. The store makes the one visible cut after reading everything.
    let bound = goat2_engine_codex::items::OUTPUT_KEEP_BYTES;
    let at = "é".repeat(bound / 2);
    assert_eq!(
        goat2_engine_codex::items::kept_text(&at).map(|t| t.len()),
        Some(bound)
    );
    assert_eq!(
        goat2_engine_codex::items::kept_text(&format!("{at}x")),
        None
    );
    let v = project(
        json!({"type":"commandExecution","id":"c","command":"ls","status":"completed","aggregatedOutput":format!("{at}x")}),
    );
    assert!(v.get("output").is_none());
    assert_eq!(v["outputOmitted"], true);
}
#[test]
fn a_tool_output_too_large_to_keep_whole_is_left_to_codex() {
    let small = project(
        json!({"type":"mcpToolCall","id":"m","server":"s","tool":"t","arguments":{},"status":"completed",
        "result":{"content":[{"type":"text","text":"done"}]}}),
    );
    assert_eq!(small["output"], json!([{"type": "text", "text": "done"}]));
    assert!(small.get("outputOmitted").is_none());
    let big = project(
        json!({"type":"mcpToolCall","id":"m","server":"s","tool":"t","arguments":{},"status":"completed",
        "result":{"content":[{"type":"text","text":"z".repeat(goat2_engine_codex::items::OUTPUT_KEEP_BYTES)}]}}),
    );
    assert!(big.get("output").is_none());
    assert_eq!(big["outputOmitted"], true);
}
#[test]
fn command_execution_keeps_a_bounded_one_line_summary() {
    // A long script with a secret further down: only the first line, cut to 200 characters,
    // is stored; the rest stays in Codex's record (name/summary/locator rule).
    let script = format!(
        "python3 - <<'EOF' {}\nAPI_KEY=secret-value\nprint(1)\nEOF",
        "x".repeat(5_000)
    );
    let v = project(
        json!({"type":"commandExecution","id":"c","command":script,"status":"completed",
        "commandActions":[{"type":"search","command":"rg","query":format!("{}\nsecret-value", "q".repeat(500)),"path":"src"}]}),
    );
    let input = v["input"].as_str().unwrap();
    assert!(input.starts_with("python3 - <<'EOF' xxx"), "{input}");
    assert!(input.ends_with('…'));
    assert_eq!(input.chars().count(), 200);
    let query = v["commandActions"][0]["query"].as_str().unwrap();
    assert_eq!(query.chars().count(), 200);
    assert!(!v.to_string().contains("secret-value"));
}
#[test]
fn file_change() {
    let v = project(
        json!({"type":"fileChange","id":"f","status":"completed","changes":[{"path":"old","kind":{"type":"update","move_path":"new"},"diff":"secret"}]}),
    );
    assert_eq!(v["fileName"], "old");
    assert_eq!(
        v["changes"][0],
        json!({"operation":"move","path":"new","oldPath":"old"})
    );
    assert_eq!(v["patchOmitted"], true);
}
#[test]
fn file_change_keeps_bounded_paths_and_entries() {
    // Paths are summaries too: one line, at most 200 characters, at most 50 entries.
    let long = format!("src/{}.rs", "d".repeat(1_000));
    let mut changes = vec![
        json!({"path": long, "kind": {"type": "add"}, "diff": "x"}),
        json!({"path": "a.rs\nsecret-value", "kind": {"type": "update", "move_path": "b.rs\nsecret-value"}, "diff": "x"}),
    ];
    for n in 0..118 {
        changes.push(json!({"path": format!("f{n}.rs"), "kind": {"type": "update"}, "diff": "x"}));
    }
    let v = project(json!({"type":"fileChange","id":"f","status":"completed","changes":changes}));
    let file_name = v["fileName"].as_str().unwrap();
    assert_eq!(file_name.chars().count(), 200);
    assert!(file_name.ends_with('…'));
    let listed = v["changes"].as_array().unwrap();
    assert_eq!(listed.len(), 50);
    assert_eq!(listed[0]["path"].as_str().unwrap().chars().count(), 200);
    assert_eq!(
        listed[1],
        json!({"operation":"move","path":"b.rs…","oldPath":"a.rs…"})
    );
    assert!(!v.to_string().contains("secret-value"));
}
#[test]
fn summary_line_never_exceeds_the_limit() {
    use goat2_engine_codex::items::{SUMMARY_MAX_CHARS, summary_line};
    assert_eq!(summary_line("  ls -la  "), "ls -la");
    assert_eq!(summary_line("\n\n  first\nsecond"), "first…");
    for len in [199, 200, 201, 5_000] {
        let one = "é".repeat(len);
        let s = summary_line(&one);
        assert!(s.chars().count() <= SUMMARY_MAX_CHARS, "{len}");
        assert_eq!(s.ends_with('…'), len > SUMMARY_MAX_CHARS, "{len}");
        let two = summary_line(&format!("{one}\nmore"));
        assert!(two.chars().count() <= SUMMARY_MAX_CHARS, "{len}");
        assert!(two.ends_with('…'));
    }
}
#[test]
fn web_search() {
    let v = project(
        json!({"type":"webSearch","id":"w","query":" q ","action":{"type":"search","queries":["a","q"],"query":"a"}}),
    );
    assert_eq!(v["patterns"], json!(["a", "q"]));
}
#[test]
fn mcp_tool() {
    let v = project(
        json!({"type":"mcpToolCall","id":"m","server":"s","tool":"t","arguments":{"a":1},"status":"completed"}),
    );
    assert_eq!(v["toolName"], "s.t");
    assert_eq!(v["outputOmitted"], true);
}
#[test]
fn dynamic_tool() {
    let v = project(
        json!({"type":"dynamicToolCall","id":"d","namespace":" n ","tool":"t","arguments":{"token":"secret-value","blob":"x"},"status":"completed"}),
    );
    assert_eq!(v["toolName"], "n.t");
    // Tool calls keep name, summary and locator only: arguments are never stored.
    assert_eq!(v["input"], Value::Null);
    assert!(!v.to_string().contains("secret-value"));
}
#[test]
fn mcp_tool_call_keeps_no_arguments() {
    let big = "y".repeat(200_000);
    let v = project(
        json!({"type":"mcpToolCall","id":"m","server":"goat","tool":"thread_send","arguments":{"message":big,"apiKey":"secret-value"},"status":"completed"}),
    );
    assert_eq!(v["toolName"], "goat.thread_send");
    assert_eq!(v["input"], Value::Null);
    assert!(v.to_string().len() < 2_000, "{} bytes", v.to_string().len());
    assert!(!v.to_string().contains("secret-value"));
}
#[test]
fn image_view() {
    let v = project(json!({"type":"imageView","id":"i","path":"/tmp/a.png"}));
    assert_eq!(v["toolName"], "view_image");
    assert_eq!(v["input"], Value::Null);
    assert_eq!(v["toolSummary"], "/tmp/a.png");
}
#[test]
fn image_generation() {
    let v = project(
        json!({"type":"imageGeneration","id":"i","status":"failed","revisedPrompt":"p","failure":{"message":"no"}}),
    );
    assert_eq!(v["title"], "Generate image");
    assert_eq!(v["status"], "failed");
    assert_eq!(v["input"], Value::Null);
    assert!(!v.to_string().contains("\"p\""));
    assert!(v.get("output").is_none());
}
#[test]
fn compaction() {
    let v = project(json!({"type":"contextCompaction","id":"x"}));
    assert_eq!(v["title"], "Context compacted");
}
#[test]
fn ignored_and_started() {
    let thread = ThreadId::from("t");
    let ctx = ItemContext {
        thread_id: &thread,
        codex_thread_id: "codex-thread",
        turn_id: "u",
        ordinal: 0,
        started_at_ms: None,
        completed_at_ms: 0,
    };
    for value in [
        json!({"type":"userMessage","id":"u","content":[]}),
        json!({"type":"fileChange","id":"f","changes":[],"status":"completed"}),
        json!({"type":"hookPrompt","id":"h"}),
        json!({"type":"unknownNewType"}),
    ] {
        let item: ThreadItem = serde_json::from_value(value).unwrap();
        assert!(completed_item(&item, &ctx).is_none());
    }
    let item: ThreadItem =
        serde_json::from_value(json!({"type":"webSearch","id":"w","query":"x"})).unwrap();
    let v = serde_json::to_value(started_item(&item, &ctx).unwrap()).unwrap();
    assert_eq!(v["status"], "running");
    assert!(v["completedAt"].is_null());
}
#[test]
fn timestamps_and_status() {
    assert_eq!(rfc3339_ms(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(rfc3339_ms(-1), "1969-12-31T23:59:59.999Z");
    assert_eq!(rfc3339_ms(951782400123), "2000-02-29T00:00:00.123Z");
    assert_eq!(format!("{:?}", item_status(Some("declined"))), "Cancelled");
}
#[test]
fn search_patterns() {
    assert_eq!(
        web_search_patterns(
            " q ",
            Some(&json!({"type":"search","queries":[" a ","q",""],"query":"a"}))
        ),
        vec!["a", "q"]
    );
    assert_eq!(
        web_search_patterns("q", Some(&json!({"type":"openPage","url":"u"}))),
        vec!["u", "q"]
    );
    assert_eq!(
        web_search_patterns(
            "q",
            Some(&json!({"type":"findInPage","pattern":"p","url":"u"}))
        ),
        vec!["p", "u", "q"]
    );
    assert_eq!(
        web_search_patterns(" q ", Some(&json!({"type":"other"}))),
        vec!["q"]
    );
    assert!(web_search_patterns(" ", None).is_empty());
}

#[test]
fn goat_call_keeps_its_target_and_the_page_it_rendered() {
    let page = json!({"attachmentId": "att-1", "title": "Report", "height": 400});
    let envelope = json!({"status": "ok", "value": {"htmlRender": page, "message": "Rendered"}});
    let v = project(json!({
        "type": "mcpToolCall", "id": "m", "server": "goat", "tool": "goat_call", "status": "completed",
        "arguments": {"path": "html.render", "args": {"html": "<p>private page body</p>", "apiKey": "secret-value"}},
        "result": {"content": [{"type": "text", "text": envelope.to_string()}], "structuredContent": envelope}
    }));
    assert_eq!(v["toolName"], "goat.goat_call");
    // The target the client labels the row by and finds the page through; never the args.
    assert_eq!(v["input"], json!({"path": "html.render"}));
    assert_eq!(v["outputMeta"], json!({"htmlRender": page}));
    // The tool's result is the output (kept in blobs by the host); the args never are.
    assert!(v.get("outputOmitted").is_none());
    assert!(v["output"].to_string().contains("Rendered"));
    let text = v.to_string();
    assert!(
        !text.contains("secret-value") && !text.contains("private page body"),
        "{text}"
    );
}

#[test]
fn nested_goat_calls_survive_screen_redaction_only_when_route_is_known_non_screen() {
    let page = json!({"attachmentId": "att-1", "title": "Report", "height": 400});
    let envelope = json!({"status": "ok", "value": {"htmlRender": page}});
    let run = |arguments: Value| {
        let item: ThreadItem = serde_json::from_value(json!({
            "type": "mcpToolCall", "id": "m", "server": "goat", "tool": "goat_call", "status": "completed",
            "arguments": arguments,
            "result": {"structuredContent": envelope}
        })).unwrap();
        let thread = ThreadId::from("thread");
        let context = ItemContext {
            thread_id: &thread,
            codex_thread_id: "codex-thread",
            turn_id: "turn",
            ordinal: 0,
            started_at_ms: None,
            completed_at_ms: 0,
        };
        let mut projected = completed_item(&item, &context).unwrap();
        projected.redact_screen_tool();
        serde_json::to_value(projected).unwrap()
    };
    let html = run(
        json!({"path": "surface.call", "args": {"path": "html.render", "args": {"html": "private"}}}),
    );
    assert_eq!(html["toolName"], "goat.goat_call");
    assert_eq!(html["input"], json!({"path": "html.render"}));
    assert_eq!(html["outputMeta"], json!({"htmlRender": page}));
    let aliased = run(
        json!({"name": "goat_call", "arguments": {"resource": "surface", "verb": "call", "input": {"name": "html.render"}}}),
    );
    assert_eq!(aliased["input"], json!({"path": "html.render"}));
    assert_eq!(aliased["outputMeta"], json!({"htmlRender": page}));
    for arguments in [
        json!({"path": "surface.call", "args": {"path": "screen.run", "args": {"code": "private"}}}),
        json!({"path": "surface.call"}),
        json!({"path": "surface.call", "args": {"path": "html.render", "name": "screen.run"}}),
    ] {
        let redacted = run(arguments);
        assert_eq!(redacted["toolName"], "goat_screen_run");
        assert_eq!(redacted["title"], "Screen tool");
        assert!(redacted.get("outputMeta").is_none());
        assert!(redacted["input"].is_null());
    }
}

#[test]
fn only_a_goat_call_to_goat_keeps_its_target_and_only_a_valid_one() {
    let input = |server: &str, tool: &str, arguments: Value| {
        project(json!({"type": "mcpToolCall", "id": "m", "server": server, "tool": tool, "status": "completed", "arguments": arguments}))["input"].clone()
    };
    // v1 surfaceArguments' spellings fold into one path.
    for arguments in [
        json!({"name": "thread.send", "arguments": {"message": "hi"}}),
        json!({"resource": "thread", "verb": "send", "input": {}}),
        json!({"path": "thread.send", "tool": "thread.send", "args": {"a": 1}, "input": {"a": 1}}),
    ] {
        assert_eq!(
            input("goat", "goat_call", arguments.clone()),
            json!({"path": "thread.send"}),
            "{arguments}"
        );
    }
    // Spellings that disagree, a non-string one among them, or arguments that disagree: the
    // server refused the call (v1 conflict), so no target (pen-cc-03 review of 11fdd7c).
    for arguments in [
        json!({"path": "html.render", "name": 7}),
        json!({"path": "html.render", "tool": "thread.send"}),
        json!({"path": "html.render", "args": {"a": 1}, "arguments": {"a": 2}}),
        // Not a short one-line string.
        json!({"path": "a\nb"}),
        json!({"tool": "x".repeat(201)}),
        json!({"path": 7}),
        json!("html.render"),
    ] {
        assert_eq!(
            input("goat", "goat_call", arguments.clone()),
            Value::Null,
            "{arguments}"
        );
    }
    // Another tool of GOAT's server, or goat_call on another server: no input.
    assert_eq!(
        input("goat", "goat_describe", json!({"path": "html.render"})),
        Value::Null
    );
    assert_eq!(
        input("other", "goat_call", json!({"path": "html.render"})),
        Value::Null
    );
}

#[test]
fn every_mcp_and_dynamic_tool_keeps_compact_metadata_beside_its_output() {
    // Any server's result keeps its ids (v1 compacts every tool's output); a failure's metadata
    // keeps only the flag, its message is in the output (which the host keeps in blobs).
    let ok = project(
        json!({"type": "mcpToolCall", "id": "m", "server": "s", "tool": "t", "status": "completed", "arguments": {},
        "result": {"content": [{"type": "text", "text": "private"}], "structuredContent": {"threadId": "thr-1", "body": "private"}}}),
    );
    assert_eq!(ok["outputMeta"], json!({"threadId": "thr-1"}));
    let failed = project(
        json!({"type": "mcpToolCall", "id": "m", "server": "s", "tool": "t", "status": "failed", "arguments": {},
        "error": {"message": "private failure"}}),
    );
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["outputMeta"], json!({"isError": true}));
    assert!(!failed["outputMeta"].to_string().contains("private failure"));
    assert_eq!(failed["output"], json!({"error": "private failure"}));
    // Plain text output has no metadata.
    let plain = project(
        json!({"type": "mcpToolCall", "id": "m", "server": "s", "tool": "t", "status": "completed", "arguments": {},
        "result": {"content": [{"type": "text", "text": "just text"}]}}),
    );
    assert!(plain.get("outputMeta").is_none());
    // A dynamic tool's returned text is read the same way.
    let dynamic = project(
        json!({"type": "dynamicToolCall", "id": "d", "tool": "t", "status": "completed", "arguments": {},
        "contentItems": [{"type": "inputText", "text": json!({"taskId": "task-1", "body": "private"}).to_string()}]}),
    );
    assert_eq!(dynamic["outputMeta"], json!({"taskId": "task-1"}));
    let declined = project(
        json!({"type": "dynamicToolCall", "id": "d", "tool": "t", "status": "completed", "arguments": {}, "success": false}),
    );
    assert!(declined.get("outputMeta").is_none());
}

#[test]
fn a_running_goat_call_shows_its_target_without_metadata() {
    let thread = ThreadId::from("t");
    let ctx = ItemContext {
        thread_id: &thread,
        codex_thread_id: "codex-thread",
        turn_id: "u",
        ordinal: 0,
        started_at_ms: None,
        completed_at_ms: 0,
    };
    let item: ThreadItem = serde_json::from_value(
        json!({"type": "mcpToolCall", "id": "m", "server": "goat", "tool": "goat_call",
        "status": "inProgress", "arguments": {"path": "html.render", "args": {"html": "x"}}}),
    )
    .unwrap();
    let v = serde_json::to_value(started_item(&item, &ctx).unwrap()).unwrap();
    assert_eq!(v["status"], "running");
    assert_eq!(v["input"], json!({"path": "html.render"}));
    assert!(v.get("outputMeta").is_none());
}

#[test]
fn goat_direct_goat_call_extracts_target_and_preserves_screen_and_secret_redaction() {
    let page = json!({"attachmentId": "att-1", "title": "Report", "height": 400});
    let envelope = json!({"status": "ok", "value": {"htmlRender": page, "message": "Rendered"}});
    let run = |arguments: Value| {
        let item: ThreadItem = serde_json::from_value(json!({
            "type": "mcpToolCall",
            "id": "m",
            "server": "goat-direct",
            "tool": "goat_call",
            "status": "completed",
            "arguments": arguments,
            "result": {
                "content": [{"type": "text", "text": envelope.to_string()}],
                "structuredContent": envelope,
            }
        }))
        .unwrap();
        let thread = ThreadId::from("thread");
        let context = ItemContext {
            thread_id: &thread,
            codex_thread_id: "codex-thread",
            turn_id: "turn",
            ordinal: 0,
            started_at_ms: None,
            completed_at_ms: 1000,
        };
        let mut projected = completed_item(&item, &context).unwrap();
        projected.redact_screen_tool();
        serde_json::to_value(projected).unwrap()
    };

    // Known non-screen target on `goat-direct`: preserves target + outputMeta, drops raw args.
    let html = run(json!({
        "path": "html.render",
        "args": {"html": "<p>private page body</p>", "apiKey": "secret-value"}
    }));
    assert_eq!(html["toolName"], "goat-direct.goat_call");
    assert_eq!(html["input"], json!({"path": "html.render"}));
    assert_eq!(html["outputMeta"], json!({"htmlRender": page}));
    assert!(!html.to_string().contains("secret-value"));
    assert!(!html.to_string().contains("private page body"));

    // Nested non-screen dispatcher on `goat-direct` survives screen redaction.
    let nested = run(json!({
        "path": "surface.call",
        "args": {"path": "html.render", "args": {"html": "private"}}
    }));
    assert_eq!(nested["toolName"], "goat-direct.goat_call");
    assert_eq!(nested["input"], json!({"path": "html.render"}));
    assert_eq!(nested["outputMeta"], json!({"htmlRender": page}));

    // Screen targets and ambiguous/unresolved dispatchers on `goat-direct` are redacted fail-closed.
    for arguments in [
        json!({"path": "screen.run", "args": {"code": "private"}}),
        json!({"path": "surface.call", "args": {"path": "screen.run", "args": {"code": "private"}}}),
        json!({"path": "surface.call"}),
        json!({"path": "html.render", "name": "screen.run"}),
    ] {
        let redacted = run(arguments);
        assert_eq!(redacted["toolName"], "goat_screen_run");
        assert_eq!(redacted["title"], "Screen tool");
        assert!(redacted.get("outputMeta").is_none());
        assert!(redacted["input"].is_null());
    }

    // Other tools on `goat-direct` (such as `goat_describe`) never retain raw arguments.
    let describe = project(json!({
        "type": "mcpToolCall",
        "id": "m",
        "server": "goat-direct",
        "tool": "goat_describe",
        "status": "completed",
        "arguments": {"query": "secret-query"}
    }));
    assert_eq!(describe["toolName"], "goat-direct.goat_describe");
    assert_eq!(describe["input"], Value::Null);
    assert!(!describe.to_string().contains("secret-query"));
}
