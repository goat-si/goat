use goat2_contracts::UNRESOLVED_GOAT_CALL_TITLE;
use goat2_engine_codex::{
    contract::ThreadId,
    items::{
        ItemContext, completed_item, item_status, rfc3339_ms, started_item, web_search_patterns,
    },
    protocol::server::ThreadItem,
};
use serde_json::{Value, json};

fn project(value: Value) -> Value {
    project_in_root(value, None)
}

fn project_in_root(value: Value, root: Option<&str>) -> Value {
    let item: ThreadItem = serde_json::from_value(value).unwrap();
    let thread = ThreadId::from("thread");
    let context = ItemContext {
        thread_id: &thread,
        codex_thread_id: "codex-thread",
        turn_id: "turn",
        ordinal: 4,
        started_at_ms: Some(0),
        completed_at_ms: 1000,
        root,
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
    // Missing/null aggregatedOutput on a completed command means empty stdout/stderr, not omitted (#5532).
    assert!(v.get("outputOmitted").is_none(), "{v}");
    assert_eq!(v["output"], "");
}
#[test]
fn command_execution_empty_output_in_read_item_is_not_omitted() {
    let thread = ThreadId::from("thread");
    let ctx = ItemContext {
        thread_id: &thread,
        codex_thread_id: "codex-thread",
        turn_id: "turn",
        ordinal: 0,
        started_at_ms: Some(0),
        completed_at_ms: 1000,
        root: None,
    };
    let explicit_empty = json!({
        "type": "commandExecution",
        "id": "c-empty",
        "command": "mkdir -p /tmp/x && (echo ok > /tmp/x/out) &",
        "status": "completed",
        "exitCode": 0,
        "aggregatedOutput": ""
    });
    let empty_item: ThreadItem = serde_json::from_value(explicit_empty.clone()).unwrap();
    let read_empty = serde_json::to_value(
        goat2_engine_codex::items::read_item(&empty_item, &explicit_empty, &ctx, None).unwrap(),
    )
    .unwrap();
    assert_eq!(read_empty["output"], "");
    assert!(read_empty.get("outputOmitted").is_none(), "{read_empty}");

    // On detail re-read, null aggregatedOutput stays omitted so known omissions are never masked.
    let omitted_raw = json!({
        "type": "commandExecution",
        "id": "c-omitted",
        "command": "cat huge.log",
        "status": "completed",
        "exitCode": 0,
        "aggregatedOutput": null
    });
    let omitted_item: ThreadItem = serde_json::from_value(omitted_raw.clone()).unwrap();
    let read_omitted = serde_json::to_value(
        goat2_engine_codex::items::read_item(&omitted_item, &omitted_raw, &ctx, None).unwrap(),
    )
    .unwrap();
    assert!(read_omitted.get("output").is_none(), "{read_omitted}");
    assert_eq!(read_omitted["outputOmitted"], true, "{read_omitted}");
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
fn command_actions_omit_blank_paths_and_queries() {
    // Codex emits `"path": ""` for an `rg` without a directory (captured live:
    // `rg -n 'mark_unverified\(' -r '' ../`). The contract's path and query are non-blank
    // strings, so a blank one is omitted; an overlong one is cut to the summary bound.
    let v = project(
        json!({"type":"commandExecution","id":"c","command":"rg","status":"completed",
        "commandActions":[
            {"type":"search","command":"rg","query":"mark_unverified\\(","path":""},
            {"type":"listFiles","command":"ls","path":"   "},
            {"type":"search","command":"rg","query":"","path":"src"},
            {"type":"search","command":"rg","query":" \n ","path":"x".repeat(5_000)},
        ]}),
    );
    let actions = v["commandActions"].as_array().unwrap();
    assert_eq!(
        actions[0],
        json!({"type":"search","query":"mark_unverified\\("})
    );
    assert_eq!(actions[1], json!({"type":"list"}));
    assert_eq!(actions[2], json!({"type":"search","path":"src"}));
    assert!(actions[3].get("query").is_none(), "{}", actions[3]);
    assert_eq!(actions[3]["path"].as_str().unwrap().chars().count(), 200);
    assert_eq!(actions.len(), 4);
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
        root: None,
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
            root: None,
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
    // A screen target redacts as the screen tool; an unresolved dispatcher keeps its own name
    // (#4773) and is redacted just as fail-closed.
    for (arguments, tool_name, title) in [
        (
            json!({"path": "surface.call", "args": {"path": "screen.run", "args": {"code": "private"}}}),
            "goat_screen_run",
            "Screen tool",
        ),
        (
            json!({"path": "surface.call"}),
            "goat_call",
            UNRESOLVED_GOAT_CALL_TITLE,
        ),
        (
            json!({"path": "surface.call", "args": {"path": "html.render", "name": "screen.run"}}),
            "goat_call",
            UNRESOLVED_GOAT_CALL_TITLE,
        ),
    ] {
        let redacted = run(arguments);
        assert_eq!(redacted["toolName"], tool_name);
        assert_eq!(redacted["title"], title);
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
        root: None,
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
            root: None,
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
    // Unresolved ones keep the goat_call name with the unresolved title (#4773).
    for (arguments, tool_name, title) in [
        (
            json!({"path": "screen.run", "args": {"code": "private"}}),
            "goat_screen_run",
            "Screen tool",
        ),
        (
            json!({"path": "surface.call", "args": {"path": "screen.run", "args": {"code": "private"}}}),
            "goat_screen_run",
            "Screen tool",
        ),
        (
            json!({"path": "surface.call"}),
            "goat_call",
            UNRESOLVED_GOAT_CALL_TITLE,
        ),
        (
            json!({"path": "html.render", "name": "screen.run"}),
            "goat_call",
            UNRESOLVED_GOAT_CALL_TITLE,
        ),
    ] {
        let redacted = run(arguments);
        assert_eq!(redacted["toolName"], tool_name);
        assert_eq!(redacted["title"], title);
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

#[test]
fn file_change_emits_inline_patch_and_line_counts_relative_to_root() {
    let root = "/repo/project";
    let v = project_in_root(
        json!({
            "type": "fileChange",
            "id": "fc-inline",
            "status": "completed",
            "changes": [
                {
                    "path": format!("{root}/src/app.rs"),
                    "kind": {"type": "update"},
                    "diff": "--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1,2 +1,3 @@\n line1\n-old\n+new1\n+new2\n"
                },
                {
                    "path": format!("{root}/src/added.rs"),
                    "kind": {"type": "add"},
                    "diff": "one\ntwo\n"
                },
                {
                    "path": format!("{root}/src/removed.rs"),
                    "kind": {"type": "delete"},
                    "diff": "gone1\ngone2\ngone3\n"
                },
                {
                    "path": format!("{root}/src/old_name.rs"),
                    "kind": {"type": "update", "move_path": format!("{root}/src/new_name.rs")},
                    "diff": ""
                }
            ]
        }),
        Some(root),
    );
    assert_eq!(v["additions"], 4);
    assert_eq!(v["deletions"], 4);
    assert!(v.get("patchOmitted").is_none());
    let patch = v["patch"].as_str().expect("inline patch");
    assert!(
        patch.contains("diff --git a/src/app.rs b/src/app.rs"),
        "{patch}"
    );
    assert!(
        patch.contains("diff --git a/src/added.rs b/src/added.rs"),
        "{patch}"
    );
    assert!(
        patch.contains("diff --git a/src/removed.rs b/src/removed.rs"),
        "{patch}"
    );
    assert!(
        patch.contains("rename from src/old_name.rs\nrename to src/new_name.rs"),
        "{patch}"
    );
}

#[test]
fn file_change_inline_patch_redacts_secrets_and_enforces_64kib_cap() {
    use goat2_engine_codex::items::FILE_CHANGE_PATCH_MAX_BYTES;
    use goat2_engine_codex::output::{OutputRedaction, scrub_tool_call};

    // 1. Credential ruleset redacts column-0 deleted secrets and multi-line secrets.
    let v = project_in_root(
        json!({
            "type": "fileChange",
            "id": "fc-sec",
            "status": "completed",
            "changes": [{
                "path": "/repo/.env",
                "kind": {"type": "update"},
                "diff": "@@ -1,2 +1,2 @@\n-sk-live-0123456789abcdef0123456789\n+Authorization: Bearer abcdefghijklmnop0123456789\n"
            }]
        }),
        Some("/repo"),
    );
    let patch = v["patch"].as_str().expect("redacted inline patch");
    assert!(
        !patch.contains("sk-live-0123456789abcdef0123456789"),
        "{patch}"
    );
    assert!(!patch.contains("abcdefghijklmnop0123456789"), "{patch}");
    assert!(v.get("patchOmitted").is_none());

    // 2. Session redaction scrubs session bearer token & extra needles and re-checks the 64 KiB cap.
    let session_tok = "goat-session-secret-tok-999";
    let extra = "q7Zx91LmPp44CodexNeedle";
    let redaction = OutputRedaction::new(session_tok, &[]).with_extra_secrets([extra]);
    let item_val = json!({
        "type": "fileChange",
        "id": "fc-sess",
        "status": "completed",
        "changes": [{
            "path": "/repo/cfg.txt",
            "kind": {"type": "update"},
            "diff": format!("@@ -1,1 +1,1 @@\n-OLD={session_tok}\n+NEW={extra}\n")
        }]
    });
    let native: ThreadItem = serde_json::from_value(item_val).unwrap();
    let thread = ThreadId::from("t");
    let ctx = ItemContext {
        thread_id: &thread,
        codex_thread_id: "codex-thread",
        turn_id: "u",
        ordinal: 0,
        started_at_ms: None,
        completed_at_ms: 0,
        root: Some("/repo"),
    };
    let mut item = completed_item(&native, &ctx).unwrap();
    scrub_tool_call(&mut item, &redaction);
    let scrubbed_val = serde_json::to_value(&item).unwrap();
    let scrubbed_patch = scrubbed_val["patch"].as_str().expect("scrubbed patch");
    assert!(!scrubbed_patch.contains(session_tok), "{scrubbed_patch}");
    assert!(!scrubbed_patch.contains(extra), "{scrubbed_patch}");
    assert!(
        scrubbed_patch.contains("-OLD=[redacted]"),
        "{scrubbed_patch}"
    );
    assert!(
        scrubbed_patch.contains("+NEW=[redacted]"),
        "{scrubbed_patch}"
    );

    // 3. Oversized (> 64 KiB) patch is omitted cleanly while line counts stay intact.
    let big_content = format!("{}\n", "a".repeat(FILE_CHANGE_PATCH_MAX_BYTES + 1024));
    let oversized = project_in_root(
        json!({
            "type": "fileChange",
            "id": "fc-big",
            "status": "completed",
            "changes": [{
                "path": "/repo/big.txt",
                "kind": {"type": "add"},
                "diff": big_content
            }]
        }),
        Some("/repo"),
    );
    assert!(oversized.get("patch").is_none());
    assert_eq!(oversized["patchOmitted"], true);
    assert_eq!(oversized["additions"], 1);
    assert_eq!(oversized["deletions"], 0);

    // 4. Failed / declined file change omits inline patch and counts.
    let failed = project_in_root(
        json!({
            "type": "fileChange",
            "id": "fc-fail",
            "status": "failed",
            "changes": [{
                "path": "/repo/x.txt",
                "kind": {"type": "add"},
                "diff": "hello\n"
            }]
        }),
        Some("/repo"),
    );
    assert!(failed.get("patch").is_none());
    assert_eq!(failed["patchOmitted"], true);
    assert!(failed.get("additions").is_none());
    assert!(failed.get("deletions").is_none());
}
